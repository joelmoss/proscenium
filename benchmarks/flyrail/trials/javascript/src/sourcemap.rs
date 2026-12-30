// Incremental source map v3 writer. Lines end at LF, CR, CRLF, U+2028 and U+2029, as in JavaScript,
// and columns count UTF-16 code units.
use memchr::memchr3_iter;
use rayon::prelude::*;
use serde::{Serialize, Serializer};

const BLOCK: usize = 64;

#[derive(Default)]
struct Version;

impl Serialize for Version {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u8(3)
    }
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SourceMap<'a> {
    version: Version,
    sources: Vec<&'a str>,
    names: [&'static str; 0],
    mappings: String,
    sources_content: Vec<&'a str>,
    #[serde(skip)]
    pending: Vec<Body>,
}

struct Body {
    start: usize,
    locations: Vec<[usize; 2]>,
}

#[derive(Default)]
struct Chunk {
    first: [usize; 4],
    last: [usize; 4],
    offset: usize,
    tail: String,
}

// Each emitted body starts on a fresh line. Its first generated column is independent,
// but the first source, line and column deltas need the preceding nonempty module.
fn encode(index: &mut Index, id: usize, source: &str, body: &Body, code: &str) -> Chunk {
    let mut chunk = Chunk::default();
    if body.locations.is_empty() {
        return chunk;
    }
    index.reset(source);
    chunk.tail.reserve(body.locations.len() * 6);
    let bytes = code.as_bytes();
    let mut lines = line_starts(bytes, body.start).peekable();
    let mut offset = body.start;
    let mut column = 0;
    let mut line = 0;
    for (i, &[generated, original]) in body.locations.iter().enumerate() {
        let target = body.start + generated;
        let mut newline = false;
        while let Some(start) = lines.next_if(|&start| start <= target) {
            if i != 0 {
                chunk.tail.push(';');
            }
            offset = start;
            column = 0;
            chunk.last[0] = 0;
            newline = true;
        }
        column += utf16_units(&bytes[offset..target]);
        offset = target;
        line = index.line(original, line);
        let point = [column, id, line, index.column(source, original, line)];
        if i == 0 {
            chunk.first = point;
        } else {
            if !newline {
                chunk.tail.push(',');
            }
            segment(&mut chunk.tail, point, chunk.last);
        }
        chunk.last = point;
    }
    chunk.offset = offset;
    chunk
}

fn segment(out: &mut String, point: [usize; 4], before: [usize; 4]) {
    for i in 0..4 {
        push_vlq(out, point[i] as i64 - before[i] as i64);
    }
}

impl<'a> SourceMap<'a> {
    pub(crate) fn queue(
        &mut self,
        path: &'a str,
        source: &'a str,
        locations: Vec<[usize; 2]>,
        start: usize,
    ) {
        self.sources.push(path);
        self.sources_content.push(source);
        self.pending.push(Body { start, locations });
    }

    pub(crate) fn finish(&mut self, code: &str, parallel: bool) {
        let bodies = std::mem::take(&mut self.pending);
        let chunks: Vec<_> = if parallel && code.len() >= 64 * 1024 {
            bodies
                .par_iter()
                .enumerate()
                .map_init(Index::default, |index, (id, body)| {
                    encode(index, id, self.sources_content[id], body, code)
                })
                .collect()
        } else {
            let mut index = Index::default();
            bodies
                .iter()
                .enumerate()
                .map(|(id, body)| encode(&mut index, id, self.sources_content[id], body, code))
                .collect()
        };
        self.mappings
            .reserve(chunks.iter().map(|c| c.tail.len() + 12).sum());
        let mut offset = 0;
        let mut previous = [0; 4];
        for (body, chunk) in bodies.into_iter().zip(chunks) {
            if body.locations.is_empty() {
                continue;
            }
            debug_assert!(body.start == 0 || code[..body.start].ends_with('\n'));
            let first = body.start + body.locations[0][0];
            for _ in line_starts(&code.as_bytes()[..first], offset) {
                self.mappings.push(';');
            }
            previous[0] = 0;
            segment(&mut self.mappings, chunk.first, previous);
            self.mappings.push_str(&chunk.tail);
            previous = chunk.last;
            offset = chunk.offset;
        }
    }

    pub(crate) fn json(&self, parallel: bool) -> serde_json::Result<Vec<u8>> {
        self.json_with(&self.sources, parallel)
    }

    fn json_with(&self, sources: &[&str], parallel: bool) -> serde_json::Result<Vec<u8>> {
        let content: usize = self.sources_content.iter().map(|s| s.len()).sum();
        if !parallel || content < 256 * 1024 || self.sources_content.len() < 2 {
            let mut out = self.prefix(sources, content + content / 4)?;
            serde_json::to_writer(&mut out, &self.sources_content)?;
            out.push(b'}');
            return Ok(out);
        }

        // Escape independent arrays while copying the mappings. Ordered collection
        // keeps source ids stable. Join the array interiors without reparsing strings.
        let width = self
            .sources_content
            .len()
            .div_ceil(rayon::current_num_threads() * 4);
        let (prefix, parts) = rayon::join(
            || self.prefix(sources, content + content / 4),
            || {
                self.sources_content
                    .par_chunks(width)
                    .map(serde_json::to_vec)
                    .collect::<serde_json::Result<Vec<_>>>()
            },
        );
        let mut out = prefix?;
        out.push(b'[');
        for (i, part) in parts?.into_iter().enumerate() {
            if i != 0 {
                out.push(b',');
            }
            out.extend_from_slice(&part[1..part.len() - 1]);
        }
        out.extend_from_slice(b"]}");
        Ok(out)
    }

