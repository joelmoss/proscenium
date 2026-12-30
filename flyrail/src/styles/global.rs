// Lightning CSS accepts `:global(...)` but rejects a bare `:global`. This rewrites the bare form,
// which applies to the rest of its rule and to every rule nested in it, into the functional one.
use super::syntax::{Kind::*, Values, parse};
use std::borrow::Cow;

/// Leads from byte offsets in rewritten CSS back to the CSS as written.
#[derive(Default)]
pub(super) struct Moves {
    // Where each unchanged stretch starts, in the output and in the input.
    stretches: Vec<(usize, usize)>,
    // A removed `:global` can be the start of a rule. Pairs the token after it with its own place.
    removed: Vec<(usize, usize)>,
}

impl Moves {
    /// `at` is the start of a rule or a declaration.
    pub(super) fn original(&self, at: usize) -> usize {
        let after = self.stretches.partition_point(|&(output, _)| output <= at);
        let mut at = match after.checked_sub(1) {
            Some(last) => self.stretches[last].1 + at - self.stretches[last].0,
            None => at,
        };
        while let Ok(found) = self.removed.binary_search_by_key(&at, |&(next, _)| next) {
            at = self.removed[found].1;
        }
        at
    }
}

/// Wraps each class and ID that a bare `:global` applies to. Newlines are kept, so that errors
/// are reported on the right line. Keyframes and other names in declarations are not changed.
/// `moves` must be empty, and is only filled in when the CSS changes.
pub(super) fn rewrite<'a>(css: &'a str, moves: Option<&mut Moves>) -> Cow<'a, str> {
    if !css.contains(":global") && !css.contains('\\') {
        return css.into();
    }
    let mut rewriter = Rewriter {
        css,
        output: String::new(),
        copied: 0,
        moves,
    };
    rewriter.rules(Values(&parse(css)), false, false);
    if rewriter.copied == 0 {
        return css.into();
    }
    rewriter.output.push_str(&css[rewriter.copied..]);
    rewriter.output.into()
}

struct Rewriter<'a, 'm> {
    css: &'a str,
    output: String,
    copied: usize,
    moves: Option<&'m mut Moves>,
}

#[derive(Clone, Copy, PartialEq)]
enum Last {
    Start,
    Comma,
    Combinator,
    Other,
}

impl Rewriter<'_, '_> {
    /// `nested` is whether these rules are inside a style rule, where `&` stands for its selector.
    fn rules(&mut self, mut values: Values, global: bool, nested: bool) {
        while let Some(first) = values.0.first() {
            let start = values;
            let at_rule = first.kind == At;
            let custom = nested
                && first.kind == Name
                && first.name(self.css).starts_with("--")
                && values.0.get(1).is_some_and(|t| t.kind == Delim(b':'));
            for (token, children) in values.by_ref() {
                match token.kind {
                    Delim(b';') => break,
                    Block if !custom => {
                        let mut inner = global;
                        if !at_rule
                            || (global && first.name(self.css).eq_ignore_ascii_case("scope"))
                        {
                            self.selector(start, &mut inner, nested);
                        }
                        self.rules(children, inner, nested || !at_rule);
                        break;
                    }
                    _ => {}
                }
            }
        }
    }

    fn selector(&mut self, mut values: Values, global: &mut bool, nested: bool) {
        let mut last = Last::Start;
        let mut colons = 0;
        let mut colon = 0;
        while let Some((token, children)) = values.next() {
            let at = token.start;
            match token.kind {
                Block => return,
                Delim(b':') => {
                    if colons == 0 {
                        colon = at;
                    }
                    colons += 1;
                    continue;
                }
                Name if colons == 1 && token.name(self.css) == "global" => {
                    colons = 0;
                    let next = values.0.first();
                    let comma = next.is_some_and(|t| t.kind == Delim(b','));
                    let ends = comma || next.is_none_or(|t| t.kind == Block);
                    let replacement = match last {
                        _ if !ends => "",
                        Last::Start if !nested && !comma => "@media all",
                        Last::Start | Last::Comma => "&",
                        Last::Combinator => continue,
                        Last::Other => "",
                    };
                    *global = true;
                    if last == Last::Start
                        && replacement.is_empty()
                        && let Some(moves) = &mut self.moves
                        && let Some(next) = next
                    {
                        moves.removed.push((next.start, colon));
                    }
                    self.replace(colon, token.end, replacement);
                    continue;
                }
                Function => {
                    let name = token.name(self.css);
                    let own = colons == 1
                        && (name.eq_ignore_ascii_case("global")
                            || name.eq_ignore_ascii_case("local"));
                    if !own && !name.starts_with("view-transition") {
                        self.selector(children, global, true);
                    }
                    last = Last::Other;
                }
                Parens => {
                    self.selector(children, global, true);
                    last = Last::Other;
                }
                Delim(b'.') if *global => {
                    if let Some(name) = values.0.first()
                        && name.start == token.end
                        && name.kind == Name
                    {
                        self.wrap(at, name.end);
                        values.next();
                    }
                    last = Last::Other;
                }
                Id if *global => {
                    self.wrap(at, token.end);
                    last = Last::Other;
                }
                Delim(b',') => last = Last::Comma,
                Delim(b'>' | b'+' | b'~') => last = Last::Combinator,
                _ => last = Last::Other,
            }
            colons = 0;
        }
    }

    fn wrap(&mut self, start: usize, end: usize) {
        self.replace(start, start, ":global(");
        self.replace(end, end, ")");
    }

    fn replace(&mut self, start: usize, end: usize, text: &str) {
        self.output.push_str(&self.css[self.copied..start]);
        if let Some(moves) = &mut self.moves {
            // Inserted text has no place of its own, so its start stands for what it replaced.
            if !text.is_empty() {
                moves.stretches.push((self.output.len(), start));
            }
            moves.stretches.push((self.output.len() + text.len(), end));
        }
        self.output.push_str(text);
        self.copied = end;
    }
}
