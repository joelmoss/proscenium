//! Preserve the browser's module graph, including live bindings, async cycles and import().
//! The two delivery modes differ only in which resolved modules the caller asks us to emit.
pub(crate) mod bun;
pub(crate) mod check;
#[cfg(test)]
mod disabled_tests;
pub(crate) mod group;
pub(super) mod sheets;
#[cfg(test)]
mod tests;
mod versions;
use super::{Project, Snapshot, flyrail};
use crate::emit::Request;
use crate::resolver::ResolveError;
use crate::sourcemap::{OwnedMap, SourceMap};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, VecDeque};
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::{error::Error, fs};

fn url(logical: &str) -> Result<String, String> {
    if logical.contains(['#', '?', '%', '\\']) || logical.chars().any(char::is_control) {
        return Err(format!("unsupported URL path: {logical}"));
    }
    Ok(format!("/_flyrail{logical}.mjs"))
}

const LOCALES: &str = "/@proscenium/i18n";
// Stands in for every module that the `browser` field of a package maps to false.
const EMPTY: &str = "/@proscenium/empty";
// Precedes the logical path of an SVG whose module exports its markup, not a component.
const SVG_TEXT: &str = "/@proscenium/svg-text";

pub(super) fn is_remote(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://") || url.starts_with("//")
}

// The path of a URL reference, and its query and fragment.
fn split_url(url: &str) -> (&str, &str) {
    url.split_at(url.find(['?', '#']).unwrap_or(url.len()))
}

fn is_rjs(url: &str) -> bool {
    split_url(url).0.ends_with(".rjs")
}

fn has_extension(file: &Path, extension: &str) -> bool {
    file.extension().is_some_and(|ext| ext == extension)
}

// A directory name can hold characters that would end or change the path of a URL.
fn encode_segment(segment: &str) -> String {
    let mut encoded = String::with_capacity(segment.len());
    for char in segment.chars() {
        if matches!(char, '%' | '?' | '#' | '\\') || char.is_ascii_control() {
            write!(encoded, "%{:02X}", char as u32).unwrap();
        } else {
            encoded.push(char);
        }
    }
    encoded
}

// Bun's test file names. A template that spells out the marker, like `./${name}.test.js`, asks
// for test files, so only the part it leaves open is checked.
fn implicit_test(open: &str, suffix: &str) -> bool {
    suffix.starts_with('.')
        && !suffix.ends_with(".css")
        && [".test", ".spec", "_test", "_spec"]
            .iter()
            .any(|marker| open.ends_with(marker))
}

#[derive(Clone, Eq, Hash, PartialEq)]
pub(super) enum Source {
    // An SVG file is a React component.
    File(PathBuf),
    // The same file can be both, so each has its own identity, URL and cache entry.
    SvgText(PathBuf),
    Locales,
    Empty,
}

impl Source {
    fn authored(&self) -> bool {
        matches!(self, Source::File(file) if matches!(file.extension().and_then(|e| e.to_str()), Some("js" | "jsx" | "mjs")))
    }
}

#[derive(Default)]
pub(super) struct Scripts(std::sync::Mutex<HashMap<Source, std::sync::Arc<CachedScript>>>);

#[derive(Default)]
struct CachedScript {
    inputs: std::sync::Arc<crate::inputs::Inputs>,
    requests: Vec<String>,
    deps: Vec<Source>,
    jsx: Option<crate::emit::Jsx>,
    code: String,
    revision: String,
    etag: String,
}

impl CachedScript {
    fn fresh(&self, project: &Project<'_>, source: &Source) -> bool {
        self.inputs.fresh()
            && self
                .jsx
                .as_ref()
                .is_none_or(|jsx| project.jsx_unchanged(source, jsx))
            && self.requests.len() == self.deps.len()
            && self.requests.iter().zip(&self.deps).all(|(request, dep)| {
                let Source::File(file) = source else {
                    return false;
                };
                !request.is_empty()
                    && (matches!(dep, Source::Locales)
                        || (matches!(project.browser_url(file, request), Ok(None))
                            && project.target(file, request).as_ref() == Ok(dep)))
            })
    }
}

