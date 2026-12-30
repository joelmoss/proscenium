// Incremental source map v3 writer. Lines end at LF, CR, CRLF, U+2028 and U+2029, as in JavaScript,
// and columns count UTF-16 code units.
use crate::lexer::{Lexer, cook, identifier_len};
use memchr::memchr3_iter;
use rayon::prelude::*;
use serde::{Serialize, Serializer};
use std::borrow::Cow;
use std::collections::HashMap;

// Set on an original offset whose identifier the printer may have renamed. A source string is
// never longer than isize::MAX bytes, so the top bit is free.
pub(crate) const RENAMED: usize = 1 << (usize::BITS - 1);
const BLOCK: usize = 64;
#[cfg(feature = "rails")]
pub(crate) mod relocate;

#[derive(Clone, Default)]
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
    names: Vec<Cow<'a, str>>,
    mappings: String,
    sources_content: Vec<&'a str>,
    #[serde(skip)]
    pending: Vec<Body>,
}

// A finished map that can outlive its inputs, for callers that rename sources or shift columns.
#[cfg(feature = "rails")]
#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OwnedMap {
    version: Version,
    pub(crate) sources: Vec<String>,
    pub(crate) names: Vec<String>,
    pub(crate) mappings: String,
    pub(crate) sources_content: Vec<String>,
}

#[cfg(feature = "rails")]
impl OwnedMap {
    pub(crate) fn json(&self, parallel: bool) -> serde_json::Result<Vec<u8>> {
        write_json(
            &self.sources,
            &self.names,
            &self.mappings,
            &self.sources_content,
            parallel,
        )
    }
}

struct Body {
    start: usize,
    locations: Vec<[usize; 2]>,
}

#[derive(Default)]
struct Chunk<'a> {
    first: [usize; 4],
    last: [usize; 4],
    offset: usize,
    tail: String,
    // Distinct within this body only, so bodies encode independently and join without a lookup.
    names: Vec<Cow<'a, str>>,
    // Where in `tail` the first name's delta belongs. It needs the preceding body's last name.
    name_at: usize,
    last_name: usize,
}

// Buffers reused between bodies.
#[derive(Default)]
struct Scratch<'a> {
    index: Index,
    names: HashMap<Cow<'a, str>, usize>,
}

// The authored spelling, with any escapes decoded.
fn identifier_at(source: &str, offset: usize) -> Cow<'_, str> {
    let rest = &source[offset..];
    let len = identifier_len(rest, false);
    if rest.as_bytes().get(len) != Some(&b'\\') {
        return Cow::Borrowed(&rest[..len]);
    }
    Lexer::new(rest)
        .and_then(|lexer| cook(lexer.token))
        .expect("validated identifier")
}

// A renamed binding can still be given its own spelling, for example to preserve Function.name.
fn spelled(code: &[u8], name: &str) -> bool {
    code.strip_prefix(name.as_bytes()).is_some_and(|rest| {
        !rest.first().is_some_and(|&b| {
            b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$' | b'\\') || !b.is_ascii()
        })
    })
}

