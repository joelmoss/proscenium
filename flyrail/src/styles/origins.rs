//! Record each token's origin when emitting it. Only debug requests retain the sources.
use super::Style;
use crate::sourcemap::push_vlq;
use serde::Serialize;
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct Origins {
    sources: Vec<(String, String)>,
    points: Vec<Origin>,
    positions: Vec<Position>,
}

#[derive(Default)]
struct Position {
    starts: Vec<usize>,
    line: usize,
    offset: usize,
    column: usize,
}

struct Origin {
    at: usize,
    source: usize,
    line: usize,
    column: usize,
}

impl Origins {
    pub(super) fn register(&mut self, path: String, text: &str) -> usize {
        if let Some(id) = self.sources.iter().position(|(name, _)| *name == path) {
            return id;
        }
        let mut starts = vec![0];
        for (i, c) in text.match_indices(['\r', '\n']) {
            if c != "\r" || !text[i + 1..].starts_with('\n') {
                starts.push(i + 1);
            }
        }
        self.positions.push(Position {
            starts,
            ..Position::default()
        });
        self.sources.push((path, text.to_owned()));
        self.sources.len() - 1
    }

    pub(super) fn mark(&mut self, at: usize, source: usize, offset: usize) {
        // Recounting the prefix at every declaration is quadratic on single-line inputs.
        // A mixin can jump backwards, even on the same line.
        let pos = &mut self.positions[source];
        if offset < pos.offset
            || pos
                .starts
                .get(pos.line + 1)
                .is_some_and(|&next| offset >= next)
        {
            pos.line = pos.starts.partition_point(|&start| start <= offset) - 1;
            pos.offset = pos.starts[pos.line];
            pos.column = 0;
        }
        pos.column += self.sources[source].1[pos.offset..offset]
            .encode_utf16()
            .count();
        pos.offset = offset;
        self.points.push(Origin {
            at,
            source,
            line: pos.line,
            column: pos.column,
        });
    }

    pub(super) fn prepend(&mut self, bytes: usize) {
        for point in &mut self.points {
            point.at += bytes;
        }
    }
}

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
        // Hash source contents once per file, not once per emitted segment.
        let mut ids = vec![None; origins.sources.len()];
        for point in &origins.points {
            let source = *ids[point.source].get_or_insert_with(|| {
                let (path, text) = &origins.sources[point.source];
                *known
                    .entry((path.as_str(), text.as_str()))
                    .or_insert_with(|| {
                        map.sources.push(path);
                        map.sources_content.push(text);
                        map.sources.len() - 1
                    })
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
