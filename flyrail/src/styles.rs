// Trial only. Bundles a stylesheet and its imports, and scopes CSS modules the way Proscenium does.
//
// Lightning CSS has one name pattern for a whole bundle, but Proscenium's suffix depends on the file.
// The pattern's `[name]` is the stem of the path the provider returns, so a file is known to the
// bundler as `<path from root>/<suffix>.css`. Its parent is the real path.
mod global;
mod origins;
mod syntax;
#[cfg(test)]
pub(crate) mod tests;

use crate::inputs::Inputs;
use lightningcss::bundler::{Bundler, ResolveResult, SourceProvider};
use lightningcss::css_modules::{
    Config, CssModuleExport, CssModuleExports, CssModuleReference, Pattern,
};
use lightningcss::dependencies::{Dependency, DependencyOptions};
use lightningcss::error::Error;
use lightningcss::stylesheet::{ParserOptions, PrinterOptions};
use lightningcss::targets::{Features, Targets};
use origins::{Edit, Origins, Text};
use parcel_sourcemap::SourceMap;
use sha1::{Digest, Sha1};
use sha2::Sha256;
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::fmt::{Display, Write};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

// The bundler scopes every file or none. Plain files get this suffix, which is then removed.
const PLAIN: &str = "proscenium-plain-stylesheet";
const PLAIN_SUFFIX: &str = "_proscenium-plain-stylesheet";

/// What to record about the source of a stylesheet, beyond its CSS.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Trace {
    Skip,
    Revision,
    Origins,
}

pub(crate) struct Style {
    pub(crate) css: String,
    /// Identifies the text and path of every file read. `None` if skipped, or if there are no rules.
    revision: Option<[u8; 32]>,
    origins: Option<Origins>,
}

impl Style {
    pub(crate) fn is_traced(&self) -> bool {
        self.origins.is_some()
    }
}

/// The CSS to serve for a request, which may join several stylesheets.
pub(crate) struct Sheet {
    pub(crate) code: String,
    /// Identifies `code` and the source of every stylesheet in it. Empty if there is nothing to map.
    pub(crate) revision: String,
    pub(crate) map: Option<String>,
}

impl Sheet {
    /// Every style needs a revision, and also its origins when `maps` is set.
    pub(crate) fn new(styles: &[&Style], newline: bool, maps: bool) -> Self {
        let code = concat(styles.iter().copied(), newline);
        let mut digest = Sha256::new();
        let mut mapped = false;
        for revision in styles.iter().filter_map(|style| style.revision) {
            digest.update(revision);
            mapped = true;
        }
        if !mapped {
            return Self {
                code,
                revision: String::new(),
                map: None,
            };
        }
        digest.update(&code);
        Self {
            revision: format!("{:x}", digest.finalize()),
            map: maps.then(|| origins::json(&code, styles)),
            code,
        }
    }
}

/// Joins stylesheets, with a newline after each one if `newline` is set, else only between them.
pub(crate) fn concat<'a>(styles: impl Iterator<Item = &'a Style>, newline: bool) -> String {
    let mut code = String::new();
    for style in styles {
        code.push_str(&style.css);
        code.push('\n');
    }
    if !newline {
        code.pop();
    }
    code
}