#[derive(Clone, Default)]
struct Script {
    code: String,
    map: Option<OwnedMap>,
}

impl Script {
    // `locations` is empty when no map is wanted.
    fn new(input: &crate::Input, code: String, locations: Vec<[usize; 2]>) -> Self {
        if locations.is_empty() {
            return Self { code, map: None };
        }
        let mut map = SourceMap::default();
        map.queue(&input.path, &input.source, locations, 0);
        map.finish(&code, false);
        let map = Some(map.into_owned());
        Self { code, map }
    }

    // Only the standalone trial format embeds maps. Rails never needs to parse its own output.
    fn inline(mut self) -> Result<String, serde_json::Error> {
        if let Some(map) = self.map {
            use base64::{Engine, engine::general_purpose::STANDARD};
            self.code
                .push_str("\n//# sourceMappingURL=data:application/json;charset=utf-8;base64,");
            STANDARD.encode_string(map.json(true)?, &mut self.code);
            self.code.push('\n');
        }
        Ok(self.code)
    }
}

impl Project<'_> {
    // Imported assets can be outside the public entry directories (including JSON). Only
    // publish URLs for paths the compiler resolved, verifiable by any worker without a cache.
    fn module_url(&self, logical: &str) -> Result<String, String> {
        if self.config.relative_modules {
            use sha2::{Digest, Sha256};
            let id = Sha256::digest(logical.as_bytes());
            let suffix = if logical.ends_with(".jsx") {
                ".jsx"
            } else {
                ""
            };
            return Ok(format!("./{id:x}{suffix}.mjs"));
        }
        let Some(key) = &self.config.signing_key else {
            return url(logical);
        };
        use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
        use hmac::{Hmac, Mac};
        let mut mac = Hmac::<sha2::Sha256>::new_from_slice(key.as_bytes()).unwrap();
        mac.update(logical.as_bytes());
        let path = url(logical)?;
        let suffix = &path["/_flyrail".len()..];
        let mut signed = String::with_capacity("/_flyrail/".len() + 43 + suffix.len());
        signed.push_str("/_flyrail/");
        URL_SAFE_NO_PAD.encode_string(mac.finalize().into_bytes(), &mut signed);
        signed.push_str(suffix);
        Ok(signed)
    }

    pub(super) fn logical(&self, source: &Source) -> Result<String, String> {
        match source {
            Source::File(path) => Ok(self.identity(path)?.1),
            Source::SvgText(path) => Ok(format!("{SVG_TEXT}{}", self.identity(path)?.1)),
            Source::Locales => Ok(LOCALES.into()),
            Source::Empty => Ok(EMPTY.into()),
        }
    }

    pub(super) fn entry(&self, entry: &str) -> Result<Source, String> {
        let entry = format!("/{}", entry.trim_start_matches('/'));
        if entry == LOCALES {
            return Ok(Source::Locales);
        }
        if entry == EMPTY {
            return Ok(Source::Empty);
        }
        if let Some(path) = entry.strip_prefix(SVG_TEXT)
            && path.starts_with('/')
            && path.ends_with(".svg")
        {
            return self.locate(&self.config.root, path).map(Source::SvgText);
        }
        let file = self.enabled(&self.config.root, &entry)?;
        Ok(file.map_or(Source::Empty, Source::File))
    }

    // The file behind a script's request, or `None` if a `browser` field disables it.
    fn enabled(&self, importer: &Path, request: &str) -> Result<Option<PathBuf>, String> {
        match self.find(importer, request, None) {
            Ok(file) => Ok(Some(file)),
            Err(ResolveError::Disabled { .. }) => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    }

    // Resolves an import that is compiled. The importer decides what an SVG file exports.
    pub(super) fn target(&self, importer: &Path, request: &str) -> Result<Source, String> {
        let Some(path) = self.enabled(importer, request)? else {
            return Ok(Source::Empty);
        };
        if has_extension(&path, "svg") && !has_extension(importer, "jsx") {
            return Ok(Source::SvgText(path));
        }
        Ok(Source::File(path))
    }

    // Follows an alias as `find` does. Relative requests have none.
    fn aliased<'a>(&'a self, request: &'a str) -> &'a str {
        let request = request.strip_prefix("unbundle:").unwrap_or(request);
        if request.starts_with("./") || request.starts_with("../") {
            return request;
        }
        let target = self
            .config
            .aliases
            .get(request)
            .map_or(request, String::as_str);
        target.strip_prefix("unbundle:").unwrap_or(target)
    }

    // A component has to be compiled, and a build never uses the network.
    pub(super) fn reject_remote_svg(&self, importer: &Path, request: &str) -> Result<(), String> {
        let url = self.aliased(request);
        let path = split_url(url).0;
        if !is_remote(url) || !path.ends_with(".svg") || !has_extension(importer, "jsx") {
            return Ok(());
        }
        let name = path.rsplit('/').next().unwrap();
        let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
        let name = if name != ".svg" && name.chars().all(plain) {
            name
        } else {
            "icon.svg"
        };
        Err(format!(
            "cannot import a remote SVG from JSX: {url}. Download it into your app, for example \
             to app/icons/{name}, and import that file: import Icon from '/app/icons/{name}'"
        ))
    }

    // The URL of an import that the browser loads as it is, or `None` for one that is compiled.
    pub(super) fn browser_url(
        &self,
        importer: &Path,
        request: &str,
    ) -> Result<Option<String>, String> {
        self.reject_remote_svg(importer, request)?;
        let target = self.aliased(request);
        if is_remote(target) {
            return Ok(Some(target.to_owned()));
        }
        if is_rjs(target) {
            if target.starts_with('/') {
                return Ok(Some(target.to_owned()));
            }
            if target.starts_with("./") || target.starts_with("../") {
                return self.route(importer, target).map(Some);
            }
        }
        if !self.external(request) {
            // A path alias may match only after resolving an extension or directory index.
            if self.config.remote_path_aliases
                && let Ok(file) = self.locate(importer, request)
                && let Some(alias) = self.config.aliases.get(&self.identity(&file)?.1)
            {
                let url = alias.strip_prefix("unbundle:").unwrap_or(alias);
                if is_remote(url) {
                    self.reject_remote_svg(importer, url)?;
                    return Ok(Some(url.to_owned()));
                }
            }
            return Ok(None);
        }
        if request.starts_with("./") || request.starts_with("../") {
            return Err(format!("external must use a root URL: {request}"));
        }
        Ok(Some(request.to_owned()))
    }

    // Rails renders these, so there is no file to resolve. The compiled importer is served from
    // another directory, so a relative route has to be resolved against its logical path.
    fn route(&self, importer: &Path, request: &str) -> Result<String, String> {
        let (path, rest) = split_url(request);
        // Browsers read `//` and `\` as the start of a host, and drop control characters.
        if path.contains("//") || path.contains('\\') || path.chars().any(char::is_control) {
            return Err(format!("unsupported RJS route: {request}"));
        }
        let logical = self.identity(importer)?.1;
        let (dir, _) = logical.rsplit_once('/').unwrap();
        let mut segments: Vec<_> = dir.split('/').skip(1).map(encode_segment).collect();
        for part in path.split('/') {
            match part {
                "." => {}
                // Like a browser, stop at the root.
                ".." => {
                    segments.pop();
                }
                _ => segments.push(part.to_owned()),
            }
        }
        let url = format!("/{}{rest}", segments.join("/"));
        // An alias can also name the logical path that a relative request resolves to.
        let alias = self.aliased(&url);
        if is_rjs(alias) && (alias.starts_with('/') || is_remote(alias)) {
            return Ok(alias.to_owned());
        }
        Ok(url)
    }

    pub(super) fn external(&self, request: &str) -> bool {
        if is_remote(request) || (request.starts_with('/') && is_rjs(request)) {
            return true;
        }
        self.config.external.iter().any(|pattern| {
            if let Some((prefix, suffix)) = pattern.split_once('*') {
                return request
                    .strip_prefix(prefix)
                    .is_some_and(|rest| rest.ends_with(suffix));
            }
            request == pattern
                || (!self.config.aliases.contains_key(request)
                    && !pattern.starts_with(['.', '/'])
                    && request
                        .strip_prefix(pattern)
                        .is_some_and(|rest| rest.starts_with('/')))
        })
    }

    // Discover candidate names, not their contents. A module request never compiles its
    // children. Only the ahead-of-time graph walk enqueues them for compilation.
    fn dispatch(
        &self,
        file: &Path,
        prefix: &str,
        suffix: &str,
        mut enqueue: impl FnMut(Source),
    ) -> Result<String, String> {
        let (directory, stem) = prefix.split_at(prefix.rfind('/').map_or(0, |i| i + 1));
        if directory.is_empty()
            || directory == "/"
            || (stem.is_empty() && matches!(directory, "./" | "../") && !suffix.starts_with('/'))
            || prefix.contains(['\\', '#', '?'])
            || suffix.contains(['\\', '#', '?'])
            || ![".js", ".mjs", ".jsx", ".css", ".json", ".svg"]
                .iter()
                .any(|ext| suffix.ends_with(ext))
        {
            return Err("computed dynamic import needs a fixed directory and suffix".into());
        }
        let dir = if directory.starts_with("./") || directory.starts_with("../") {
            file.parent().unwrap().join(directory)
        } else if let Some(relative) = directory.strip_prefix('/') {
            self.config.root.join(relative)
        } else {
            return Err("computed dynamic import needs a relative or app-root directory".into());
        };
        let root = dir.canonicalize().map_err(|e| format!("{prefix}: {e}"))?;
        self.identity(&root)?;
        let mut pending = vec![root.clone()];
        let mut keys = Vec::new();
        while let Some(dir) = pending.pop() {
            for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
                let entry = entry.map_err(|e| e.to_string())?;
                let name = entry.file_name();
                if name == "node_modules" || name.as_encoded_bytes().starts_with(b".") {
                    continue;
                }
                let kind = entry.file_type().map_err(|e| e.to_string())?;
                if kind.is_dir() {
                    if stem.is_empty() {
                        pending.push(entry.path());
                    }
                } else if kind.is_file() {
                    let path = entry.path();
                    let rel = path
                        .strip_prefix(&root)
                        .unwrap()
                        .to_str()
                        .ok_or("non-UTF8 asset path")?
                        .replace(std::path::MAIN_SEPARATOR, "/");
                    if let Some(name) = rel.strip_suffix(suffix)
                        && name.starts_with(stem)
                        && (name == stem || !implicit_test(name, suffix))
                    {
                        keys.push(format!("{directory}{rel}"));
                    }
                }
            }
        }
        if keys.is_empty() {
            return Err(format!("no matches for {prefix}*{suffix}"));
        }
        keys.sort_unstable();
        let mut dispatch = String::from("(k=>{switch(k){");
        for key in keys {
            let source = self.target(file, &key)?;
            let target = self.module_url(&self.logical(&source)?)?;
            enqueue(source);
            write!(
                dispatch,
                "case {}:return import({});",
                serde_json::to_string(&key).unwrap(),
                serde_json::to_string(&target).unwrap()
            )
            .unwrap();
        }
        dispatch.push_str("}return Promise.reject(new TypeError('Unknown dynamic import: '+k))})");
        Ok(dispatch)
    }

    pub(super) fn input(
        &self,
        source: &Source,
        inputs: &crate::inputs::Inputs,
    ) -> Result<(crate::Input, Option<String>), String> {
        match source {
            Source::Locales => Ok((
                crate::Input {
                    path: LOCALES.into(),
                    source: crate::locales::compile(&self.config.root, inputs)?,
                },
                None,
            )),
            Source::Empty => Ok((
                crate::Input {
                    path: EMPTY.into(),
                    source: "export default {}".into(),
                },
                None,
            )),
            Source::SvgText(file) => {
                inputs.resolved(file);
                let text =
                    fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
                Ok((
                    crate::Input {
                        path: self.logical(source)?,
                        source: crate::svg::text(&text),
                    },
                    None,
                ))
            }
            Source::File(file) => self.read(file, inputs),
        }
    }

    fn module(
        &self,
        source: &Source,
        enqueue: impl FnMut(Source),
        maps: bool,
        mut record: Option<&mut CachedScript>,
    ) -> Result<Script, String> {
        let untracked = Default::default();
        let inputs = record.as_ref().map_or(&untracked, |r| r.inputs.as_ref());
        let (input, css) = self.input(source, inputs)?;
        if let Some(css) = css {
            let code = if self.config.signing_key.is_some() {
                input.source
            } else {
                let sheet = serde_json::to_string(&css).unwrap();
                format!(
                    "{{const s=document.createElement('style');s.textContent={sheet};document.head.append(s)}}\n{}",
                    input.source
                )
            };
            return Ok(Script { code, map: None });
        }
        let mut locations = Vec::new();
        if let Some(r) = record.as_mut() {
            r.jsx = self.jsx(source, &input)?;
        }
        let code = self.emit(
            source,
            &input,
            enqueue,
            record.as_mut().map(|r| &mut r.requests),
            (maps && source.authored()).then_some(&mut locations),
        )?;
        let Script { mut code, mut map } = Script::new(&input, code, locations);
        if self.config.signing_key.is_some() {
            sheets::gate(&mut code, map.as_mut(), |path| {
                Ok(path
                    .starts_with("/_flyrail/")
                    .then(|| format!("{path}.css")))
            })?;
        }
        if let Some(record) = record
            && source.authored()
        {
            // Both matter: a comment can move a source line without changing the code,
            // and resolving an import differently can move columns in otherwise identical input.
            let mut hash = Sha256::new();
            hash.update(b"flyrail/js-map/v1");
            hash.update(input.source.len().to_le_bytes());
            hash.update(input.source.as_bytes());
            hash.update(code.as_bytes());
            write!(record.revision, "{:x}", hash.finalize()).unwrap();
        }
        Ok(Script { code, map })
    }

    fn emit(
        &self,
        source: &Source,
        input: &crate::Input,
        mut enqueue: impl FnMut(Source),
        mut requests: Option<&mut Vec<String>>,
        locations: Option<&mut Vec<[usize; 2]>>,
    ) -> Result<String, String> {
        let Source::File(file) = source else {
            return Ok(input.source.clone());
        };
        let jsx = self.jsx(source, input)?;
        flyrail::native(
            &input.source,
            jsx.as_ref(),
            self.config.environment(),
            |request| self.resolve_request(file, request, &mut enqueue, &mut requests),
            locations,
        )
        .map_err(|e| format!("{}: {e}", input.path))
    }

    fn resolve_request(
        &self,
        file: &Path,
        request: Request<'_>,
        enqueue: &mut impl FnMut(Source),
        requests: &mut Option<&mut Vec<String>>,
    ) -> Result<String, String> {
        let request = match request {
            Request::Literal(request) => request,
            Request::Pattern(prefix, suffix) => {
                if let Some(list) = requests {
                    list.push(String::new());
                }
                return self.dispatch(file, prefix, suffix, enqueue);
            }
        };
        if request == "proscenium/i18n" && !self.config.aliases.contains_key(request) {
            if let Some(list) = requests {
                list.push(request.into());
            }
            enqueue(Source::Locales);
            return self.module_url(LOCALES);
        }
        if let Some(url) = self.browser_url(file, request)? {
            if self.config.remote_path_aliases
                && let Some(list) = requests
            {
                list.push(String::new());
            }
            return Ok(url);
        }
        if let Some(list) = requests {
            list.push(request.into());
        }
        let source = self
            .target(file, request)
            .map_err(|e| format!("{request}: {e}"))?;
        let specifier = self.module_url(&self.logical(&source)?)?;
        enqueue(source);
        Ok(specifier)
    }
}

