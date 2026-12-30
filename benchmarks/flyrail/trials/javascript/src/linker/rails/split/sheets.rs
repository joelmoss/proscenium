use super::{Project, Source, flyrail};
use crate::inputs::Inputs;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub(crate) struct Cache(Mutex<HashMap<PathBuf, Arc<Node>>>);

struct Node {
    inputs: Inputs,
    css: Option<String>,
    imports: Vec<String>,
}

impl Cache {
    // Cache parsed requests, not their resolution. A newly added file can shadow the old
    // target without changing the importer. Never hold the graph lock over filesystem I/O.
    fn node(&self, project: &Project<'_>, file: &Path) -> Result<Arc<Node>, String> {
        let cached = self.0.lock().unwrap().get(file).cloned();
        if let Some(node) = cached
            && node.inputs.fresh()
        {
            return Ok(node);
        }
        let inputs = Inputs::recording();
        let (input, css) = project.read(file, &inputs)?;
        let mut imports = Vec::new();
        if css.is_none() {
            let jsx = input.path.ends_with(".jsx");
            for edge in flyrail::parse(&input.source, jsx)? {
                if edge.kind == "static"
                    && !project.external(&edge.path)
                    && edge.path != "proscenium/i18n"
                {
                    imports.push(edge.path.into_owned());
                }
            }
        }
        let node = Arc::new(Node {
            inputs,
            css,
            imports,
        });
        self.0.lock().unwrap().insert(file.to_owned(), node.clone());
        Ok(node)
    }
}

impl Project<'_> {
    // Follow only static edges. A lazy root gets its own walk when requested.
    pub(super) fn sheet(&self, root: Source, cache: &Cache) -> Result<String, String> {
        let mut stack = vec![root];
        let mut seen = HashSet::new();
        let mut sheet = String::new();
        while let Some(source) = stack.pop() {
            if !seen.insert(source.clone()) {
                continue;
            }
            let Source::File(file) = source else { continue };
            let node = cache.node(self, &file)?;
            if let Some(css) = &node.css {
                sheet.push_str(css);
                sheet.push('\n');
            }
            for request in node.imports.iter().rev() {
                stack.push(Source::File(self.locate(&file, request)?));
            }
        }
        Ok(sheet)
    }
}

// Transform only actual dynamic import operands in compiler output, including generated
// template dispatch cases. Keep the literal inside import() for dependency versioning.
pub(super) fn gate(
    code: &mut String,
    map: Option<&mut serde_json::Value>,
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