// Each emitted body starts on a fresh line. Its first generated column is independent,
// but the first source, line, column and name deltas need the preceding module.
fn encode<'a>(
    scratch: &mut Scratch<'a>,
    id: usize,
    source: &'a str,
    body: &Body,
    code: &str,
) -> Chunk<'a> {
    let mut chunk = Chunk::default();
    let Scratch { index, names } = scratch;
    index.reset(source);
    names.clear();
    chunk.tail.reserve(body.locations.len() * 6);
    let bytes = code.as_bytes();
    let mut lines = line_starts(bytes, body.start).peekable();
    let mut offset = body.start;
    let mut column = 0;
    let mut line = 0;
    for (i, &[generated, flagged]) in body.locations.iter().enumerate() {
        let original = flagged & !RENAMED;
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
        if flagged & RENAMED != 0 {
            let name = identifier_at(source, original);
            if !spelled(&bytes[target..], &name) {
                let next = chunk.names.len();
                let local = *names.entry(name.clone()).or_insert(next);
                if next == 0 {
                    chunk.name_at = chunk.tail.len();
                } else {
                    push_vlq(&mut chunk.tail, local as i64 - chunk.last_name as i64);
                }
                if local == next {
                    chunk.names.push(name);
                }
                chunk.last_name = local;
            }
        }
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
        // Synthetic and fully pruned modules have nothing to point at.
        if locations.is_empty() {
            return;
        }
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
                .map_init(Scratch::default, |scratch, (id, body)| {
                    encode(scratch, id, self.sources_content[id], body, code)
                })
                .collect()
        } else {
            let mut scratch = Scratch::default();
            bodies
                .iter()
                .enumerate()
                .map(|(id, body)| encode(&mut scratch, id, self.sources_content[id], body, code))
                .collect()
        };
        self.names
            .reserve(chunks.iter().map(|c| c.names.len()).sum());
        self.mappings
            .reserve(chunks.iter().map(|c| c.tail.len() + 12).sum());
        let mut offset = 0;
        let mut previous = [0; 4];
        let mut last_name = 0;
        for (body, mut chunk) in bodies.into_iter().zip(chunks) {
            debug_assert!(body.start == 0 || code[..body.start].ends_with('\n'));
            let first = body.start + body.locations[0][0];
            for _ in line_starts(&code.as_bytes()[..first], offset) {
                self.mappings.push(';');
            }
            previous[0] = 0;
            segment(&mut self.mappings, chunk.first, previous);
            if chunk.names.is_empty() {
                self.mappings.push_str(&chunk.tail);
            } else {
                let base = self.names.len();
                let (head, tail) = chunk.tail.split_at(chunk.name_at);
                self.mappings.push_str(head);
                push_vlq(&mut self.mappings, base as i64 - last_name as i64);
                self.mappings.push_str(tail);
                self.names.append(&mut chunk.names);
                last_name = base + chunk.last_name;
            }
            previous = chunk.last;
            offset = chunk.offset;
        }
    }

    // Call this after `finish`.
    #[cfg(feature = "rails")]
    pub(crate) fn into_owned(self) -> OwnedMap {
        OwnedMap {
            version: self.version,
            sources: self.sources.into_iter().map(str::to_owned).collect(),
            names: self.names.into_iter().map(Cow::into_owned).collect(),
            mappings: self.mappings,
            sources_content: self
                .sources_content
                .into_iter()
                .map(str::to_owned)
                .collect(),
        }
    }

    pub(crate) fn json(&self, parallel: bool) -> serde_json::Result<Vec<u8>> {
        write_json(
            &self.sources,
            &self.names,
            &self.mappings,
            &self.sources_content,
            parallel,
        )
    }
}