/// Compiles the stylesheet at `path` to a JS facade and the CSS to serve with it.
///
/// `root` is the absolute path of the app or gem that contains `path`; nothing outside it is read.
/// `logical` is the served URL path, and ends with the path of the file from `root`.
/// The caller tracks `path` in `inputs` before it reads `source`. Everything else is tracked here.
pub(crate) fn compile(
    path: &Path,
    logical: &str,
    source: &str,
    root: &Path,
    app: &Path,
    inputs: &Inputs,
    trace: Trace,
) -> Result<(String, Style), String> {
    let describe = |error: io::Error| format!("{logical}: {error}");
    let real_root = root.canonicalize().map_err(describe)?;
    let real = path.canonicalize().map_err(describe)?;
    let file = relative(&real_root, &real).map_err(describe)?;
    let prefix = logical
        .trim_start_matches('/')
        .strip_suffix(file.as_str())
        .filter(|prefix| prefix.is_empty() || prefix.ends_with('/'))
        .filter(|prefix| !prefix.split('/').any(|part| part == ".."))
        .ok_or_else(|| format!("{logical}: is not a URL path ending in {file}"))?;

    let original = source;
    let mut moves = global::Moves::default();
    let source = if is_module(&file) {
        global::rewrite(source, (trace == Trace::Origins).then_some(&mut moves))
    } else {
        source.into()
    };
    let mut files = Files {
        app,
        root,
        real_root,
        prefix,
        entry: PathBuf::new(),
        original,
        source: &source,
        moves,
        trace,
        inputs,
        loaded: OnceLock::new(),
    };
    files.entry = files.bundle_path(&file);

    let pattern = Pattern::parse("[local]_[name]").map_err(|error| error.to_string())?;
    let options = ParserOptions {
        filename: files.entry.to_string_lossy().into_owned(),
        css_modules: is_module(&file).then_some(Config {
            pattern,
            // Proscenium leaves grid names alone, and this pattern cannot express them.
            grid: false,
            ..Config::default()
        }),
        ..ParserOptions::default()
    };
    let mut stylesheet = Bundler::new(&files, None, options)
        .bundle(&files.entry)
        .map_err(located)?;
    // The printer would follow a map that a source file embeds. Our sources are the files we read.
    stylesheet.source_map_urls.clear();
    let mut printed = (trace == Trace::Origins).then(|| SourceMap::new("/"));
    let output = stylesheet
        .to_css(PrinterOptions {
            minify: true,
            source_map: printed.as_mut(),
            targets: Targets {
                include: Features::Nesting,
                ..Targets::default()
            },
            analyze_dependencies: Some(DependencyOptions::default()),
            ..PrinterOptions::default()
        })
        .map_err(located)?;

    let mut points = printed
        .map(|map| origins::printed(&output.code, &map, &stylesheet.sources, is_module(&file)));
    let mut edits = points.is_some().then(Vec::new);
    let mut css = files.substitute(
        &output.code,
        &output.dependencies.unwrap_or_default(),
        edits.as_mut(),
    )?;
    if let (Some(points), Some(edits)) = (&mut points, &edits) {
        origins::shift(points, edits);
    }
    let js = if is_module(&file) {
        if css.contains(PLAIN_SUFFIX) {
            if let Some(points) = &mut points {
                let removed = |(at, text): (usize, &str)| Edit {
                    end: at + text.len(),
                    delta: -(text.len() as isize),
                };
                let edits: Vec<_> = css.match_indices(PLAIN_SUFFIX).map(removed).collect();
                origins::shift(points, &edits);
            }
            css = css.replace(PLAIN_SUFFIX, "");
        }
        facade(&output.exports.unwrap_or_default(), &files.suffix(&file))?
    } else {
        "export {};\n".into()
    };

    // The printer puts each license comment on lines of its own, before any rules.
    let licenses: usize = stylesheet
        .license_comments
        .iter()
        .map(|comment| comment.len() + "/**/\n".len())
        .sum();
    let has_rules = output.code.len() > licenses;
    let texts = if trace == Trace::Skip {
        Vec::new()
    } else {
        files.texts()
    };
    let revision = (trace != Trace::Skip && has_rules).then(|| {
        let mut digest = Sha256::new();
        for text in &texts {
            for part in [prefix, text.file, text.original] {
                digest.update((part.len() as u64).to_le_bytes());
                digest.update(part);
            }
        }
        digest.finalize().into()
    });
    let origins = points.map(|points| origins::trace(&points, &stylesheet.sources, &texts, prefix));
    Ok((
        js,
        Style {
            css,
            revision,
            origins,
        },
    ))
}

struct Files<'s> {
    app: &'s Path,
    root: &'s Path,
    real_root: PathBuf,
    prefix: &'s str,
    entry: PathBuf,
    original: &'s str,
    source: &'s str,
    moves: global::Moves,
    trace: Trace,
    inputs: &'s Inputs,
    loaded: OnceLock<Box<Loaded>>,
}

// An append-only list, because the bundler borrows each source for as long as it borrows `Files`.
struct Loaded {
    file: String,
    source: String,
    // Kept only for a trace, and only if `source` was rewritten.
    original: Option<String>,
    moves: global::Moves,
    next: OnceLock<Box<Loaded>>,
}

