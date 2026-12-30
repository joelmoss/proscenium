#[cfg(test)]
mod tests;

use super::{Project, Source, flyrail};
use crate::inputs::Inputs;
use crate::styles::{Sheet, Style, Trace};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub(crate) struct Cache(Mutex<HashMap<PathBuf, Arc<Node>>>);

struct Node {
    inputs: Inputs,
    jsx: Option<crate::emit::Jsx>,
    css: Option<Style>,
    imports: Vec<String>,
}

fn is_css(file: &Path) -> bool {
    file.extension().is_some_and(|ext| ext == "css")
}

impl Cache {
    // Cache parsed requests, not their resolution. A newly added file can shadow the old
    // target without changing the importer. Never hold the graph lock over filesystem I/O.
    // A stylesheet is compiled again the first time that its origins are wanted.
    fn node(
        &self,
        project: &Project<'_>,
        source: &Source,
        file: &Path,
        maps: bool,
    ) -> Result<Arc<Node>, String> {
        let cached = self.0.lock().unwrap().get(file).cloned();
        if let Some(node) = cached
            && (!maps || node.css.as_ref().is_none_or(Style::is_traced))
            && node.inputs.fresh()
            && node
                .jsx
                .as_ref()
                .is_none_or(|jsx| project.jsx_unchanged(source, jsx))
        {
            return Ok(node);
        }
        let inputs = Inputs::recording();
        let mut imports = Vec::new();
        let mut jsx = None;
        let css = if is_css(file) {
            let trace = if maps {
                Trace::Origins
            } else {
                Trace::Revision
            };
            Some(project.style(file, &inputs, trace)?.2)
        } else {
            let (input, _) = project.read(file, &inputs)?;
            jsx = project.jsx(source, &input)?;
            for edge in flyrail::stylesheet_edges(&input.source, jsx.as_ref())? {
                if edge.kind == "static"
                    && edge.path != "proscenium/i18n"
                    // Compiling the module itself reports a rejected import.
                    && matches!(project.browser_url(file, &edge.path), Ok(None))
                {
                    imports.push(edge.path.into_owned());
                }
            }
            None
        };
        let node = Arc::new(Node {
            inputs,
            jsx,
            css,
            imports,
        });
        self.0.lock().unwrap().insert(file.to_owned(), node.clone());
        Ok(node)
    }
}

impl Project<'_> {
    pub(super) fn sheet(&self, root: Source, cache: &Cache) -> Result<String, String> {
        let nodes = self.style_nodes(root, cache, false)?;
        let styles = nodes.iter().filter_map(|node| node.css.as_ref());
        crate::styles::concat(styles, true)
    }

    // The production file of a single stylesheet has no newline at its end.
    pub(super) fn mapped_sheet(
        &self,
        root: Source,
        cache: &Cache,
        maps: bool,
    ) -> Result<Sheet, String> {
        let standalone =
            self.config.relative_modules && matches!(&root, Source::File(file) if is_css(file));
        let nodes = self.style_nodes(root, cache, maps)?;
        let styles: Vec<_> = nodes.iter().filter_map(|node| node.css.as_ref()).collect();
        Sheet::new(&styles, !standalone, maps)
    }

    // The stylesheets that `root` loads, in order. Follow only static edges. A lazy root gets its
    // own walk when requested.
    fn style_nodes(
        &self,
        root: Source,
        cache: &Cache,
        maps: bool,
    ) -> Result<Vec<Arc<Node>>, String> {
        let mut stack = vec![root];
        let mut seen = HashSet::new();
        let mut nodes = Vec::new();
        while let Some(source) = stack.pop() {
            if !seen.insert(source.clone()) {
                continue;
            }
            let Source::File(file) = &source else {
                continue;
            };
            let node = cache.node(self, &source, file, maps)?;
            for request in node.imports.iter().rev() {
                stack.push(self.target(file, request)?);
            }
            if node.css.is_some() {
                nodes.push(node);
            }
        }
        Ok(nodes)
    }
}

// Transform only actual dynamic import operands in compiler output, including generated
// template dispatch cases. Keep the literal inside import() for dependency versioning.
pub(super) fn gate(
    code: &mut String,
    map: Option<&mut crate::sourcemap::OwnedMap>,
    mut sheet: impl FnMut(&str) -> Result<Option<String>, String>,
) -> Result<(), String> {
    if !code.contains("import(") {
        return Ok(());
    }
    let mut edits = Vec::new();
    for edge in flyrail::parse(code, false)? {
        if edge.kind != "dynamic" {
            continue;
        }
        let std::borrow::Cow::Borrowed(path) = edge.path else {
            continue;
        };
        let Some(url) = sheet(path)? else { continue };
        let offset = path.as_ptr() as usize - code.as_ptr() as usize;
        let start = code[..offset]
            .rfind("import(")
            .ok_or("missing dynamic import")?;
        let url = serde_json::to_string(&url).unwrap();
        let path = serde_json::to_string(path).unwrap();
        let loader = format!(
            r#"(()=>{{const h=new URL({url},import.meta.url).href;let l=Array.from(document.querySelectorAll('link[rel=stylesheet]')).find(e=>e.href===h);return new Promise((ok,fail)=>{{if(l?.sheet)return ok();l??=document.createElement('link');l.addEventListener('load',()=>ok(),{{once:true}});l.addEventListener('error',()=>{{l.remove();fail(new Error('Stylesheet failed: '+h))}},{{once:true}});if(!l.isConnected){{l.rel='stylesheet';l.href=h;document.head.append(l)}}}}).then(()=>import({path}))}})"#
        );
        edits.push((start, loader));
    }
    if let Some(map) = map {
        crate::sourcemap::relocate::shift(
            map,
            code,
            edits
                .iter()
                .map(|(start, loader)| (start + 6, loader.encode_utf16().count() - 6)),
        );
    }
    for (start, loader) in edits.into_iter().rev() {
        code.replace_range(start..start + 6, &loader);
    }
    Ok(())
}
