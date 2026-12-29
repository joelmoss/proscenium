// Incremental source map v3 writer. Lines end at LF, CR, CRLF, U+2028 and U+2029, as in JavaScript,
// and columns count UTF-16 code units.
use memchr::memchr3_iter;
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
    generated: Generated,
    #[serde(skip)]
    previous: Previous,
    #[serde(skip)]
    index: Index,
}

// Resume point in the bundle: `column` is the UTF-16 column of byte `offset`.
#[derive(Default)]
struct Generated {
    offset: usize,
    column: usize,
}

// Mapping fields are deltas from the last segment. The generated column restarts on each line.
#[derive(Default)]
struct Previous {
    generated_column: usize,
    source: usize,
    line: usize,
    column: usize,
}

impl<'a> SourceMap<'a> {
    /// Maps one module body. `code` may only have been appended to since the last call, and all
    /// offsets must be character boundaries. `locations` holds `[generated, original]` byte offsets,
    /// with generated relative to `start` and strictly increasing. Original may be in any order.
    pub(crate) fn add(
        &mut self,
        path: &'a str,
        source: &'a str,
        locations: &[[usize; 2]],
        code: &str,
        start: usize,
    ) {
        let source_id = self.sources.len();
        self.sources.push(path);
        self.sources_content.push(source);
        if locations.is_empty() {
            return;
        }

        self.index.reset(source);
        self.mappings.reserve(locations.len() * 6);
        let bytes = code.as_bytes();
        let mut lines = line_starts(bytes, self.generated.offset);
        let mut next_line = lines.next();
        let mut line = 0;

        for &[generated, original] in locations {
            let target = start + generated;
            while let Some(line_start) = next_line
                && line_start <= target
            {
                self.mappings.push(';');
                self.generated.offset = line_start;
                self.generated.column = 0;
                self.previous.generated_column = 0;
                next_line = lines.next();
            }
            self.generated.column += utf16_units(&bytes[self.generated.offset..target]);
            self.generated.offset = target;

            line = self.index.line(original, line);
            let column = self.index.column(source, original, line);

            if !matches!(self.mappings.as_bytes().last(), None | Some(b';')) {
                self.mappings.push(',');
            }
            let previous = &self.previous;
            for (value, before) in [
                (self.generated.column, previous.generated_column),
                (source_id, previous.source),
                (line, previous.line),
                (column, previous.column),
            ] {
                push_vlq(&mut self.mappings, value as i64 - before as i64);
            }
            self.previous = Previous {
                generated_column: self.generated.column,
                source: source_id,
                line,
                column,
            };
        }
    }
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
