// Lightning CSS accepts `:global(...)` but rejects a bare `:global`. This rewrites the bare form,
// which applies to the rest of its rule and to every rule nested in it, into the functional one.
use cssparser::{ParseError, Parser, ParserInput, Token};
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
    if !css.contains(":global") {
        return css.into();
    }
    let mut rewriter = Rewriter {
        css,
        output: String::new(),
        copied: 0,
        moves,
    };
    let mut input = ParserInput::new(css);
    rewriter.rules(&mut Parser::new(&mut input), false, false);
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
    fn rules(&mut self, parser: &mut Parser, global: bool, nested: bool) {
        loop {
            let start = parser.state();
            let (mut at_rule, mut scope, mut custom_property) = (false, false, false);
            match parser.next_including_whitespace_and_comments() {
                Err(_) => return,
                Ok(Token::WhiteSpace(_) | Token::Comment(_) | Token::Semicolon) => continue,
                Ok(Token::AtKeyword(name)) => {
                    at_rule = true;
                    scope = name.eq_ignore_ascii_case("scope");
                }
                // The value of a custom property may itself hold braces.
                Ok(Token::Ident(name)) => custom_property = name.starts_with("--"),
                Ok(_) => {}
            }
            parser.reset(&start);
            let block = loop {
                match parser.next() {
                    Err(_) | Ok(Token::Semicolon) => break false,
                    Ok(Token::CurlyBracketBlock) if !custom_property => break true,
                    Ok(_) => {}
                }
            };
            if !block {
                continue;
            }

            let mut inner = global;
            if !at_rule || (scope && global) {
                parser.reset(&start);
                self.selector(parser, &mut inner, nested);
            }
            inside(parser, |parser| {
                self.rules(parser, inner, nested || !at_rule);
            });
        }
    }

    /// Reads selectors up to the end of the input or the opening brace, which it consumes.
    fn selector(&mut self, parser: &mut Parser, global: &mut bool, nested: bool) {
        let mut last = Last::Start;
        let mut colons = 0;
        let mut colon = 0;
        loop {
            let at = parser.position().byte_index();
            let Ok(token) = parser.next_including_whitespace_and_comments().cloned() else {
                return;
            };
            match token {
                Token::CurlyBracketBlock => return,
                Token::WhiteSpace(_) | Token::Comment(_) => continue,
                Token::Colon => {
                    if colons == 0 {
                        colon = at;
                    }
                    colons += 1;
                    continue;
                }
                Token::Ident(name) if colons == 1 && *name == *"global" => {
                    colons = 0;
                    let end = parser.position().byte_index();
                    let state = parser.state();
                    parser.skip_whitespace();
                    let following = parser.position().byte_index();
                    let (ends, comma) = match parser.next() {
                        Err(_) | Ok(Token::CurlyBracketBlock) => (true, false),
                        Ok(Token::Comma) => (true, true),
                        Ok(_) => (false, false),
                    };
                    parser.reset(&state);
                    let replacement = match last {
                        _ if !ends => "",
                        // `&` would match descendants of the root element only.
                        Last::Start if !nested && !comma => "@media all",
                        Last::Start | Last::Comma => "&",
                        // Lightning CSS reports the `:global` that is left here.
                        Last::Combinator => continue,
                        Last::Other => "",
                    };
                    *global = true;
                    if last == Last::Start
                        && replacement.is_empty()
                        && let Some(moves) = &mut self.moves
                    {
                        moves.removed.push((following, colon));
                    }
                    self.replace(colon, end, replacement);
                    continue;
                }
                Token::Function(name) => {
                    // The first two set their own scope. View transitions take names, not selectors.
                    let own = colons == 1
                        && (name.eq_ignore_ascii_case("global")
                            || name.eq_ignore_ascii_case("local"));
                    if !own && !name.starts_with("view-transition") {
                        inside(parser, |parser| self.selector(parser, global, true));
                    }
                    last = Last::Other;
                }
                Token::ParenthesisBlock => {
                    inside(parser, |parser| self.selector(parser, global, true));
                    last = Last::Other;
                }
                Token::Delim('.') if *global => {
                    if let Ok(Token::Ident(_)) = parser.next_including_whitespace_and_comments() {
                        self.wrap(at, parser.position().byte_index());
                    }
                    last = Last::Other;
                }
                Token::IDHash(_) if *global => {
                    self.wrap(at, parser.position().byte_index());
                    last = Last::Other;
                }
                Token::Comma => last = Last::Comma,
                Token::Delim('>' | '+' | '~') => last = Last::Combinator,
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

/// Reads the block that the last token opened.
pub(super) fn inside<'i>(parser: &mut Parser<'i, '_>, read: impl FnOnce(&mut Parser<'i, '_>)) {
    let _ = parser.parse_nested_block(|parser| {
        read(parser);
        Ok::<_, ParseError<'i, ()>>(())
    });
}
