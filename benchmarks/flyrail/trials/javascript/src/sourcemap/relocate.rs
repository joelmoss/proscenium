//! Publication only inserts single-line text. Original positions stay unchanged; only
//! the generated column delta of the first segment after each insertion needs editing.
use super::{Index, push_vlq};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::Value;

pub(crate) const PREFIX: &str = "//# sourceMappingURL=data:application/json;charset=utf-8;base64,";

pub(crate) fn detach(code: &mut String) -> Result<Option<Value>, String> {
    let Some((body, encoded)) = code.rsplit_once(PREFIX) else {
        return Ok(None);
    };
    let bytes = STANDARD
        .decode(encoded.trim_end())
        .map_err(|e| e.to_string())?;
    let map = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    code.truncate(body.len() - 1);
    Ok(Some(map))
}

pub(crate) fn shift(map: &mut Value, code: &str, changes: impl Iterator<Item = (usize, usize)>) {
    let mut changes = changes.peekable();
    if changes.peek().is_none() {
        return;
    }
    let mut index = Index::default();
    index.reset(code);
    let mut edits = changes
        .map(|(offset, width)| {
            let line = index.line(offset, 0);
            (line, index.column(code, offset, line), width)
        })
        .peekable();
    let original = map["mappings"].as_str().unwrap();
    let mut updated = String::with_capacity(original.len());
    for (line, row) in original.split(';').enumerate() {
        if line > 0 {
            updated.push(';');
        }
        let mut column = 0;
        for (i, segment) in row.split(',').enumerate() {
            if i > 0 {
                updated.push(',');
            }
            if segment.is_empty() {
                continue;
            }
            let mut delta = 0;
            let mut end = 0;
            for byte in segment.bytes() {
                let digit = super::DIGITS.iter().position(|&d| d == byte).unwrap();
                delta |= (digit & 31) << (end * 5);
                end += 1;
                if digit < 32 {
                    break;
                }
            }
            delta >>= 1;
            column += delta;
            while let Some((l, _, width)) = edits.next_if(|&(l, c, _)| (l, c) <= (line, column)) {
                if l == line {
                    delta += width;
                }
            }
            push_vlq(&mut updated, delta as i64);
            updated.push_str(&segment[end..]);
        }
    }
    map["mappings"] = Value::String(updated);
}