fn write_json<S, N>(
    sources: &[S],
    names: &[N],
    mappings: &str,
    contents: &[S],
    parallel: bool,
) -> serde_json::Result<Vec<u8>>
where
    S: AsRef<str> + Serialize + Sync,
    N: Serialize + Sync,
{
    let content: usize = contents.iter().map(|s| s.as_ref().len()).sum();
    let prefix = || -> serde_json::Result<Vec<u8>> {
        let mut out = Vec::with_capacity(mappings.len() + content + content / 4 + 128);
        out.extend_from_slice(br#"{"version":3,"sources":"#);
        serde_json::to_writer(&mut out, sources)?;
        out.extend_from_slice(br#","names":"#);
        serde_json::to_writer(&mut out, names)?;
        // Base64 VLQ, commas and semicolons never need JSON escaping.
        out.extend_from_slice(br#","mappings":""#);
        out.extend_from_slice(mappings.as_bytes());
        out.extend_from_slice(br#"","sourcesContent":"#);
        Ok(out)
    };
    if !parallel || content < 256 * 1024 || contents.len() < 2 {
        let mut out = prefix()?;
        serde_json::to_writer(&mut out, contents)?;
        out.push(b'}');
        return Ok(out);
    }

    // Escape independent arrays while copying the mappings. Ordered collection
    // keeps source ids stable. Join the array interiors without reparsing strings.
    let width = contents.len().div_ceil(rayon::current_num_threads() * 4);
    let (prefix, parts) = rayon::join(prefix, || {
        contents
            .par_chunks(width)
            .map(serde_json::to_vec)
            .collect::<serde_json::Result<Vec<_>>>()
    });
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

const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub(crate) fn push_vlq(output: &mut String, value: i64) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Input, flyrail, linker};

    struct Segment {
        source: usize,
        line: usize,
        column: usize,
        name: Option<usize>,
    }

    fn decode(mappings: &str) -> Vec<Segment> {
        let mut state = [0i64; 5];
        let mut result = Vec::new();
        for row in mappings.split(';') {
            state[0] = 0;
            for text in row.split(',').filter(|text| !text.is_empty()) {
                let (mut fields, mut value, mut shift) = (0, 0i64, 0);
                for byte in text.bytes() {
                    let digit = DIGITS.iter().position(|&d| d == byte).unwrap() as i64;
                    value |= (digit & 31) << shift;
                    shift += 5;
                    if digit < 32 {
                        let sign = if value & 1 == 1 { -1 } else { 1 };
                        state[fields] += sign * (value >> 1);
                        fields += 1;
                        (value, shift) = (0, 0);
                    }
                }
                assert!(matches!(fields, 4 | 5), "{fields} fields in {text}");
                assert!(state.iter().all(|&field| field >= 0), "negative field");
                result.push(Segment {
                    source: state[1] as usize,
                    line: state[2] as usize,
                    column: state[3] as usize,
                    name: (fields == 5).then_some(state[4] as usize),
                });
            }
        }
        result
    }

    fn input(path: &str, source: String) -> Input {
        Input {
            path: path.into(),
            source,
        }
    }

    // Test sources are ASCII, so columns are byte offsets.
    fn names_at<'m>(map: &'m SourceMap<'_>, source: usize, offset: usize) -> Vec<Option<&'m str>> {
        decode(&map.mappings)
            .iter()
            .filter(|s| (s.source, s.line, s.column) == (source, 0, offset))
            .map(|s| s.name.map(|name| &*map.names[name]))
            .collect()
    }

    #[test]
    fn names_only_renamed_identifiers() {
        let source = r"export let count = 0; export function read(input, z) { const p\u0061yload = { input, z }; return [payload, missing, z] }";
        let inputs = [input("entry.js", source.into())];
        let bundle = linker::build(&inputs, None).unwrap();
        let map = &bundle.map;
        let at = |text: &str| source.find(text).unwrap();
        assert_eq!(names_at(map, 0, at("count")), [Some("count")]);
        // A linked binding that keeps its spelling, so that Function.name survives.
        assert_eq!(names_at(map, 0, at("read")), [None]);
        assert_eq!(names_at(map, 0, at("input,")), [Some("input")]);
        // The key keeps its spelling. Only the value after the inserted colon is renamed.
        assert_eq!(names_at(map, 0, at("input, z }")), [None, Some("input")]);
        assert_eq!(names_at(map, 0, at("p\\u0061yload")), [Some("payload")]);
        assert_eq!(names_at(map, 0, at("payload,")), [Some("payload")]);
        assert_eq!(names_at(map, 0, at("z)")), [None]);
        assert_eq!(names_at(map, 0, at("missing")), [None]);
    }

    #[test]
    fn parallel_maps_match_serial_maps() {
        const MODULES: usize = 48;
        let mut imports = String::from("import './empty.js';");
        let mut inputs = Vec::new();
        for id in 0..MODULES {
            // Some modules rename nothing, so name deltas must carry across them.
            let body = if id % 3 == 0 {
                imports.push_str(&format!("import './m{id}.js';"));
                "console.log(1);".repeat(400)
            } else {
                imports.push_str(&format!(
                    "import {{ value{id} }} from './m{id}.js'; console.log(value{id});"
                ));
                let call = format!("console.log((argument{id} => argument{id})(value{id}));");
                format!("export let value{id} = {id};{}", call.repeat(200))
            };
            let source = format!("{body}/*{}*/", "\"".repeat(8192));
            inputs.push(input(&format!("m{id}.js"), source));
        }
        inputs.insert(0, input("entry.js", imports));
        inputs.push(input("empty.js", String::new()));
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(4)
            .build()
            .unwrap();
        let serial = linker::build(&inputs, None).unwrap();
        let parallel = linker::build(&inputs, Some(&pool)).unwrap();
        assert!(serial.code.len() >= 64 * 1024);
        let json = serial.map.json(false).unwrap();
        assert!(json == pool.install(|| parallel.map.json(true)).unwrap());
        assert!(json == serde_json::to_vec(&serial.map).unwrap());

        let map = serial.map;
        assert_eq!(map.sources.len(), MODULES + 1);
        assert!(!map.sources.contains(&"empty.js"));
        let mut named = 0;
        for segment in decode(&map.mappings) {
            assert_eq!(segment.line, 0);
            if let Some(name) = segment.name {
                let source = map.sources_content[segment.source];
                assert_eq!(identifier_at(source, segment.column), map.names[name]);
                named += 1;
            }
        }
        assert!(named > MODULES);

        #[cfg(feature = "rails")]
        {
            let owned = parallel.map.into_owned();
            assert!(json == pool.install(|| owned.json(true)).unwrap());
            assert!(json == serde_json::to_vec(&owned).unwrap());
        }
    }

    #[test]
    fn disabled_maps_do_not_change_code() {
        let source = "export const read = input => ({ input });";
        let link =
            |maps| flyrail::link_group(source, false, None, maps, |_| unreachable!()).unwrap();
        let (mapped, plain) = (link(true), link(false));
        assert_eq!(mapped.body, plain.body);
        assert!(!mapped.locations.is_empty());
        assert_eq!(plain.locations.capacity(), 0);
    }
}
