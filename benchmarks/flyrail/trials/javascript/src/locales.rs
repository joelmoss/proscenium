//! proscenium/i18n is one virtual module. Only a request for it reads the locale files.
use crate::inputs::Inputs;
use serde_json::{Map, Value};
use std::{fs, io, path::Path};

fn merge(target: &mut Map<String, Value>, source: Map<String, Value>) {
    for (key, value) in source {
        let entry = target.entry(key).or_insert(Value::Null);
        match (entry, value) {
            (Value::Object(dst), Value::Object(src)) => merge(dst, src),
            (slot, value) => *slot = value,
        }
    }
}

fn camel(key: String) -> String {
    if !key.contains(['_', '-', ' ']) && !key.starts_with(char::is_uppercase) {
        return key;
    }
    let mut name = String::with_capacity(key.len());
    for part in key.split(['_', '-', ' ']).filter(|s| !s.is_empty()) {
        let mut chars = part.chars();
        let first = chars.next().unwrap();
        if name.is_empty() {
            name.extend(first.to_lowercase());
        } else {
            name.extend(first.to_uppercase());
        }
        name.push_str(chars.as_str());
    }
    if name.is_empty() { key } else { name }
}

fn transform(value: Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(key, v)| (camel(key), transform(v)))
                .collect(),
        ),
        Value::Array(values) => Value::Array(values.into_iter().map(transform).collect()),
        other => other,
    }
}

pub(crate) fn compile(root: &Path, inputs: &Inputs) -> Result<String, String> {
    let directory = root.join("config/locales");
    inputs.track(&directory);
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok("export default {};".into()),
        Err(e) => return Err(format!("config/locales: {e}")),
    };
    let mut paths = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "yml")
            && !entry.file_type().map_err(|e| e.to_string())?.is_dir()
        {
            paths.push(path);
        }
    }
    paths.sort_unstable();
    let mut merged = Map::new();
    for path in paths {
        let name = path.file_name().unwrap().to_string_lossy();
        inputs.track(&path);
        let data = fs::read(&path).map_err(|e| format!("config/locales/{name}: {e}"))?;
        let map: Option<Map<String, Value>> =
            serde_yaml_ng::from_slice(&data).map_err(|e| format!("config/locales/{name}: {e}"))?;
        if let Some(map) = map {
            merge(&mut merged, map);
        }
    }
    let json = transform(Value::Object(merged)).to_string();
    Ok(format!(
        "export default JSON.parse({});",
        serde_json::to_string(&json).unwrap()
    ))
}
