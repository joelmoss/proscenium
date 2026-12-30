//! Keep JSON numbers and nested objects as source text until the browser parses them. Bind each
//! top-level value once so named and default imports share the same objects.
use serde::de::{Deserializer, MapAccess, Visitor};
use serde_json::value::RawValue;
use std::collections::HashMap;
use std::fmt::{self, Write};

pub(crate) fn compile(source: &str) -> serde_json::Result<String> {
    if source.trim_start().starts_with('{') {
        let mut parser = serde_json::Deserializer::from_str(source);
        if let Ok(module) = parser.deserialize_map(Object) {
            parser.end()?;
            return Ok(module);
        }
        // A key containing an unpaired surrogate is valid JSON but not an ES export name.
        // Validate without decoding the keys before leaving that object to JSON.parse.
    }
    serde_json::from_str::<serde::de::IgnoredAny>(source)?;
    let text = serde_json::to_string(source)?;
    Ok(format!("export default JSON.parse({text});"))
}

struct Object;

impl<'de> Visitor<'de> for Object {
    type Value = String;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a JSON object")
    }

    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<String, M::Error> {
        // JSON.parse keeps the first insertion position but the last value of a duplicate key.
        let mut values = Vec::new();
        let mut keys = HashMap::new();
        while let Some((key, value)) = map.next_entry::<String, &'de RawValue>()? {
            let index = *keys.entry(key).or_insert_with(|| {
                values.push((String::new(), value));
                values.len() - 1
            });
            values[index].1 = value;
        }
        for (key, index) in keys {
            values[index].0 = key;
        }
        let mut code = String::new();
        // The generated functions read only initialized bindings. Mark their calls as pure so
        // linking a named import need not construct the default object or parse unused subtrees.
        let mut object = String::from("function data(){return {");
        let mut parser = false;
        for (i, (key, raw)) in values.into_iter().enumerate() {
            let name = serde_json::to_string(&key).unwrap();
            let value = raw.get();
            if value.starts_with(['{', '[']) {
                let text = serde_json::to_string(value).unwrap();
                if !parser {
                    code.push_str("function parse(s){return JSON.parse(s)}");
                    parser = true;
                }
                write!(code, "const v{i}=/* @__PURE__ */parse({text});").unwrap();
            } else {
                write!(code, "const v{i}={value};").unwrap();
            }
            if key != "default" {
                write!(code, "export {{v{i} as {name}}};").unwrap();
            }
            if key == "__proto__" {
                write!(object, "[{name}]:v{i},").unwrap();
            } else {
                write!(object, "{name}:v{i},").unwrap();
            }
        }
        code.push_str(&object);
        code.push_str("}}export default /* @__PURE__ */data();");
        Ok(code)
    }
}
