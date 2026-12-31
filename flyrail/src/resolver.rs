//! Find the file behind an import, following Node's package rules and the `browser` field.
//! The caller chooses the base directory and decides which of the resulting files may be read.
use crate::inputs::Inputs;
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

/// Caches what scripts need for as long as it lives, so it must not outlive a request.
#[derive(Default)]
pub(crate) struct Resolver(Files);

#[derive(Default)]
struct Files {
    kinds: RwLock<HashMap<PathBuf, Kind>>,
    packages: RwLock<HashMap<PathBuf, Option<Arc<Package>>>>,
    real: RwLock<HashMap<PathBuf, PathBuf>>,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    File,
    Directory,
    Missing,
}

struct Package {
    dir: PathBuf,
    json: Value,
}

#[derive(Debug)]
pub(crate) enum ResolveError {
    NotFound(String),
    NotExported {
        subpath: String,
        package: PathBuf,
    },
    InvalidTarget {
        target: String,
        package: PathBuf,
    },
    /// The `browser` field maps `key` to false. A script gets an empty module in its place.
    Disabled {
        key: String,
        package: PathBuf,
    },
    Other(String),
}

impl From<String> for ResolveError {
    fn from(message: String) -> Self {
        Self::Other(message)
    }
}

impl From<&str> for ResolveError {
    fn from(message: &str) -> Self {
        Self::Other(message.into())
    }
}

impl ResolveError {
    /// Whether another place may still have the file. Invalid packages and requests are not missing.
    pub(crate) fn is_missing(&self) -> bool {
        matches!(self, Self::NotFound(_) | Self::NotExported { .. })
    }
}

impl fmt::Display for ResolveError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::NotFound(request) => write!(f, "Cannot find module '{request}'"),
            Self::NotExported { subpath, package } => {
                write!(f, "'{subpath}' is not exported by {}", manifest(package))
            }
            Self::InvalidTarget { target, package } => {
                write!(f, "invalid target {target} in {}", manifest(package))
            }
            Self::Disabled { key, package } => {
                let manifest = manifest(package);
                write!(f, "'{key}' is disabled by \"browser\" in {manifest}")
            }
            Self::Other(message) => f.write_str(message),
        }
    }
}

type Result<T, E = ResolveError> = std::result::Result<T, E>;

impl Resolver {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// The real path of the file that `request` names in the absolute directory `base`.
    ///
    /// `css` holds the inputs of the stylesheet that makes the request, and selects the CSS rules.
    /// Every path that decides the result is tracked there before it is read.
    pub(crate) fn resolve(
        &self,
        base: &Path,
        request: &str,
        conditions: &[String],
        css: Option<&Inputs>,
    ) -> Result<PathBuf> {
        // Shared entries may be older than the state that `css` would record for them.
        let fresh;
        let files = if css.is_some() {
            fresh = Files::default();
            &fresh
        } else {
            &self.0
        };
        let mut search = Search {
            files,
            css,
            conditions,
            redirects: Vec::new(),
        };
        let found = search.request(base, request)?;
        search.real(found)
    }

    /// Fails if the package that holds the script directory `dir` disables the package `request`.
    /// `resolve` checks this itself, but only for the directory that it searches from.
    pub(crate) fn reject_disabled(&self, dir: &Path, request: &str) -> Result<()> {
        let search = Search {
            files: &self.0,
            css: None,
            conditions: &[],
            redirects: Vec::new(),
        };
        match search.scope(dir)? {
            Some(package) if package.json["browser"].get(request) == Some(&Value::Bool(false)) => {
                Err(disabled(&package, request))
            }
            _ => Ok(()),
        }
    }
}

struct Search<'a> {
    files: &'a Files,
    css: Option<&'a Inputs>,
    conditions: &'a [String],
    // The `browser` entries being followed, each as a package directory and a key.
    redirects: Vec<(PathBuf, String)>,
}

/// What an `exports` or `imports` entry leads to. A null entry forbids the path, but an object in
/// which no condition matches lets the search go on.
enum Target {
    Undefined,
    Null,
    Path(PathBuf),
    // A package named by `imports`, which has already been searched.
    File(PathBuf),
}