    fn prefix(&self, sources: &[&str], capacity: usize) -> serde_json::Result<Vec<u8>> {
        let mut out = Vec::with_capacity(self.mappings.len() + capacity + 128);
        out.extend_from_slice(br#"{"version":3,"sources":"#);
        serde_json::to_writer(&mut out, sources)?;
        // Base64 VLQ, commas and semicolons never need JSON escaping.
        out.extend_from_slice(br#","names":[],"mappings":""#);
        out.extend_from_slice(self.mappings.as_bytes());
        out.extend_from_slice(br#"","sourcesContent":"#);
        Ok(out)
    }
}

// The linker reads native output, so its originals are offsets into that text. Send each one
// through the native token that covers it to reach the authored source. Text before the first
// native token, such as the JSX runtime import, was never authored and stays unmapped.
#[cfg(feature = "rails")]
pub(crate) fn remap(locations: &mut Vec<[usize; 2]>, native: &[[usize; 2]]) {
    locations.retain_mut(|point| {
        let after = native.partition_point(|token| token[0] <= point[1]);
        let Some(token) = after.checked_sub(1) else {
            return false;
        };
        point[1] = native[token][1];
        true
    });
}

// Call this after `finish`: the comment is not part of the mapped code. Sources named by their
// served URL, `/_flyrail<logical>.mjs`, appear under the logical filename.
#[cfg(feature = "rails")]
pub(crate) fn inline(code: &mut String, map: &SourceMap<'_>) -> Result<(), String> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let sources: Vec<_> = map
        .sources
        .iter()
        .map(|&path| {
            path.strip_prefix("/_flyrail")
                .and_then(|path| path.strip_suffix(".mjs"))
                .unwrap_or(path)
        })
        .collect();
    let json = map.json_with(&sources, false).map_err(|e| e.to_string())?;
    if !code.is_empty() && !code.ends_with('\n') {
        code.push('\n');
    }
    code.push_str("//# sourceMappingURL=data:application/json;charset=utf-8;base64,");
    STANDARD.encode_string(json, code);
    code.push('\n');
    Ok(())
}

// Position lookup for the current source, with buffers reused between modules. Lookups never scan
// more than one block, so originals that jump about on one long line stay cheap.
#[derive(Default)]
struct Index {
    lines: Vec<usize>,
    // UTF-16 units before each block. Empty for ASCII, where bytes and units are the same.
    units: Vec<usize>,
}

impl Index {
    fn reset(&mut self, source: &str) {
        let bytes = source.as_bytes();
        self.lines.clear();
        self.lines.push(0);
        self.lines.extend(line_starts(bytes, 0));
        self.units.clear();
        if !source.is_ascii() {
            let mut total = 0;
            for block in bytes.chunks(BLOCK) {
                self.units.push(total);
                total += utf16_units(block);
            }
            self.units.push(total);
        }
    }

    // `hint` is the previous line. Most originals are on that line or the one after it.
    fn line(&self, offset: usize, hint: usize) -> usize {
        if offset >= self.lines[hint] {
            for line in hint..hint + 2 {
                if self.lines.get(line + 1).is_none_or(|&next| offset < next) {
                    return line;
                }
            }
        }
        self.lines.partition_point(|&start| start <= offset) - 1
    }

    fn column(&self, source: &str, offset: usize, line: usize) -> usize {
        let start = self.lines[line];
        if self.units.is_empty() {
            return offset - start;
        }
        let before = |offset: usize| {
            let block = offset / BLOCK;
            self.units[block] + utf16_units(&source.as_bytes()[block * BLOCK..offset])
        };
        before(offset) - before(start)
    }
}

// Byte offsets just after each line terminator at or beyond `from`.
fn line_starts(bytes: &[u8], from: usize) -> impl Iterator<Item = usize> + '_ {
    memchr3_iter(b'\n', b'\r', 0xe2, &bytes[from..]).filter_map(move |found| {
        let at = from + found;
        match bytes[at] {
            b'\n' => Some(at + 1),
            b'\r' => (bytes.get(at + 1) != Some(&b'\n')).then_some(at + 1),
            _ => matches!(bytes[at + 1..], [0x80, 0xa8 | 0xa9, ..]).then_some(at + 3),
        }
    })
}

// Every character has one non-continuation byte, and those with a four-byte lead need a surrogate
// pair. Counting by byte lets a block boundary fall inside a character.
fn utf16_units(bytes: &[u8]) -> usize {
    bytes
        .iter()
        .map(|&byte| usize::from(byte & 0xc0 != 0x80) + usize::from(byte >= 0xf0))
        .sum()
}

fn push_vlq(output: &mut String, value: i64) {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut rest = (value.unsigned_abs() << 1) | u64::from(value < 0);
    loop {
        let digit = (rest & 31) as usize;
        rest >>= 5;
        let more = if rest > 0 { 32 } else { 0 };
        output.push(DIGITS[digit | more] as char);
        if rest == 0 {
            return;
        }
    }
}
