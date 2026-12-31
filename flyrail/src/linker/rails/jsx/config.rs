//! Read only the setting used by the JSX transform. A nearer config replaces the parent
//! directory's config; explicit bases merge left to right, then the child wins.
use serde_json::Value;
use std::path::{Path, PathBuf};

pub(super) fn source(path: &Path) -> Result<Option<String>, String> {
    load(path, &mut Vec::new()).map_err(|e| format!("{}: {e}", path.display()))
}

fn load(path: &Path, stack: &mut Vec<PathBuf>) -> Result<Option<String>, String> {
    let path = path
        .canonicalize()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if stack.len() >= 64 || stack.contains(&path) {
        return Err(format!(
            "cyclic or excessively deep config extends: {}",
            path.display()
        ));
    }
    let mut bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
    let data = jsonc(&mut bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut result = None;
    if let Some(extends) = data.get("extends") {
        let bases = extends
            .as_array()
            .map_or(std::slice::from_ref(extends), Vec::as_slice);
        let dir = path.parent().ok_or("missing config directory")?;
        stack.push(path.clone());
        for base in bases {
            let name = base
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or("expected a config name in extends")?;
            let base = locate(dir, name).ok_or_else(|| {
                format!(
                    "cannot resolve extended config {name:?} from {}",
                    dir.display()
                )
            })?;
            result = load(&base, stack)?.or(result);
        }
        stack.pop();
    }
    if let Some(value) = data["compilerOptions"].get("jsxImportSource") {
        result = Some(
            value
                .as_str()
                .ok_or("jsxImportSource must be a string")?
                .to_owned(),
        );
    }
    Ok(result)
}

fn locate(dir: &Path, name: &str) -> Option<PathBuf> {
    let candidate = |path: PathBuf| {
        if path.is_file() {
            return Some(path);
        }
        let mut filename = path.as_os_str().to_owned();
        filename.push(".json");
        let file = PathBuf::from(filename);
        if file.is_file() {
            return Some(file);
        }
        let package = path.join("package.json");
        let config = std::fs::read(package)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .and_then(|data| data["tsconfig"].as_str().map(|name| path.join(name)))
            .unwrap_or_else(|| path.join("tsconfig.json"));
        config.is_file().then_some(config)
    };
    if name.starts_with('.') || Path::new(name).is_absolute() {
        return candidate(dir.join(name));
    }
    dir.ancestors()
        .find_map(|base| candidate(base.join("node_modules").join(name)))
}

// Blank comments and trailing commas without shifting JSON error locations or touching strings.
fn jsonc(bytes: &mut [u8]) -> Result<Value, String> {
    if bytes.starts_with(b"\xef\xbb\xbf") {
        bytes[..3].fill(b' ');
    }
    let mut i = 0;
    let mut comma = None;
    while i < bytes.len() {
        let start = i;
        let byte = bytes[i];
        i += 1;
        match byte {
            b'/' if bytes.get(i) == Some(&b'/') => {
                while i < bytes.len() && !matches!(bytes[i], b'\r' | b'\n') {
                    i += 1;
                }
                bytes[start..i].fill(b' ');
            }
            b'/' if bytes.get(i) == Some(&b'*') => {
                i += 1;
                while i + 1 < bytes.len() && &bytes[i..i + 2] != b"*/" {
                    i += 1;
                }
                if i + 1 >= bytes.len() {
                    return Err("unterminated block comment".into());
                }
                i += 2;
                for b in &mut bytes[start..i] {
                    if !b.is_ascii_whitespace() {
                        *b = b' ';
                    }
                }
            }
            b'"' => {
                comma = None;
                while i < bytes.len() {
                    let c = bytes[i];
                    i += 1;
                    if c == b'"' {
                        break;
                    }
                    if c == b'\\' {
                        i += 1;
                    }
                }
            }
            b',' => comma = Some(start),
            b'}' | b']' => {
                if let Some(at) = comma.take() {
                    bytes[at] = b' ';
                }
            }
            b if b.is_ascii_whitespace() => (),
            _ => comma = None,
        }
    }
    serde_json::from_slice(bytes).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::source;
    use crate::styles::tests::Dir;

    #[test]
    fn extends_paths_and_packages_in_order() {
        let dir = Dir::new(
            "jsx-extends",
            &[
                (
                    "tsconfig.json",
                    r#"{"extends":["./base", "@team/config", /*last*/],}"#,
                ),
                (
                    "base.json",
                    r#"{"compilerOptions":{"jsxImportSource":"first"}}"#,
                ),
                (
                    "node_modules/@team/config/package.json",
                    r#"{"tsconfig":"react.json"}"#,
                ),
                (
                    "node_modules/@team/config/react.json",
                    r#"{"compilerOptions":{"jsxImportSource":"https://x/*not a comment*/",}}"#,
                ),
            ],
        );
        let file = dir.0.join("tsconfig.json");
        assert_eq!(
            source(&file).unwrap().as_deref(),
            Some("https://x/*not a comment*/")
        );
        dir.write("base.json", r#"{"extends":"./tsconfig.json"}"#);
        assert!(source(&file).unwrap_err().contains("cyclic"));
        dir.write("base.json", "{/*");
        assert!(source(&file).unwrap_err().contains("unterminated"));
    }
}
