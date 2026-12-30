//! Preserve the browser's module graph, including live bindings, async cycles and import().
//! The two delivery modes differ only in which resolved modules the caller asks us to emit.
pub(crate) mod check;
pub(crate) mod group;
pub(super) mod sheets;
mod versions;
use super::{Project, Snapshot, flyrail};
use crate::emit::Request;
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
enum Source {
    File(PathBuf),
    Locales,
}

impl Source {
    fn authored(&self) -> bool {
        matches!(self, Source::File(file) if matches!(file.extension().and_then(|e| e.to_str()), Some("js" | "jsx" | "mjs")))
    }
}

#[derive(Clone, Default)]
struct Script {
    code: String,
    map: Option<OwnedMap>,
}

impl Script {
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
        use hmac::{Hmac, Mac};
        let mut mac = Hmac::<sha2::Sha256>::new_from_slice(key.as_bytes()).unwrap();
        mac.update(logical.as_bytes());
        let tag = mac.finalize().into_bytes();
        let path = url(logical)?;
        Ok(format!("/_flyrail/{tag:x}{}", &path["/_flyrail".len()..]))
    }

    fn logical(&self, source: &Source) -> Result<String, String> {
        match source {
            Source::File(path) => Ok(self.identity(path)?.1),
            Source::Locales => Ok(LOCALES.into()),
        }
    }

    fn entry(&self, entry: &str) -> Result<Source, String> {
        if entry.trim_start_matches('/') == &LOCALES[1..] {
            return Ok(Source::Locales);
        }
        self.locate(
            &self.config.root,
            &format!("/{}", entry.trim_start_matches('/')),
        )
        .map(Source::File)
    }

    pub(super) fn external(&self, request: &str) -> bool {
        if request.starts_with("https://")
            || request.starts_with("http://")
            || request.starts_with("//")
        {
            return true;
        }
        if request.starts_with('/') && request.split(['?', '#']).next().unwrap().ends_with(".rjs") {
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
        if !prefix.ends_with('/')
            || prefix == "/"
            || (matches!(prefix, "./" | "../") && !suffix.starts_with('/'))
            || prefix.contains(['\\', '#', '?'])
            || suffix.contains(['\\', '#', '?'])
            || ![".js", ".mjs", ".jsx", ".css"]
                .iter()
                .any(|ext| suffix.ends_with(ext))
        {
            return Err("computed dynamic import needs a fixed directory and suffix".into());
        }
        let dir = if prefix.starts_with("./") || prefix.starts_with("../") {
            file.parent().unwrap().join(prefix)
        } else if let Some(relative) = prefix.strip_prefix('/') {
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
                    pending.push(entry.path());
                } else if kind.is_file() {
                    let path = entry.path();
                    let rel = path
                        .strip_prefix(&root)
                        .unwrap()
                        .to_str()
                        .ok_or("non-UTF8 asset path")?
                        .replace(std::path::MAIN_SEPARATOR, "/");
                    if let Some(open) = rel.strip_suffix(suffix)
                        && !implicit_test(open, suffix)
                    {
                        keys.push(format!("{prefix}{rel}"));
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
            let path = self.locate(file, &key)?;
            let target = self.module_url(&self.identity(&path)?.1)?;
            enqueue(Source::File(path));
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

    fn input(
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
            Source::File(file) => self.read(file, inputs),
        }
    }

    fn module(
        &self,
        source: &Source,
        enqueue: impl FnMut(Source),
        maps: bool,
        revision: Option<&mut String>,
    ) -> Result<Script, String> {
        let (input, css) = self.input(source, &Default::default())?;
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
        let mut code = self.emit(
            source,
            &input,
            enqueue,
            None,
            (maps && source.authored()).then_some(&mut locations),
        )?;
        let mut map = if locations.is_empty() {
            None
        } else {
            let mut map = SourceMap::default();
            map.queue(&input.path, &input.source, locations, 0);
            map.finish(&code, false);
            Some(map.into_owned())
        };
        if self.config.signing_key.is_some() {
            sheets::gate(&mut code, map.as_mut(), |path| {
                Ok(path
                    .starts_with("/_flyrail/")
                    .then(|| format!("{path}.css")))
            })?;
        }
        if let Some(revision) = revision
            && source.authored()
        {
            // Both matter: a comment can move a source line without changing the code,
            // and resolving an import differently can move columns in otherwise identical input.
            let mut hash = Sha256::new();
            hash.update(b"flyrail/js-map/v1");
            hash.update(input.source.len().to_le_bytes());
            hash.update(input.source.as_bytes());
            hash.update(code.as_bytes());
            write!(revision, "{:x}", hash.finalize()).unwrap();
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
        flyrail::native(
            &input.source,
            input.path.ends_with(".jsx"),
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
        if self.external(request) {
            if request.starts_with("./") || request.starts_with("../") {
                return Err(format!("external must use a root URL: {request}"));
            }
            return Ok(request.to_owned());
        }
        if let Some(list) = requests {
            list.push(request.into());
        }
        let path = self
            .locate(file, request)
            .map_err(|e| format!("{request}: {e}"))?;
        let specifier = self.module_url(&self.identity(&path)?.1)?;
        enqueue(Source::File(path));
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

pub(crate) fn asset(
    snapshot: &Snapshot,
    entry: &str,
    stylesheet: bool,
    maps: bool,
) -> Result<(String, String, Option<String>), Box<dyn Error>> {
    let project = snapshot.project()?;
    let source = project.entry(entry)?;
    if project.logical(&source)? != entry {
        return Err("asset path changed during resolution".into());
    }
    if stylesheet {
        let sheet = project.mapped_sheet(source, &snapshot.sheets, maps)?;
        return Ok((sheet.code, sheet.revision, sheet.map));
    }
    let mut revision = String::new();
    let script = project.module(&source, |_| {}, maps, Some(&mut revision))?;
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