pub(crate) fn module(snapshot: &Snapshot, entry: &str) -> Result<String, Box<dyn Error>> {
    let project = snapshot.project()?;
    let file = project.entry(entry)?;
    if project.config.signing_key.is_some() && project.logical(&file)? != entry {
        return Err("asset path changed during resolution".into());
    }
    Ok(project
        .module(&file, |_| {}, project.config.source_maps, None)?
        .inline()?)
}

// Only advertise dependencies reached through fresh, already served modules. The browser
// requests everything else normally, including when a different worker renders the page.
pub(crate) fn import_map(
    snapshot: &Snapshot,
    roots: Vec<String>,
) -> Result<String, Box<dyn Error>> {
    let project = snapshot.project()?;
    let roots: std::collections::HashSet<_> = roots
        .iter()
        .filter_map(|name| project.entry(name).ok())
        .collect();
    let mut stack: Vec<_> = roots.iter().cloned().collect();
    let mut seen = std::collections::HashSet::new();
    let mut imports = std::collections::BTreeMap::new();
    while let Some(source) = stack.pop() {
        if !seen.insert(source.clone()) {
            continue;
        }
        let hit = snapshot.scripts.0.lock().unwrap().get(&source).cloned();
        let Some(script) = hit else { continue };
        if !script.fresh(&project, &source) {
            continue;
        }
        stack.extend(script.deps.iter().cloned());
        // Script src bypasses import maps. A cycle back to an entry must use its stable URL.
        if !roots.contains(&source) {
            let url = project.module_url(&project.logical(&source)?)?;
            let target = format!("{url}?v={}", &script.etag[..32]);
            imports.insert(url, target);
        }
    }
    if imports.is_empty() {
        return Ok(String::new());
    }
    Ok(format!(
        "{{\"imports\":{}}}",
        serde_json::to_string(&imports)?
    ))
}

