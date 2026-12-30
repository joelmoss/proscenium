//! Emit one module for Bun's test runner, with the file behind each import. Bun's resolve hook
//! cannot wait for an answer, so it needs them all before it asks. There is no document, so
//! stylesheets are never loaded: a CSS file is only its JS facade.
#[cfg(test)]
mod tests;

use super::{Project, Request, Script, Snapshot, Source, flyrail};
use serde::Serialize;
use std::collections::BTreeMap;
use std::error::Error;
use std::path::PathBuf;

/// Each specifier in the emitted code that the caller has to load, and the file that Bun can use
/// for it. `None` is a module without a usable file: a generated one, or one that Rails serves.
type Imports = BTreeMap<String, Option<PathBuf>>;

#[derive(Serialize)]
struct Module {
    code: String,
    imports: Imports,
}

// Bun would parse any other file by itself, as something other than what we emit.
fn physical(source: Source) -> Option<PathBuf> {
    let authored = source.authored();
    match source {
        Source::File(file) if authored => Some(file),
        _ => None,
    }
}

impl Project<'_> {
    fn test_module(&self, source: &Source, maps: bool) -> Result<(Script, Imports), String> {
        let mut imports = Imports::new();
        let (input, css) = self.input(source, &Default::default())?;
        let file = match source {
            Source::File(file) if css.is_none() => file,
            _ => {
                let code = input.source;
                return Ok((Script { code, map: None }, imports));
            }
        };
        let jsx = self.jsx(source, &input)?;
        let mut locations = Vec::new();
        let code = flyrail::native(
            &input.source,
            jsx.as_ref(),
            self.config.environment(),
            |request| {
                let literal = matches!(request, Request::Literal(_));
                let mut deps = Vec::new();
                let emitted =
                    self.resolve_request(file, request, &mut |dep| deps.push(dep), &mut None)?;
                if !literal {
                    // `emitted` is the code that chooses between these.
                    for dep in deps {
                        let url = self.module_url(&self.logical(&dep)?)?;
                        imports.insert(url, physical(dep));
                    }
                } else if let Some(dep) = deps.pop() {
                    imports.insert(emitted.clone(), physical(dep));
                } else if emitted.starts_with('/') && !emitted.starts_with("//") {
                    imports.insert(emitted.clone(), None);
                }
                Ok(emitted)
            },
            (maps && source.authored()).then_some(&mut locations),
        )
        .map_err(|e| format!("{}: {e}", input.path))?;
        Ok((Script::new(&input, code, locations), imports))
    }
}

pub(crate) fn module(
    snapshot: &Snapshot,
    entry: &str,
    maps: bool,
) -> Result<String, Box<dyn Error>> {
    let project = snapshot.project()?;
    let source = project.entry(entry)?;
    if project.logical(&source)? != entry {
        return Err("asset path changed during resolution".into());
    }
    let (script, imports) = project.test_module(&source, maps)?;
    let code = script.inline()?;
    Ok(serde_json::to_string(&Module { code, imports })?)
}