impl SourceProvider for Files<'_> {
    type Error = io::Error;

    fn read<'a>(&'a self, file: &Path) -> io::Result<&'a str> {
        if file == self.entry {
            return Ok(self.source);
        }
        let path = self.real_root.join(real_path(file));
        self.inputs.track(&path);
        let mut source = std::fs::read_to_string(path)?;
        let mut original = None;
        let mut moves = global::Moves::default();
        // Lightning CSS only knows `:global` when the entry is a module.
        if is_module(real_path(&self.entry))
            && is_module(real_path(file))
            && let Cow::Owned(rewritten) = global::rewrite(
                &source,
                (self.trace == Trace::Origins).then_some(&mut moves),
            )
        {
            let written = std::mem::replace(&mut source, rewritten);
            original = (self.trace != Trace::Skip).then_some(written);
        }
        let mut loaded = Box::new(Loaded {
            file: real_path(file).into(),
            source,
            original,
            moves,
            next: OnceLock::new(),
        });
        let mut slot = &self.loaded;
        loop {
            let result = slot.set(loaded);
            let current = slot.get().expect("the slot was just filled");
            match result {
                Ok(()) => return Ok(&current.source),
                Err(rejected) => loaded = rejected,
            }
            slot = &current.next;
        }
    }

    fn resolve(&self, specifier: &str, importer: &Path) -> io::Result<ResolveResult> {
        if is_external(specifier) {
            return Ok(ResolveResult::External(specifier.into()));
        }
        let importer = real_path(importer);
        let found = if let Some(served) = specifier.strip_prefix('/') {
            let inside = served
                .strip_prefix(self.prefix)
                .ok_or_else(|| outside(specifier))?;
            self.locate("", inside)?
        } else {
            let directory = parent(importer);
            match self.locate(directory, specifier)? {
                None if !specifier.starts_with('.') => self.locate_package(directory, specifier)?,
                found => found,
            }
        };
        match found {
            Some(file) => Ok(self.bundle_path(&file).into()),
            None => Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("could not resolve {specifier:?} from {importer}"),
            )),
        }
    }
}