// A miss asks Rails to take the ordinary build path, including diagnostics. A hit only
// transfers the validator and whether there is a map, never a copy of the cached body.
pub(crate) fn cached_tag(
    snapshot: &Snapshot,
    entry: &str,
    stylesheet: bool,
) -> Option<(String, bool)> {
    let project = snapshot.project().ok()?;
    let grouped = entry.strip_prefix("group:");
    let entry = grouped.unwrap_or(entry);
    let source = project.entry(entry).ok()?;
    if project.logical(&source).ok()? != entry {
        return None;
    }
    if grouped.is_some() {
        let files = group::cached(snapshot, &project, entry)?;
        let url = project.module_url(entry).ok()?;
        let key = if stylesheet { "css" } else { &url };
        if let Some(body) = files.get(key) {
            let map = files.get(&format!("{key}.map"));
            return Some((group_tag(body, map), map.is_some()));
        }
        if !stylesheet {
            return None;
        }
    }
    if stylesheet {
        return snapshot.sheets.cached_tag(&project, source);
    }
    let script = snapshot.scripts.0.lock().unwrap().get(&source)?.clone();
    script
        .fresh(&project, &source)
        .then(|| (script.etag.clone(), !script.revision.is_empty()))
}

fn group_tag(body: &str, map: Option<&String>) -> String {
    let mut hash = Sha256::new();
    hash.update(body.as_bytes());
    if let Some(map) = map {
        hash.update([0]);
        hash.update(map.as_bytes());
    }
    format!("{:x}", hash.finalize())
}

