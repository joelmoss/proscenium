// Follows each printed rule back to its place in the file as written. Lightning CSS reports where
// it prints a rule and where it parsed it. Both need correcting for the changes made around it.
use super::global::{Moves, inside};
use super::{Style, real_path};
use crate::sourcemap::push_vlq;
use cssparser::{Parser, ParserInput, Token};
use parcel_sourcemap::SourceMap;
use serde::Serialize;
use std::collections::HashMap;
use std::path::Path;

/// A file that the bundler read.
pub(super) struct Text<'a> {
    pub(super) file: &'a str,
    pub(super) original: &'a str,
    /// What was parsed, which `moves` leads back from.
    pub(super) compiled: &'a str,
    pub(super) moves: &'a Moves,
}

/// The logical path and text of each file that has rules in the CSS, and where those rules are.
pub(super) struct Origins {
    sources: Vec<(String, String)>,
    points: Vec<Origin>,
}

#[derive(Clone, Copy, Default)]
struct Origin {
    /// A byte offset in the CSS. The other positions are as in a source map.
    at: usize,
    source: usize,
    line: usize,
    column: usize,
}

/// A rule's byte offset in the CSS, and the position in `compiled` that it was parsed from.
#[derive(Clone, Copy)]
pub(super) struct Point {
    at: usize,
    source: usize,
    line: usize,
    column: usize,
}

/// A replacement that ends at the offset `end`, and made the text `delta` bytes longer.
pub(super) struct Edit {
    pub(super) end: usize,
    pub(super) delta: isize,
}

/// Moves points to where they are after `edits`. Both are in order.
pub(super) fn shift(points: &mut [Point], edits: &[Edit]) {
    let mut edits = edits.iter().peekable();
    let mut moved = 0;
    for point in points {
        while let Some(edit) = edits.next_if(|edit| edit.end <= point.at) {
            moved += edit.delta;
        }
        point.at = point.at.strict_add_signed(moved);
    }
}

/// Reads the positions that the printer recorded while it wrote `code`.
pub(super) fn printed(code: &str, map: &SourceMap, files: &[String], scoped: bool) -> Vec<Point> {
    let mappings = map.get_mappings();
    let Some(first) = mappings.first() else {
        return Vec::new();
    };
    // Minified rules are all on one line, which follows the license comments.
    let start = match first.generated_line as usize {
        0 => 0,
        line => memchr::memchr_iter(b'\n', code.as_bytes())
            .nth(line - 1)
            .map_or(code.len(), |newline| newline + 1),
    };
    let mut points: Vec<_> = mappings
        .iter()
        .filter_map(|mapping| {
            let original = mapping.original?;
            Some(Point {
                at: start + mapping.generated_column as usize,
                source: original.source as usize,
                line: original.original_line as usize,
                column: original.original_column as usize,
            })
        })
        .collect();
    if scoped && code[start..].contains('\\') {
        let suffixes: Vec<_> = files
            .iter()
            .filter_map(|file| Path::new(file).file_stem()?.to_str())
            .collect();
        let mut escapes = Escapes {
            code,
            suffixes,
            uncounted: 0,
            edits: Vec::new(),
        };
        let mut input = ParserInput::new(code);
        escapes.read(&mut Parser::new(&mut input));
        shift(&mut points, &escapes.edits);
    }
    // A rule can print nothing. The next rule then starts at the same place, and owns the text.
    points.retain(|point| point.at < code.len());
    points.dedup_by(|next, kept| {
        let same = next.at == kept.at;
        if same {
            *kept = *next;
        }
        same
    });
    points
}

// The printer's column leaves out the characters that escape a scoped name.
struct Escapes<'a> {
    code: &'a str,
    suffixes: Vec<&'a str>,
    uncounted: usize,
    edits: Vec<Edit>,
}

impl Escapes<'_> {
    fn read(&mut self, parser: &mut Parser) {
        loop {
            let start = parser.position().byte_index();
            let Ok(token) = parser.next_including_whitespace_and_comments().cloned() else {
                return;
            };
            match token {
                Token::Ident(name) | Token::Hash(name) | Token::IDHash(name) => {
                    let end = parser.position().byte_index();
                    let text = &self.code[start..end];
                    let escapes = text.trim_start_matches('#').len() - name.len();
                    if escapes > 0 && self.is_scoped(&name) {
                        self.uncounted += escapes;
                        self.edits.push(Edit {
                            end: end - self.uncounted,
                            delta: escapes as isize,
                        });
                    }
                }
                Token::Function(_)
                | Token::ParenthesisBlock
                | Token::SquareBracketBlock
                | Token::CurlyBracketBlock => inside(parser, |parser| self.read(parser)),
                _ => {}
            }
        }
    }

    fn is_scoped(&self, name: &str) -> bool {
        self.suffixes.iter().any(|suffix| {
            name.strip_suffix(suffix)
                .is_some_and(|local| local.ends_with('_'))
        })
    }
}

