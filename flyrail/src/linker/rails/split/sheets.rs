#[cfg(test)]
mod tests;

use super::{Project, Source, flyrail};
use crate::inputs::Inputs;
use crate::styles::{Sheet, Style, Trace};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};

#[derive(Default)]
pub(crate) struct Cache {
    nodes: Mutex<HashMap<PathBuf, Arc<Node>>>,
    sheets: Mutex<HashMap<Source, Arc<Validator>>>,
}

struct Validator {
    styles: Vec<Weak<Node>>,
    tag: String,
    mapped: bool,
}

struct Node {
    inputs: Arc<Inputs>,
    jsx: Option<crate::emit::Jsx>,
    css: Option<Style>,
    facade: Option<Arc<super::CachedScript>>,
    imports: Vec<String>,
}

pub(super) fn is_css(file: &Path) -> bool {
    file.extension().is_some_and(|ext| ext == "css")
}

impl Cache {
    // Either request can arrive first. Both products must track exactly the same CSS inputs.
    pub(super) fn facade(
        &self,
        project: &Project<'_>,
        source: &Source,
        file: &Path,
    ) -> Result<Arc<super::CachedScript>, String> {
        let node = self.node(project, source, file, false)?;
        Ok(node.facade.as_ref().unwrap().clone())
    }

    // Re-resolve static edges, but don't parse, concatenate or map any files. The ordered
    // list of CSS nodes determines the response even if the graph that led to them changed.
    pub(super) fn cached_tag(&self, project: &Project<'_>, root: Source) -> Option<(String, bool)> {
        let prior = self.sheets.lock().unwrap().get(&root)?.clone();
        let nodes = project
            .walk_styles(
                root,
                |source, file| self.lookup(project, source, file, false).ok_or(()),
                |_| (),
            )
            .ok()?;
        (nodes.len() == prior.styles.len()
            && nodes
                .iter()
                .zip(&prior.styles)
                .all(|(node, old)| old.as_ptr() == Arc::as_ptr(node)))
        .then(|| (prior.tag.clone(), prior.mapped))
    }

    fn lookup(
        &self,
        project: &Project<'_>,
        source: &Source,
        file: &Path,
        maps: bool,
    ) -> Option<Arc<Node>> {
        let node = self.nodes.lock().unwrap().get(file)?.clone();
        ((!maps || node.css.as_ref().is_none_or(Style::is_traced))
            && node.inputs.fresh()
            && node
                .jsx
                .as_ref()
                .is_none_or(|jsx| project.jsx_unchanged(source, jsx)))
        .then_some(node)
    }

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
        if let Some(node) = self.lookup(project, source, file, maps) {
            return Ok(node);
        }
        let inputs = Arc::new(Inputs::recording());
        let mut facade = None;
        let mut imports = Vec::new();
        let mut jsx = None;
        let css = if is_css(file) {
            let trace = if maps {
                Trace::Origins
            } else {
                Trace::Revision
            };
            let (_, code, style) = project.style(file, &inputs, trace)?;
            if project.config.signing_key.is_some() {
                use sha2::{Digest, Sha256};
                facade = Some(Arc::new(super::CachedScript {
                    inputs: inputs.clone(),
                    etag: format!("{:x}", Sha256::digest(code.as_bytes())),
                    code,
                    ..Default::default()
                }));
            }
            Some(style)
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
            facade,
            imports,
        });
        self.nodes
            .lock()
            .unwrap()
            .insert(file.to_owned(), node.clone());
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
        let nodes = self.style_nodes(root.clone(), cache, maps)?;
        let styles: Vec<_> = nodes.iter().filter_map(|node| node.css.as_ref()).collect();
        let sheet = Sheet::new(&styles, !standalone, maps)?;
        if self.config.signing_key.is_some() {
            use sha2::{Digest, Sha256};
            let mapped = !sheet.revision.is_empty();
            let tag = if mapped {
                sheet.revision.clone()
            } else {
                format!("{:x}", Sha256::digest(sheet.code.as_bytes()))
            };
            let validator = Validator {
                styles: nodes.iter().map(Arc::downgrade).collect(),
                tag,
                mapped,
            };
            cache
                .sheets
                .lock()
                .unwrap()
                .insert(root, Arc::new(validator));
        }
        Ok(sheet)
    }

    // The stylesheets that `root` loads, in order. Follow only static edges. A lazy root gets its
    // own walk when requested.
    fn style_nodes(
        &self,
        root: Source,
        cache: &Cache,
        maps: bool,
    ) -> Result<Vec<Arc<Node>>, String> {
        self.walk_styles(
            root,
            |source, file| cache.node(self, source, file, maps),
            std::convert::identity,
        )
    }

    fn walk_styles<E>(
        &self,
        root: Source,
        mut lookup: impl FnMut(&Source, &Path) -> Result<Arc<Node>, E>,
        error: impl Fn(String) -> E,
    ) -> Result<Vec<Arc<Node>>, E> {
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
            let node = lookup(&source, file)?;
            for request in node.imports.iter().rev() {
                stack.push(self.target(file, request).map_err(&error)?);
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