pub(crate) fn asset(
    snapshot: &Snapshot,
    entry: &str,
    stylesheet: bool,
    maps: bool,
) -> Result<(String, String, Option<String>), Box<dyn Error>> {
    let project = snapshot.project()?;
    let grouped = entry.strip_prefix("group:");
    let entry = grouped.unwrap_or(entry);
    let source = project.entry(entry)?;
    if project.logical(&source)? != entry {
        return Err("asset path changed during resolution".into());
    }
    if grouped.is_some() {
        let url = project.module_url(entry)?;
        let files = group::development(snapshot, entry)?;
        let key = if stylesheet { "css" } else { &url };
        if let Some(body) = files.get(key) {
            let json = files.get(&format!("{key}.map"));
            let revision = json.map_or_else(String::new, |map| group_tag(body, Some(map)));
            return Ok((body.clone(), revision, json.filter(|_| maps).cloned()));
        }
        if stylesheet {
            let sheet = project.mapped_sheet(source, &snapshot.sheets, maps)?;
            return Ok((sheet.code, sheet.revision, sheet.map));
        }
        // Import the canonical URL rather than serving a second copy of a cyclic entry.
        return Ok((
            format!("import {};", serde_json::to_string(&url)?),
            String::new(),
            None,
        ));
    }
    if stylesheet {
        let sheet = project.mapped_sheet(source, &snapshot.sheets, maps)?;
        return Ok((sheet.code, sheet.revision, sheet.map));
    }
    // Map requests still trace the current source and check its revision. Never hold the
    // shared lock during filesystem checks, resolution or compilation.
    let cache = !maps && project.config.signing_key.is_some();
    if cache {
        let hit = snapshot.scripts.0.lock().unwrap().get(&source).cloned();
        if let Some(hit) = hit
            && hit.fresh(&project, &source)
        {
            return Ok((hit.code.clone(), hit.revision.clone(), None));
        }
    }
    let mut record = CachedScript::default();
    if cache {
        if let Source::File(file) = &source
            && sheets::is_css(file)
        {
            let facade = snapshot.sheets.facade(&project, &source, file)?;
            let code = facade.code.clone();
            snapshot.scripts.0.lock().unwrap().insert(source, facade);
            return Ok((code, String::new(), None));
        }
        record.inputs = std::sync::Arc::new(crate::inputs::Inputs::recording());
    }
    let mut deps = Vec::new();
    let script = project.module(&source, |dep| deps.push(dep), maps, Some(&mut record))?;
    if cache {
        record.deps = deps;
        record.code = script.code.clone();
        record.etag = if record.revision.is_empty() {
            format!("{:x}", Sha256::digest(script.code.as_bytes()))
        } else {
            record.revision.clone()
        };
        let revision = record.revision.clone();
        snapshot
            .scripts
            .0
            .lock()
            .unwrap()
            .insert(source, std::sync::Arc::new(record));
        return Ok((script.code, revision, None));
    }
    let revision = record.revision;
    let map = script
        .map
        .map(|map| map.json(false))
        .transpose()?
        .map(String::from_utf8)
        .transpose()?;
    Ok((script.code, revision, map))
}