impl Files<'_> {
    /// Every file that was read, sorted because the bundler reads them in no fixed order.
    fn texts(&self) -> Vec<Text<'_>> {
        let mut texts = vec![Text {
            file: real_path(&self.entry),
            original: self.original,
            compiled: self.source,
            moves: &self.moves,
        }];
        let mut slot = &self.loaded;
        while let Some(loaded) = slot.get() {
            texts.push(Text {
                file: &loaded.file,
                original: loaded.original.as_ref().unwrap_or(&loaded.source),
                compiled: &loaded.source,
                moves: &loaded.moves,
            });
            slot = &loaded.next;
        }
        texts.sort_unstable_by(|a, b| a.file.cmp(b.file));
        texts
    }

    /// Finds a file inside the root. The path is checked before the file system sees it, and again
    /// once symlinks are resolved.
    fn locate(&self, directory: &str, specifier: &str) -> io::Result<Option<String>> {
        let joined = join(directory, specifier).ok_or_else(|| outside(specifier))?;
        let candidate = self.real_root.join(joined);
        self.inputs.track(&candidate);
        let real = match candidate.canonicalize() {
            Ok(real) => real,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        let file = relative(&self.real_root, &real).map_err(|_| outside(specifier))?;
        Ok(real.is_file().then_some(file))
    }

    fn locate_package(&self, from: &str, specifier: &str) -> io::Result<Option<String>> {
        let mut directory = from;
        loop {
            let modules = format!("{directory}/node_modules");
            let found = self.locate(&modules, specifier)?;
            if found.is_some() || directory.is_empty() {
                return Ok(found);
            }
            directory = parent(directory);
        }
    }

    fn bundle_path(&self, file: &str) -> PathBuf {
        let stem = if is_module(file) {
            self.suffix(file)
        } else {
            PLAIN.into()
        };
        PathBuf::from(format!("{file}/{stem}.css"))
    }

    /// Mirrors esbuild's `CssLocalHash` and `CssLocalAppendice`, which Proscenium joins with `_`.
    fn suffix(&self, file: &str) -> String {
        let absolute = self.root.join(file);
        let slash = absolute
            .to_string_lossy()
            .replace(std::path::MAIN_SEPARATOR, "/");
        let digest = Sha1::digest(slash.as_bytes());
        let mut suffix = String::new();
        for byte in digest.iter().take(4) {
            let _ = write!(suffix, "{byte:02x}");
        }
        suffix.push('_');

        // Match Pathname#relative_path_from, including gems outside Rails.root.
        let path = self
            .app
            .ancestors()
            .enumerate()
            .find_map(|(up, base)| {
                absolute
                    .strip_prefix(base)
                    .ok()
                    .map(|rest| format!("{}{}", "../".repeat(up), rest.display()))
            })
            .unwrap_or(slash);
        let path = path.strip_suffix(".css").unwrap_or(&path);
        if path.starts_with(|first: char| first.is_ascii_digit()) {
            suffix.push('_');
        }
        suffix.extend(path.chars().map(|char| match char {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '-' | '_' => char,
            '/' | '\\' | '.' => '-',
            _ => '_',
        }));
        suffix
    }

    /// Replaces the printer's placeholders, which appear in the order of `dependencies`.
    fn substitute(
        &self,
        code: &str,
        dependencies: &[Dependency],
        mut edits: Option<&mut Vec<Edit>>,
    ) -> Result<String, String> {
        let mut css = String::with_capacity(code.len());
        let mut rest = code;
        for dependency in dependencies {
            let (placeholder, url) = match dependency {
                Dependency::Import(import) => (&import.placeholder, import.url.clone()),
                Dependency::Url(url) => {
                    let file = real_path(Path::new(&url.loc.file_path));
                    (&url.placeholder, self.rebase(file, &url.url)?)
                }
            };
            let quoted = format!("\"{placeholder}\"");
            let at = rest
                .find(&quoted)
                .ok_or_else(|| format!("no placeholder was printed for {url:?}"))?;
            css.push_str(&rest[..at]);
            let start = css.len();
            write_string(&mut css, &url);
            rest = &rest[at + quoted.len()..];
            if let Some(edits) = &mut edits {
                edits.push(Edit {
                    end: code.len() - rest.len(),
                    delta: (css.len() - start) as isize - quoted.len() as isize,
                });
            }
        }
        css.push_str(rest);
        Ok(css)
    }

    /// Makes a URL relative to `file` absolute, as the CSS is served from another path.
    fn rebase(&self, file: &str, url: &str) -> Result<String, String> {
        // Browsers ignore these characters, so they must not hide a `..`.
        let clean = url.trim().replace(['\t', '\n', '\r'], "");
        if clean.is_empty() || clean.starts_with(['#', '/', '\\']) || is_external(&clean) {
            return Ok(url.into());
        }
        let (path, tail) = clean.split_at(clean.find(['?', '#']).unwrap_or(clean.len()));
        let file_url = encode(file, true);
        let target = if path.is_empty() {
            file_url
        } else {
            join(parent(&file_url), path).ok_or_else(|| format!("{file}: {}", outside(url)))?
        };
        Ok(format!(
            "/{}{}{}",
            encode(self.prefix, true),
            encode(&target, false),
            encode(tail, false)
        ))
    }
}

/// The default export is Proscenium's Proxy, which scopes any name. Only names that compose others
/// need an entry of their own. Names that are identifiers are also exported by name.
fn facade(exports: &CssModuleExports, suffix: &str) -> Result<String, String> {
    let compiled: HashMap<&str, &CssModuleExport> = exports
        .values()
        .map(|export| (export.name.as_str(), export))
        .collect();
    let mut constants = String::new();
    let mut named = String::new();
    let mut composed = String::new();
    for (index, (name, export)) in exports
        .iter()
        .collect::<BTreeMap<_, _>>()
        .iter()
        .enumerate()
    {
        let mut classes = Vec::new();
        collect_classes(export, &compiled, &mut classes)?;
        let value = quote(&classes.join(" ").replace(PLAIN_SUFFIX, ""));
        if classes.len() > 1 {
            // Computed, so that `__proto__` is an ordinary key.
            let _ = write!(composed, "[{}]:{value},", quote(name));
        }
        if name.as_str() != "default" && is_identifier(name) {
            let _ = writeln!(constants, "const s{index}={value};");
            let _ = write!(named, "s{index} as {name},");
        }
    }
    let suffix = quote(&format!("_{suffix}"));
    Ok(format!(
        "{constants}export{{{named}}};\n\
         export default /*#__PURE__*/new Proxy({{{composed}}},{{get(t,p,r){{\
         return p in t||typeof p===\"symbol\"?Reflect.get(t,p,r):p+{suffix}}}}});\n"
    ))
}

