use super::{Project, Source, flyrail};
use std::collections::HashSet;

impl Project<'_> {
    // Follow only static edges. A lazy root gets its own walk when requested.
    pub(super) fn sheet(&self, root: Source) -> Result<String, String> {
        let mut stack = vec![root];
        let mut seen = HashSet::new();
        let mut sheet = String::new();
        while let Some(source) = stack.pop() {
            if !seen.insert(source.clone()) {
                continue;
            }
            let Source::File(file) = source else { continue };
            let (input, css) = self.read(&file, &Default::default())?;
            if let Some(css) = css {
                sheet.push_str(&css);
                sheet.push('\n');
                continue;
            }
            let jsx = input.path.ends_with(".jsx");
            for edge in flyrail::parse(&input.source, jsx)?.into_iter().rev() {
                if edge.kind == "static"
                    && !self.external(&edge.path)
                    && edge.path != "proscenium/i18n"
                {
                    stack.push(Source::File(self.locate(&file, &edge.path)?));
                }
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