pub(crate) fn stylesheet(snapshot: &Snapshot, entry: &str) -> Result<String, Box<dyn Error>> {
    let project = snapshot.project()?;
    let source = project.entry(entry)?;
    if project.config.signing_key.is_some() && project.logical(&source)? == entry {
        return Ok(project.sheet(source, &snapshot.sheets)?);
    }
    if project.logical(&source)? != entry || !entry.ends_with(".css") {
        return Err("expected a canonical stylesheet path".into());
    }
    let Source::File(file) = source else {
        unreachable!()
    };
    let (_, css) = project.read(&file, &Default::default())?;
    css.ok_or_else(|| "expected stylesheet".into())
}

pub(crate) fn build(
    config: &Path,
    entry: &str,
    dir: &Path,
    walk: bool,
) -> Result<(), Box<dyn Error>> {
    let snapshot = Snapshot::load(config)?;
    let project = snapshot.project()?;
    let root = project.entry(entry)?;
    let start = url(&project.logical(&root)?)?;
    let mut parents = HashMap::from([(root.clone(), None::<Source>)]);
    let mut queue = VecDeque::from([root]);
    while let Some(file) = queue.pop_front() {
        let code = project
            .module(
                &file,
                |dep| {
                    if walk && !parents.contains_key(&dep) {
                        parents.insert(dep.clone(), Some(file.clone()));
                        queue.push_back(dep);
                    }
                },
                project.config.source_maps,
                None,
            )
            .map_err(|error| {
                let mut chain = vec![error];
                let mut current = &file;
                while let Some(parent) = &parents[current] {
                    chain.push(project.logical(parent).unwrap());
                    current = parent;
                }
                chain.reverse();
                chain.join(" -> ")
            })?;
        let target = dir.join(&url(&project.logical(&file)?)?[1..]);
        fs::create_dir_all(target.parent().unwrap())?;
        fs::write(target, code.inline()?)?;
    }
    println!("{start}");
    Ok(())
}