/// Lists an export's own class, then everything it composes, each once.
fn collect_classes<'a>(
    export: &'a CssModuleExport,
    compiled: &HashMap<&str, &'a CssModuleExport>,
    classes: &mut Vec<&'a str>,
) -> Result<(), String> {
    if classes.contains(&export.name.as_str()) {
        return Ok(());
    }
    classes.push(&export.name);
    for reference in &export.composes {
        match reference {
            CssModuleReference::Local { name } => {
                if let Some(local) = compiled.get(name.as_str()) {
                    collect_classes(local, compiled, classes)?;
                } else if !classes.contains(&name.as_str()) {
                    classes.push(name);
                }
            }
            CssModuleReference::Global { name } => {
                if !classes.contains(&name.as_str()) {
                    classes.push(name);
                }
            }
            // The bundler resolves `from` in top-level rules only.
            CssModuleReference::Dependency { name, specifier } => {
                return Err(format!(
                    "`composes: {name} from {specifier:?}` must be in a top-level rule"
                ));
            }
        }
    }
    Ok(())
}

fn located<T: Display>(error: Error<T>) -> String {
    match error.loc {
        Some(loc) => format!(
            "{}:{}:{}: {}",
            real_path(Path::new(&loc.filename)),
            loc.line + 1,
            loc.column,
            error.kind
        ),
        None => error.kind.to_string(),
    }
}

fn outside(specifier: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!("{specifier:?} is outside the containing app or gem"),
    )
}

fn relative(root: &Path, file: &Path) -> io::Result<String> {
    let inside = file
        .strip_prefix(root)
        .map_err(|_| outside(&file.to_string_lossy()))?;
    inside
        .to_str()
        .map(|s| s.replace(std::path::MAIN_SEPARATOR, "/"))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "path is not UTF-8"))
}

fn real_path(bundle_path: &Path) -> &str {
    // Every bundle path is built from a `&str` by `bundle_path`.
    bundle_path.parent().and_then(Path::to_str).unwrap_or("")
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(directory, _)| directory)
}

/// Joins two paths from the root, or returns `None` when the result would leave it.
fn join(directory: &str, specifier: &str) -> Option<String> {
    let mut parts: Vec<&str> = directory
        .split('/')
        .filter(|part| !part.is_empty())
        .collect();
    for part in specifier.split(['/', '\\']) {
        // A browser also reads an encoded dot as a dot.
        match part.to_ascii_lowercase().replace("%2e", ".").as_str() {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            _ => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

fn is_module(file: &str) -> bool {
    file.ends_with(".module.css")
}

fn is_external(url: &str) -> bool {
    url.starts_with("//")
        || url.split_once(':').is_some_and(|(scheme, _)| {
            scheme.starts_with(|first: char| first.is_ascii_alphabetic())
                && scheme
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"+-.".contains(&byte))
        })
}

fn is_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|first| matches!(first, '$' | '_') || unicode_id_start::is_id_start(first))
        && chars.all(|char| char == '$' || unicode_id_start::is_id_continue(char))
}

/// Percent-encodes a file path, or, when not `literal`, only what a written URL cannot contain.
fn encode(text: &str, literal: bool) -> String {
    let mut encoded = String::with_capacity(text.len());
    for byte in text.bytes() {
        let safe = byte.is_ascii_alphanumeric()
            || b"-._~/@+!$&'(),;=:*".contains(&byte)
            || (!literal && byte.is_ascii_graphic() && !b"\"\\".contains(&byte));
        if safe {
            encoded.push(byte as char);
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

fn write_string(css: &mut String, text: &str) {
    css.push('"');
    for char in text.chars() {
        match char {
            '"' | '\\' => css.extend(['\\', char]),
            _ if char.is_ascii_control() => {
                let _ = write!(css, "\\{:x} ", char as u32);
            }
            _ => css.push(char),
        }
    }
    css.push('"');
}

fn quote(text: &str) -> String {
    serde_json::Value::from(text).to_string()
}