impl Search<'_> {
    fn request(&mut self, base: &Path, request: &str) -> Result<PathBuf> {
        if request.starts_with('#') {
            return self.imports(base, request);
        }
        reject_query(request)?;
        if request.is_empty() || request.starts_with('/') {
            return Err(invalid_request(request));
        }
        if matches!(request.split('/').next(), Some("." | "..")) {
            return self
                .path(&join(base, request), names_directory(request))?
                .ok_or_else(|| ResolveError::NotFound(request.into()));
        }
        self.bare(base, request)
    }

    fn bare(&mut self, base: &Path, request: &str) -> Result<PathBuf> {
        let (name, subpath) = split_package(request).ok_or_else(|| invalid_request(request))?;
        if let Some(package) = self.scope(base)? {
            if package.json["name"] == name && !package.json["exports"].is_null() {
                return self.exports(&package, subpath);
            }
            if let Some(value) = package.json["browser"].get(request)
                && value != request
                && let Some(found) = self.redirect(&package, request, value)?
            {
                return Ok(found);
            }
        }
        for dir in base.ancestors().filter(|dir| !is_node_modules(dir)) {
            let root = dir.join("node_modules").join(name);
            if self.kind(&root) != Kind::Directory {
                if subpath.is_empty()
                    && let Some(found) = self.file(&root)?
                {
                    return Ok(found);
                }
                continue;
            }
            let package = self.package(&root)?;
            if let Some(package) = &package
                && !package.json["exports"].is_null()
            {
                return self.exports(package, subpath);
            }
            let path = join(&root, subpath);
            if !path.starts_with(&root) {
                return Err(invalid_request(request));
            }
            if path == root
                && let Some(package) = &package
                && let Some(found) = self.redirect_path(package, &root)?
            {
                return Ok(found);
            }
            if let Some(found) = self.path(&path, names_directory(subpath))? {
                return Ok(found);
            }
        }
        Err(ResolveError::NotFound(request.into()))
    }

    fn imports(&mut self, base: &Path, request: &str) -> Result<PathBuf> {
        if request == "#" {
            return Err(invalid_request(request));
        }
        let Some(package) = self.scope(base)? else {
            return Err(ResolveError::NotFound(request.into()));
        };
        let target = match package.json["imports"].as_object() {
            Some(imports) => self.entry(&package, imports, request, true)?,
            None => Target::Undefined,
        };
        match target {
            Target::File(found) => Ok(found),
            Target::Path(path) => self
                .path(&path, false)?
                .ok_or_else(|| ResolveError::NotFound(request.into())),
            Target::Undefined | Target::Null => Err(ResolveError::Other(format!(
                "'{request}' is not defined by \"imports\" in {}",
                manifest(&package.dir)
            ))),
        }
    }

    // `subpath` is empty or starts with a slash.
    fn exports(&mut self, package: &Package, subpath: &str) -> Result<PathBuf> {
        let key = format!(".{subpath}");
        let exports = &package.json["exports"];
        let mut subpaths = false;
        if let Some(map) = exports.as_object() {
            subpaths = map.keys().any(|key| key.starts_with('.'));
            if subpaths && !map.keys().all(|key| key.starts_with('.')) {
                return Err(ResolveError::Other(format!(
                    "\"exports\" mixes subpaths and conditions in {}",
                    manifest(&package.dir)
                )));
            }
        }
        let target = match exports.as_object() {
            Some(map) if subpaths => self.entry(package, map, &key, false)?,
            _ if subpath.is_empty() => self.target(package, exports, None, false)?,
            _ => Target::Undefined,
        };
        let (Target::Path(path) | Target::File(path)) = target else {
            return Err(ResolveError::NotExported {
                subpath: key,
                package: package.dir.clone(),
            });
        };
        self.path(&path, false)?
            .ok_or_else(|| ResolveError::NotFound(path.display().to_string()))
    }

    // Finds the most specific key for `request` in an `exports` or `imports` object.
    fn entry(
        &mut self,
        package: &Package,
        map: &Map<String, Value>,
        request: &str,
        imports: bool,
    ) -> Result<Target> {
        if request.ends_with('/') {
            return Ok(Target::Undefined);
        }
        if !request.contains('*')
            && let Some(value) = map.get(request)
        {
            return self.target(package, value, None, imports);
        }
        let mut best = None;
        let mut best_rank = (0, false, 0);
        for (key, value) in map {
            let (prefix, suffix, star) = match key.split_once('*') {
                Some((prefix, suffix)) if !suffix.contains('*') => (prefix, suffix, true),
                // Node dropped folder mappings, but published packages still have them.
                None if key.ends_with('/') => (key.as_str(), "", false),
                _ => continue,
            };
            let rank = (prefix.len() + usize::from(star), star, key.len());
            if rank > best_rank
                && request.len() > prefix.len() + suffix.len()
                && request.starts_with(prefix)
                && request.ends_with(suffix)
            {
                let text = &request[prefix.len()..request.len() - suffix.len()];
                best = Some((value, Match { text, star }));
                best_rank = rank;
            }
        }
        match best {
            Some((value, matched)) => self.target(package, value, Some(matched), imports),
            None => Ok(Target::Undefined),
        }
    }

    fn target(
        &mut self,
        package: &Package,
        value: &Value,
        matched: Option<Match>,
        imports: bool,
    ) -> Result<Target> {
        match value {
            Value::Null => Ok(Target::Null),
            Value::String(target) => self.target_path(package, target, matched, imports),
            Value::Object(conditions) => {
                for (name, value) in conditions {
                    if self.applies(name) {
                        let target = self.target(package, value, matched, imports)?;
                        if !matches!(target, Target::Undefined) {
                            return Ok(target);
                        }
                    }
                }
                Ok(Target::Undefined)
            }
            Value::Array(values) => {
                let mut last = Ok(if values.is_empty() {
                    Target::Null
                } else {
                    Target::Undefined
                });
                for value in values {
                    match self.target(package, value, matched, imports) {
                        Ok(Target::Undefined) => {}
                        Ok(Target::Null) => last = Ok(Target::Null),
                        Err(error)
                            if error.is_missing()
                                || matches!(error, ResolveError::InvalidTarget { .. }) =>
                        {
                            last = Err(error);
                        }
                        result => return result,
                    }
                }
                last
            }
            Value::Bool(_) | Value::Number(_) => Err(invalid_target(package, value)),
        }
    }

    fn target_path(
        &mut self,
        package: &Package,
        target: &str,
        matched: Option<Match>,
        imports: bool,
    ) -> Result<Target> {
        let invalid = || invalid_target(package, target);
        let fill = || match matched {
            Some(Match { text, star: true }) => Ok(target.replace('*', text)),
            Some(Match { text, star: false }) if target.ends_with('/') => {
                Ok(format!("{target}{text}"))
            }
            Some(_) => Err(invalid()),
            None => Ok(target.to_owned()),
        };
        let Some(path) = target.strip_prefix("./") else {
            if !imports || target.is_empty() || target.starts_with(['.', '/', '#']) {
                return Err(invalid());
            }
            return self.request(&package.dir, &fill()?).map(Target::File);
        };
        if has_unsafe_segment(path) {
            return Err(invalid());
        }
        if let Some(Match { text, .. }) = matched
            && has_unsafe_segment(text)
        {
            return Err(invalid_request(text));
        }
        let path = fill()?;
        reject_query(&path)?;
        Ok(Target::Path(join(&package.dir, &path)))
    }

    fn applies(&self, condition: &str) -> bool {
        match condition {
            "default" => true,
            "style" if self.css.is_some() => true,
            "import" if self.css.is_some() => false,
            _ => self.conditions.iter().any(|name| name == condition),
        }
    }

    fn path(&mut self, path: &Path, directory: bool) -> Result<Option<PathBuf>> {
        if !directory && let Some(found) = self.file(path)? {
            return Ok(Some(found));
        }
        self.directory(path)
    }

    fn file(&mut self, path: &Path) -> Result<Option<PathBuf>> {
        if let Some(found) = self.exact(path)? {
            return Ok(Some(found));
        }
        for extension in self.extensions() {
            let mut name = path.as_os_str().to_owned();
            name.push(extension);
            if let Some(found) = self.exact(Path::new(&name))? {
                return Ok(Some(found));
            }
        }
        Ok(None)
    }

    // Ignores `exports`, which applies only to a package that is requested by name.
    fn directory(&mut self, dir: &Path) -> Result<Option<PathBuf>> {
        if let Some(package) = self.package(dir)? {
            let fields: &[&str] = if self.css.is_some() {
                &["style", "main"]
            } else {
                &["module", "browser", "main"]
            };
            for main in fields
                .iter()
                .filter_map(|name| package.json[*name].as_str())
            {
                let path = join(dir, main);
                if !names_directory(main)
                    && let Some(found) = self.file(&path)?
                {
                    return Ok(Some(found));
                }
                if let Some(found) = self.index(&path)? {
                    return Ok(Some(found));
                }
            }
        }
        self.index(dir)
    }

    fn index(&mut self, dir: &Path) -> Result<Option<PathBuf>> {
        for extension in self.extensions() {
            if let Some(found) = self.exact(&dir.join(format!("index{extension}")))? {
                return Ok(Some(found));
            }
        }
        Ok(None)
    }

    // The file at `path`, or the one that the `browser` field of its package puts in its place.
    fn exact(&mut self, path: &Path) -> Result<Option<PathBuf>> {
        if let Some(dir) = path.parent()
            && let Some(package) = self.scope(dir)?
            && let Some(found) = self.redirect_path(&package, path)?
        {
            return Ok(Some(found));
        }
        // Skips a `main` that is a script, so that a stylesheet's `index.css` is still found.
        let allowed = self.css.is_none() || path.extension().is_some_and(|ext| ext == "css");
        Ok((allowed && self.kind(path) == Kind::File).then(|| path.to_owned()))
    }

    fn redirect_path(&mut self, package: &Package, path: &Path) -> Result<Option<PathBuf>> {
        let Some(browser) = package.json["browser"].as_object() else {
            return Ok(None);
        };
        let name = path.file_name().and_then(|name| name.to_str());
        for (key, value) in browser {
            // Comparing the last part first avoids building a path for most keys.
            let last = key.rsplit('/').next();
            if (names_directory(key) || last == name) && join(&package.dir, key) == path {
                if value.as_str().is_some_and(|value| {
                    value.starts_with('.') && join(&package.dir, value) == path
                }) {
                    return Ok(None);
                }
                return self.redirect(package, key, value);
            }
        }
        Ok(None)
    }

    fn redirect(&mut self, package: &Package, key: &str, value: &Value) -> Result<Option<PathBuf>> {
        let request = match value {
            Value::String(request) => request,
            Value::Bool(false) => return Err(disabled(package, key)),
            _ => return Ok(None),
        };
        if self
            .redirects
            .iter()
            .any(|(dir, active)| *dir == package.dir && active == key)
        {
            return Err(ResolveError::Other(format!(
                "'{key}' leads back to itself through \"browser\" in {}",
                manifest(&package.dir)
            )));
        }
        self.redirects.push((package.dir.clone(), key.to_owned()));
        let found = self.request(&package.dir, request);
        self.redirects.pop();
        found.map(Some)
    }

    fn extensions(&self) -> &'static [&'static str] {
        if self.css.is_some() {
            &[".css"]
        } else {
            &[".js", ".jsx", ".mjs", ".css", ".json"]
        }
    }

    // The nearest package.json. A package without one does not belong to the app around it.
    fn scope(&self, dir: &Path) -> Result<Option<Arc<Package>>> {
        for dir in dir.ancestors().take_while(|dir| !is_node_modules(dir)) {
            if let Some(package) = self.package(dir)? {
                return Ok(Some(package));
            }
        }
        Ok(None)
    }

    fn package(&self, dir: &Path) -> Result<Option<Arc<Package>>> {
        if let Some(package) = self.files.packages.read().unwrap().get(dir) {
            return Ok(package.clone());
        }
        let file = dir.join("package.json");
        self.track(&file);
        let failed =
            |error: &dyn fmt::Display| ResolveError::Other(format!("{}: {error}", file.display()));
        let package = match fs::read(&file) {
            Ok(source) => {
                let source = source.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&source);
                Some(Arc::new(Package {
                    dir: dir.to_owned(),
                    json: serde_json::from_slice(source).map_err(|e| failed(&e))?,
                }))
            }
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::NotFound | ErrorKind::NotADirectory | ErrorKind::IsADirectory
                ) =>
            {
                None
            }
            Err(error) => return Err(failed(&error)),
        };
        let mut packages = self.files.packages.write().unwrap();
        packages.insert(dir.to_owned(), package.clone());
        Ok(package)
    }

    fn kind(&self, path: &Path) -> Kind {
        if let Some(kind) = self.files.kinds.read().unwrap().get(path) {
            return *kind;
        }
        self.track(path);
        let kind = match fs::metadata(path) {
            Ok(metadata) if metadata.is_file() => Kind::File,
            Ok(metadata) if metadata.is_dir() => Kind::Directory,
            _ => Kind::Missing,
        };
        let mut kinds = self.files.kinds.write().unwrap();
        kinds.insert(path.to_owned(), kind);
        kind
    }

    // `kind` has already tracked the path, with the directory that holds it.
    fn real(&self, path: PathBuf) -> Result<PathBuf> {
        if let Some(real) = self.files.real.read().unwrap().get(&path) {
            return Ok(real.clone());
        }
        let real = path
            .canonicalize()
            .map_err(|e| ResolveError::Other(format!("{}: {e}", path.display())))?;
        let mut cache = self.files.real.write().unwrap();
        cache.insert(path, real.clone());
        Ok(real)
    }

    fn track(&self, path: &Path) {
        if let Some(inputs) = self.css {
            inputs.track(path);
        }
    }
}

