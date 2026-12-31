//! Local SVG component trial. XML names, text and attribute values are data, never JSX source.
use roxmltree::{Document, Node};
use std::fmt::Write;

pub(crate) fn component(source: &str) -> Result<String, String> {
    let document = Document::parse(source).map_err(|e| e.to_string())?;
    let root = document.root_element();
    if root.tag_name().name() != "svg" {
        return Err("expected svg root".into());
    }
    let mut out = String::from("import {jsx,jsxs} from 'react/jsx-runtime';const icon=");
    element(root, &mut out, 0)?;
    out.push_str(";export default function(){return icon}");
    Ok(out)
}

// The markup as a string, for an importer that does not render components.
pub(crate) fn text(source: &str) -> String {
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    format!("export default {};", quote(source))
}

fn quote(value: &str) -> String {
    serde_json::to_string(value).unwrap()
}

fn element(node: Node<'_, '_>, out: &mut String, depth: usize) -> Result<(), String> {
    if depth > 128 {
        return Err("SVG nesting limit".into());
    }
    let children = node
        .children()
        .filter(|child| child.is_element() || (child.is_text() && visible(child.text().unwrap())));
    let count = children.clone().count();
    let helper = if count > 1 { "jsxs" } else { "jsx" };
    write!(out, "{helper}({},{{", quote(node.tag_name().name())).unwrap();
    for attribute in node.attributes() {
        let name = attribute.name();
        let key = if let Some(prefix) = attribute
            .namespace()
            .and_then(|uri| node.lookup_prefix(uri))
        {
            format!("{prefix}:{name}")
        } else if depth == 0 && name == "class" {
            "className".to_owned()
        } else {
            name.to_owned()
        };
        write!(out, "[{}]:{},", quote(&key), quote(attribute.value())).unwrap();
    }
    if count != 0 {
        out.push_str(if count > 1 { "children:[" } else { "children:" });
        for (index, child) in children.enumerate() {
            if index != 0 {
                out.push(',');
            }
            if let Some(text) = child.text().filter(|_| child.is_text()) {
                out.push_str(&quote(&jsx_text(text)));
            } else {
                element(child, out, depth + 1)?;
            }
        }
        if count > 1 {
            out.push(']');
        }
    }
    out.push_str("})");
    Ok(())
}

const BREAKS: [char; 4] = ['\n', '\r', '\u{2028}', '\u{2029}'];

fn visible(text: &str) -> bool {
    !text.contains(BREAKS)
        || text
            .chars()
            .any(|c| !BREAKS.contains(&c) && !matches!(c, ' ' | '\t'))
}

// Like Proscenium's JSX loader, drop line indentation, but preserve a space between inline tags.
fn jsx_text(text: &str) -> String {
    let mut lines = text.split(BREAKS).enumerate().peekable();
    let mut result = String::new();
    while let Some((i, mut line)) = lines.next() {
        if i != 0 {
            line = line.trim_start_matches([' ', '\t']);
        }
        if lines.peek().is_some() {
            line = line.trim_end_matches([' ', '\t']);
        }
        if !line.is_empty() {
            if !result.is_empty() {
                result.push(' ');
            }
            result.push_str(line);
        }
    }
    result
}
