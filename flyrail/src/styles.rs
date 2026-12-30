//! Native CSS compilation. A `Resolver` finds every file, and decides which may be read.
mod compiler;
mod mixins;
mod origins;
mod print;
mod scope;
mod syntax;
#[cfg(test)]
pub(crate) mod tests;
#[cfg(feature = "css-bench")]
pub mod trial;

use crate::inputs::Inputs;
pub(crate) use compiler::check_imports;
use origins::Origins;
use sha1::{Digest, Sha1};
use sha2::Sha256;
use std::fmt::Write;
use std::path::{Path, PathBuf};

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
    pub(crate) fn new(styles: &[&Style], newline: bool, maps: bool) -> Result<Self, String> {
        let code = concat(styles.iter().copied(), newline)?;
        let mut digest = Sha256::new();
        let mut mapped = false;
        for revision in styles.iter().filter_map(|style| style.revision) {
            digest.update(revision);
            mapped = true;
        }
        if !mapped {
            return Ok(Self {
                code,
                revision: String::new(),
                map: None,
            });
        }
        digest.update(&code);
        Ok(Self {
            revision: format!("{:x}", digest.finalize()),
            map: maps.then(|| origins::json(&code, styles)),
            code,
        })
    }
}

/// Joins stylesheets, with a newline after each one if `newline` is set, else only between them.
/// Fails if that would leave an external import where browsers ignore it.
pub(crate) fn concat<'a>(
    styles: impl Iterator<Item = &'a Style>,
    newline: bool,
) -> Result<String, String> {
    let mut code = String::new();
    for style in styles {
        code.push_str(&style.css);
        code.push('\n');
    }
    if !newline {
        code.pop();
    }
    check_imports(&code)?;
    Ok(code)
}

/// Finds the files that a stylesheet names. An ID is a served URL path that starts with a slash, and
/// each file has only one.
pub(crate) trait Resolver {
    /// The ID of the file that `request` names, as written in the stylesheet `importer`.
    ///
    /// A request without a leading `./` can name a file beside `importer`, or one in a package. Every
    /// path that decides the result is tracked in `inputs`, including those that are missing. Fails
    /// if the file is outside the roots that may be served.
    fn resolve(&self, importer: &str, request: &str, inputs: &Inputs) -> Result<String, String>;

    /// The canonical path of the file with this ID.
    fn path(&self, logical: &str) -> Result<PathBuf, String>;

    /// Whether the app is configured to leave `request` for the browser to load.
    fn external(&self, request: &str) -> bool;
}

/// Compiles the stylesheet with the ID `logical` to a JS facade and the CSS to serve with it.
///
/// `app` is the canonical path of the Rails root. The caller tracks the stylesheet in `inputs` before
/// it reads `source`. Everything else is tracked here or by `resolver`.
pub(crate) fn compile_resolved(
    resolver: &dyn Resolver,
    logical: &str,
    source: &str,
    app: &Path,
    inputs: &Inputs,
    trace: Trace,
) -> Result<(String, Style), String> {
    let files = Files {
        resolver,
        app,
        inputs,
    };
    compiler::compile(&files, logical, source, trace).map_err(|e| format!("{logical}: {e}"))
}

struct Files<'s> {
    resolver: &'s dyn Resolver,
    app: &'s Path,
    inputs: &'s Inputs,
}

impl Files<'_> {
    fn read(&self, file: &str) -> Result<String, String> {
        if !file.ends_with(".css") {
            return Err(format!("expected a stylesheet, got {file:?}"));
        }
        let path = self.resolver.path(file)?;
        self.inputs.track(&path);
        std::fs::read_to_string(path).map_err(|error| format!("{file}: {error}"))
    }

    fn resolve(&self, importer: &str, request: &str) -> Result<String, String> {
        self.resolver
            .resolve(importer, request, self.inputs)
            .map_err(|error| format!("could not resolve {request:?} from {importer}: {error}"))
    }

    /// Mirrors esbuild's `CssLocalHash` and `CssLocalAppendice`, which Proscenium joins with `_`.
    fn suffix(&self, file: &str) -> Result<String, String> {
        let absolute = self.resolver.path(file)?;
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
        Ok(suffix)
    }
}

/// Makes a URL relative to `file` absolute, as the CSS is served from another path.
fn rebase(file: &str, url: &str) -> Result<String, String> {
    // Browsers ignore these characters, so they must not hide a `..`.
    let clean = url.trim().replace(['\t', '\n', '\r'], "");
    if clean.is_empty() || clean.starts_with(['#', '/', '\\']) || is_external(&clean) {
        return Ok(url.into());
    }
    let (path, tail) = clean.split_at(clean.find(['?', '#']).unwrap_or(clean.len()));
    let (root, inside) = file.split_at(root_length(file));
    let file_url = encode(inside, true);
    let target = if path.is_empty() {
        file_url
    } else {
        join(parent(&file_url), path)
            .ok_or_else(|| format!("{file}: {url:?} is outside the containing app or gem"))?
    };
    Ok(format!(
        "{}{}{}",
        encode(root, true),
        encode(&target, false),
        encode(tail, false)
    ))
}

/// The length of the start of an ID that stands for its app, gem or project root, with its slash.
fn root_length(logical: &str) -> usize {
    const GEMS: &str = "/node_modules/@rubygems/";
    const PROJECT: &str = "/@project/";
    if let Some((name, _)) = logical
        .strip_prefix(GEMS)
        .and_then(|rest| rest.split_once('/'))
    {
        GEMS.len() + name.len() + 1
    } else if logical.starts_with(PROJECT) {
        PROJECT.len()
    } else {
        1
    }
}

/// The default export is Proscenium's Proxy, which scopes any name. Only names that compose others
/// need an entry of their own. Names that are identifiers are also exported by name.
fn facade(
    names: &std::collections::BTreeSet<String>,
    exports: &std::collections::HashMap<String, Vec<String>>,
    suffix: &str,
) -> String {
    let mut constants = String::new();
    let mut named = String::new();
    let mut composed = String::new();
    for (index, name) in names.iter().enumerate() {
        let value = exports.get(name).map(|classes| quote(&classes.join(" ")));
        if let Some(value) = &value {
            // Computed, so that `__proto__` is an ordinary key.
            let _ = write!(composed, "[{}]:{value},", quote(name));
        }
        if name.as_str() != "default" && is_identifier(name) {
            if let Some(value) = value {
                let _ = writeln!(constants, "const s{index}={value};");
            } else {
                // Both an identifier and the path suffix are safe inside a quoted JS string.
                let _ = writeln!(constants, "const s{index}=\"{name}_{suffix}\";");
            }
            let _ = write!(named, "s{index} as {name},");
        }
    }
    let suffix = quote(&format!("_{suffix}"));
    format!(
        "{constants}export{{{named}}};\n\
         export default /*#__PURE__*/new Proxy({{{composed}}},{{get(t,p,r){{\
         return p in t||typeof p===\"symbol\"?Reflect.get(t,p,r):p+{suffix}}}}});\n"
    )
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
    serde_json::to_string(text).expect("a string is valid JSON")
}