/// The part of a request that a pattern or folder key leaves open.
#[derive(Clone, Copy)]
struct Match<'a> {
    text: &'a str,
    star: bool,
}

// Splits `@scope/name/a/b` into `@scope/name` and `/a/b`.
fn split_package(request: &str) -> Option<(&str, &str)> {
    let mut end = request.find('/');
    if request.starts_with('@') {
        let name = end? + 1;
        end = request[name..].find('/').map(|at| name + at);
        if end.unwrap_or(request.len()) == name {
            return None;
        }
    }
    let (name, subpath) = request.split_at(end.unwrap_or(request.len()));
    let valid = !name.starts_with('.')
        && !name.contains(['\\', '%'])
        && !name.split('/').any(|part| matches!(part, "." | ".."));
    valid.then_some((name, subpath))
}

// Joins by name alone, as a browser does with URLs, so `..` does not follow symlinks.
fn join(base: &Path, path: &str) -> PathBuf {
    let mut joined = base.to_owned();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                joined.pop();
            }
            _ => joined.push(part),
        }
    }
    joined
}

fn names_directory(path: &str) -> bool {
    matches!(path.rsplit('/').next(), Some("" | "." | ".."))
}

fn is_node_modules(dir: &Path) -> bool {
    dir.file_name().is_some_and(|name| name == "node_modules")
}

fn has_unsafe_segment(path: &str) -> bool {
    path.split(['/', '\\'])
        .any(|part| matches!(part, "." | "..") || part.eq_ignore_ascii_case("node_modules"))
}

fn reject_query(request: &str) -> Result<()> {
    if request.contains(['?', '#']) {
        return Err(ResolveError::Other(format!(
            "unsupported asset query: {request}"
        )));
    }
    Ok(())
}

fn invalid_request(request: &str) -> ResolveError {
    ResolveError::Other(format!("invalid module request '{request}'"))
}

fn invalid_target(package: &Package, target: impl fmt::Display) -> ResolveError {
    ResolveError::InvalidTarget {
        target: target.to_string(),
        package: package.dir.clone(),
    }
}

fn disabled(package: &Package, key: &str) -> ResolveError {
    ResolveError::Disabled {
        key: key.into(),
        package: package.dir.clone(),
    }
}

fn manifest(package: &Path) -> String {
    package.join("package.json").display().to_string()
}

#[cfg(test)]
mod tests;