/// `files` are the bundler's names, which `points` refer to by index. `texts` are sorted by file.
pub(super) fn trace(
    points: &[Point],
    files: &[String],
    texts: &[Text<'_>],
    prefix: &str,
) -> Origins {
    let text_of: Vec<_> = files
        .iter()
        .map(|file| {
            let file = real_path(Path::new(file));
            texts
                .binary_search_by(|text| text.file.cmp(file))
                .expect("the bundler only names files that it read")
        })
        .collect();
    let mut order: Vec<usize> = (0..points.len()).collect();
    order.sort_unstable_by_key(|&index| {
        let point = &points[index];
        (text_of[point.source], point.line, point.column)
    });

    let mut sources = Vec::new();
    let mut origins = vec![Origin::default(); points.len()];
    for group in order.chunk_by(|&a, &b| text_of[points[a].source] == text_of[points[b].source]) {
        let text = &texts[text_of[points[group[0]].source]];
        // Each list of positions is sorted, so that the text is only read once for it.
        let mut cursor = Cursor::new(text.compiled, true);
        let mut offsets: Vec<_> = group
            .iter()
            .map(|&index| {
                let point = &points[index];
                cursor.advance(|cursor| (cursor.line, cursor.column) >= (point.line, point.column));
                (cursor.at, index)
            })
            .collect();
        let bytes = text.compiled.as_bytes();
        if offsets
            .iter()
            .any(|&(at, _)| at > 0 && matches!(bytes[at - 1], b':' | b'{'))
        {
            let mut starts = HashMap::new();
            let mut input = ParserInput::new(text.compiled);
            declarations(&mut Parser::new(&mut input), None, &mut starts);
            for (at, _) in &mut offsets {
                *at = starts.get(&*at).copied().unwrap_or(*at);
            }
        }
        for (at, _) in &mut offsets {
            *at = text.moves.original(*at);
        }
        offsets.sort_unstable();

        let mut cursor = Cursor::new(text.original, false);
        for (offset, index) in offsets {
            cursor.advance(|cursor| cursor.at >= offset);
            origins[index] = Origin {
                at: points[index].at,
                source: sources.len(),
                line: cursor.line,
                column: cursor.column,
            };
        }
        sources.push((format!("/{prefix}{}", text.file), text.original.to_owned()));
    }
    Origins {
        sources,
        points: origins,
    }
}

// Declarations beside nested rules are reported just after the brace that opens their block, or
// just after the colon of the first one. This leads from both to the start of the declaration.
fn declarations(parser: &mut Parser, mut open: Option<usize>, starts: &mut HashMap<usize, usize>) {
    let mut name = None;
    loop {
        let start = parser.position().byte_index();
        let Ok(token) = parser.next_including_whitespace_and_comments().cloned() else {
            return;
        };
        if matches!(token, Token::WhiteSpace(_) | Token::Comment(_)) {
            continue;
        }
        if let Some(open) = open.take() {
            starts.insert(open, start);
        }
        let end = parser.position().byte_index();
        let before = name.take();
        match token {
            Token::Ident(_) => name = Some(start),
            Token::Colon => {
                if let Some(before) = before {
                    starts.insert(end, before);
                }
            }
            Token::CurlyBracketBlock => {
                inside(parser, |parser| declarations(parser, Some(end), starts));
            }
            _ => {}
        }
    }
}

// Lines and UTF-16 columns, from a position that only moves forwards.
struct Cursor<'a> {
    text: &'a str,
    at: usize,
    line: usize,
    column: usize,
    // CSS also ends a line at a form feed, but the readers of a source map do not.
    form_feed: bool,
}

impl<'a> Cursor<'a> {
    fn new(text: &'a str, form_feed: bool) -> Self {
        Self {
            text,
            at: 0,
            line: 0,
            column: 0,
            form_feed,
        }
    }

    fn advance(&mut self, done: impl Fn(&Self) -> bool) {
        while !done(self) {
            let rest = &self.text[self.at..];
            let Some(char) = rest.chars().next() else {
                return;
            };
            self.at += char.len_utf8();
            match char {
                '\r' if rest[1..].starts_with('\n') => {}
                '\n' | '\r' => self.end_line(),
                '\x0C' if self.form_feed => self.end_line(),
                _ => self.column += char.len_utf16(),
            }
        }
    }

    fn end_line(&mut self) {
        self.line += 1;
        self.column = 0;
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Map<'a> {
    version: u8,
    sources: Vec<&'a str>,
    names: [&'a str; 0],
    mappings: String,
    sources_content: Vec<&'a str>,
}

/// Writes a source map for `code`, which is `styles` joined by newlines.
pub(super) fn json(code: &str, styles: &[&Style]) -> String {
    let mut map = Map {
        version: 3,
        sources: Vec::new(),
        names: [],
        mappings: String::new(),
        sources_content: Vec::new(),
    };
    // Several stylesheets can import the same file.
    let mut known = HashMap::new();
    let mut cursor = Cursor::new(code, false);
    let mut start = 0;
    let mut line = 0;
    let mut previous = [0; 4];
    let mut separate = false;
    for style in styles {
        let origins = style.origins.as_ref().expect("the style was traced");
        for point in &origins.points {
            let (path, text) = &origins.sources[point.source];
            let source = *known
                .entry((path.as_str(), text.as_str()))
                .or_insert_with(|| {
                    map.sources.push(path);
                    map.sources_content.push(text);
                    map.sources.len() - 1
                });
            cursor.advance(|cursor| cursor.at >= start + point.at);
            while line < cursor.line {
                map.mappings.push(';');
                line += 1;
                previous[0] = 0;
                separate = false;
            }
            if separate {
                map.mappings.push(',');
            }
            separate = true;
            let position = [cursor.column, source, point.line, point.column];
            for (now, before) in position.iter().zip(previous) {
                push_vlq(&mut map.mappings, *now as i64 - before as i64);
            }
            previous = position;
        }
        start += style.css.len() + 1;
    }
    serde_json::to_string(&map).expect("a map of strings is valid JSON")
}
