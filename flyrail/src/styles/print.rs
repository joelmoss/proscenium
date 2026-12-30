//! Prints one selector, at-rule prelude or declaration without its comments and spare whitespace,
//! and rebases its URLs. Whitespace is dropped only where it is known to mean nothing. Other tokens
//! are copied as written.
#[cfg(test)]
use super::syntax::parse;
use super::syntax::{Kind, Token, escape};

/// Reuse the nesting stack across statements. Token offsets refer to the original file, so
/// `text` starts at byte zero and ends just after this statement, before its delimiter.
#[derive(Default)]
pub(super) struct Scratch(Vec<Group>);

impl Scratch {
    pub fn compact(
        &mut self,
        out: &mut String,
        files: &super::Files<'_>,
        file: &str,
        text: &str,
        tokens: &[Token],
        selector: bool,
    ) -> Result<(), String> {
        print_into(out, self, file, text, tokens, selector, |url| {
            files.rebase(file, url)
        })
    }
}

/// Decodes a quoted string, or a `url()` whose argument has no quotes.
pub(super) fn unquote(text: &str) -> Result<String, String> {
    let bad = || format!("invalid string or URL: {text}");
    let (body, quote) = match text.chars().next() {
        Some(quote @ ('"' | '\'')) => (text[1..].strip_suffix(quote), Some(quote)),
        _ => {
            let argument = text.split_once('(').map(|(_, rest)| rest);
            (argument.and_then(|rest| rest.strip_suffix(')')), None)
        }
    };
    let mut rest = body.ok_or_else(bad)?;
    if quote.is_none() {
        rest = rest.trim_start_matches(is_space);
    }
    let mut out = String::with_capacity(rest.len());
    while let Some(char) = rest.chars().next() {
        rest = &rest[char.len_utf8()..];
        match char {
            '\\' => {
                let continued = rest
                    .strip_prefix("\r\n")
                    .or_else(|| rest.strip_prefix(['\n', '\r', '\x0c']));
                if let Some(next) = continued {
                    if quote.is_none() {
                        return Err(bad());
                    }
                    rest = next;
                } else if rest.is_empty() {
                    return Err(bad());
                } else {
                    let (decoded, length) = escape(rest);
                    out.push(decoded);
                    rest = &rest[length..];
                }
            }
            _ if quote.is_none() && is_space(char) => {
                // Only the end of an unquoted URL can have whitespace.
                rest = rest.trim_start_matches(is_space);
                if !rest.is_empty() {
                    return Err(bad());
                }
            }
            '\n' | '\r' | '\x0c' => return Err(bad()),
            '"' | '\'' if quote.is_none_or(|quote| quote == char) => return Err(bad()),
            '(' if quote.is_none() => return Err(bad()),
            _ => out.push(char),
        }
    }
    Ok(out)
}

fn is_space(char: char) -> bool {
    matches!(char, ' ' | '\t' | '\n' | '\r' | '\x0c')
}

/// Decides which whitespace can go.
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    /// Custom properties and style queries, whose text can be read back or compared.
    Exact,
    Value,
    Selector,
    Attribute,
    /// Parentheses in a prelude, which can hold a selector, a declaration or arithmetic.
    Query,
}

#[derive(Clone, Copy, PartialEq)]
enum Side {
    Edge,
    Open,
    Close,
    Token(Kind),
}

impl Side {
    fn is_delim(self, set: &[u8]) -> bool {
        matches!(self, Side::Token(Kind::Delim(byte)) if set.contains(&byte))
    }
}

struct Group {
    close: u8,
    mode: Mode,
    /// Strings directly inside are URLs.
    links: bool,
}

struct Printer<'a> {
    text: &'a str,
    out: &'a mut String,
    top: Mode,
    groups: &'a mut Vec<Group>,
    /// What was printed last, and what was skipped since.
    left: Side,
    comment: bool,
    space: bool,
    /// Where the last token is in `text`.
    start: usize,
    end: usize,
    /// Where the value of a declaration starts, just after the colon.
    value: Option<usize>,
}

fn print_into(
    out: &mut String,
    scratch: &mut Scratch,
    file: &str,
    text: &str,
    tokens: &[Token],
    selector: bool,
    rebase: impl Fn(&str) -> Result<String, String>,
) -> Result<(), String> {
    let first = tokens.first();
    let top = if selector {
        Mode::Selector
    } else if first.is_some_and(|t| t.kind == Kind::Name && t.name(text).starts_with("--")) {
        Mode::Exact
    } else {
        Mode::Value
    };
    // A namespace is an identifier that looks like a URL.
    let is_namespace = first.is_some_and(|token| {
        token.kind == Kind::At && token.name(text).eq_ignore_ascii_case("namespace")
    });
    let colon = tokens
        .iter()
        .find(|token| !selector && token.kind == Kind::Delim(b':'));
    let start = first.map_or(0, |t| t.start);
    let mut printer = Printer {
        text,
        out,
        top,
        groups: &mut scratch.0,
        left: Side::Edge,
        comment: false,
        space: false,
        start,
        end: start,
        value: colon.map(|token| token.end),
    };
    let located = |error: String| format!("{file}: {error}");
    let resolve = |raw: &str| -> Result<String, String> {
        let url = unquote(raw).map_err(located)?;
        if is_namespace { Ok(url) } else { rebase(&url) }
    };

    for (index, token) in tokens.iter().enumerate() {
        printer.skip(token.start).map_err(located)?;
        let before = &tokens[..index];
        // `(name: value)`. A space after any other colon in a prelude is left alone.
        let is_feature = matches!(
            before,
            [.., a, b, c] if a.kind == Kind::Parens
                && b.kind == Kind::Name
                && c.kind == Kind::Delim(b':')
        );
        printer.join(Side::Token(token.kind), token.start, is_feature);
        let raw = &text[token.start..token.end];
        match token.kind {
            // Only omit a leading zero at a value boundary. Custom properties, selectors,
            // strings and the fractional part of another number must retain their spelling.
            Kind::Other
                if raw == "0"
                    && printer.mode() == Mode::Value
                    && token.start > start
                    && matches!(
                        text.as_bytes().get(token.end..),
                        Some([b'.', b'0'..=b'9', ..])
                    )
                    && matches!(
                        text.as_bytes()[token.start - 1],
                        b':' | b',' | b'(' | b' ' | b'\t' | b'\r' | b'\n'
                    ) => {}
            Kind::TooDeep => return Err(located("CSS is nested too deeply".into())),
            Kind::Bad | Kind::Delim(b'\\') => {
                return Err(located(format!("invalid CSS: {raw}")));
            }
            Kind::Url => {
                printer.out.push_str("url(");
                super::write_string(printer.out, &resolve(raw)?);
                printer.out.push(')');
            }
            Kind::Quoted if printer.groups.last().is_some_and(|group| group.links) => {
                super::write_string(printer.out, &resolve(raw)?);
            }
            _ => printer.out.push_str(raw),
        }
        printer.start = token.start;
        printer.end = token.end;
        printer.open(token, before.last());
    }
    printer.skip(text.len()).map_err(located)?;
    // Older browsers reject an empty custom property unless it has a space.
    if top == Mode::Exact
        && printer.space
        && printer.left == Side::Token(Kind::Delim(b':'))
        && printer.value == Some(printer.end)
    {
        printer.out.push(' ');
    }
    Ok(())
}

impl Printer<'_> {
    fn mode(&self) -> Mode {
        self.groups.last().map_or(self.top, |group| group.mode)
    }

    /// Reads up to the next token. The parser leaves out whitespace, comments and closing brackets.
    fn skip(&mut self, to: usize) -> Result<(), String> {
        let text = self.text;
        let mut at = self.end;
        while at < to {
            let byte = text.as_bytes()[at];
            if is_space(byte as char) {
                self.space = true;
                at += 1;
            } else if text[at..].starts_with("/*") {
                self.comment = true;
                at = text[at + 2..to].find("*/").map_or(to, |n| at + n + 4);
            } else if self.groups.last().is_some_and(|group| group.close == byte) {
                self.join(Side::Close, at, false);
                self.groups.pop();
                self.out.push(byte as char);
                at += 1;
            } else {
                // Past its depth limit, the parser returns only the token that went too deep.
                return Err("CSS is nested too deeply".into());
            }
        }
        Ok(())
    }

    /// Prints what must separate the last thing printed from `right`, which starts at `at`.
    fn join(&mut self, right: Side, at: usize, is_feature: bool) {
        let left = std::mem::replace(&mut self.left, right);
        let comment = std::mem::take(&mut self.comment);
        let space = std::mem::take(&mut self.space);
        if space {
            if !self.is_spare(left, right, at, is_feature) {
                // An escape such as `\66` would take the space as its own end.
                if comment && self.text[self.start..self.end].contains('\\') {
                    self.out.push_str("/**/");
                }
                self.out.push(' ');
            }
        } else if comment && self.merges(left, self.text.as_bytes()[at]) {
            self.out.push_str("/**/");
        }
    }

    fn is_spare(&self, left: Side, right: Side, at: usize, is_feature: bool) -> bool {
        let after_colon = matches!(left, Side::Token(_)) && self.value == Some(self.end);
        if left == Side::Edge || after_colon || self.value == Some(at + 1) {
            return true;
        }
        let mode = self.mode();
        if mode == Mode::Exact {
            return false;
        }
        let either = |set: &[u8]| left.is_delim(set) || right.is_delim(set);
        if left == Side::Open || right == Side::Close || either(b",") {
            return true;
        }
        match mode {
            // `+` and `-` need their spaces in arithmetic. `/` and `*` do not, but `/*` is a comment.
            Mode::Value => {
                either(b"!") || (either(b"*/") && !(left.is_delim(b"*/") && right.is_delim(b"*/")))
            }
            Mode::Selector => either(b">+~"),
            Mode::Attribute => {
                let is_operator =
                    right.is_delim(b"~|^$*") && self.text.as_bytes().get(at + 1) == Some(&b'=');
                let is_split = matches!(
                    (left, right),
                    (Side::Token(Kind::Delim(_)), Side::Token(Kind::Delim(_)))
                );
                is_operator || (either(b"=") && !is_split)
            }
            Mode::Query => is_feature,
            Mode::Exact => false,
        }
    }

    /// Whether `left` would read differently with `next` directly after it.
    fn merges(&self, left: Side, next: u8) -> bool {
        let Side::Token(kind) = left else {
            return false;
        };
        let in_name =
            next.is_ascii_alphanumeric() || next >= 128 || matches!(next, b'_' | b'-' | b'\\');
        match kind {
            Kind::Name => in_name || next == b'(' || (next == b'>' && self.out.ends_with("--")),
            Kind::At | Kind::Id | Kind::Hash => in_name,
            Kind::Other => in_name || matches!(next, b'.' | b'%' | b'+'),
            Kind::Delim(b'#' | b'@' | b'-' | b'+' | b'.') => in_name || next == b'.',
            Kind::Delim(b'/') => next == b'*',
            Kind::Delim(b'<') => next == b'!',
            Kind::Delim(b'|') => next == b'|',
            _ => false,
        }
    }

    /// Enters the group that `token` opens, if it opens one.
    fn open(&mut self, token: &Token, before: Option<&Token>) {
        let close = match token.kind {
            Kind::Function | Kind::Parens => b')',
            Kind::Brackets => b']',
            Kind::Block => b'}',
            _ => return,
        };
        let parent = self.mode();
        let mut mode = match parent {
            Mode::Selector if token.kind == Kind::Brackets => Mode::Attribute,
            Mode::Selector => Mode::Query,
            _ => parent,
        };
        let mut links = false;
        if token.kind == Kind::Function {
            let name = token.name(self.text);
            let is = |other: &str| name.eq_ignore_ascii_case(other);
            links = ["url", "src", "image", "image-set", "-webkit-image-set"]
                .into_iter()
                .any(is);
            if is("style") {
                mode = Mode::Exact;
            } else if parent == Mode::Selector
                && before.is_some_and(|token| token.kind == Kind::Delim(b':'))
                // `:nth-child(+ 3)` is invalid and must stay so.
                && !name.get(..4).is_some_and(|start| start.eq_ignore_ascii_case("nth-"))
            {
                mode = Mode::Selector;
            }
        }
        self.groups.push(Group { close, mode, links });
        self.left = Side::Open;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn print(
        file: &str,
        text: &str,
        selector: bool,
        rebase: impl Fn(&str) -> Result<String, String>,
    ) -> Result<String, String> {
        let mut out = String::new();
        print_into(
            &mut out,
            &mut Scratch::default(),
            file,
            text,
            &parse(text),
            selector,
            rebase,
        )?;
        Ok(out)
    }

    fn run(text: &str, selector: bool) -> Result<String, String> {
        print("a.css", text, selector, |url| {
            Ok(format!("/{}", url.trim_start_matches('/')))
        })
    }

    #[track_caller]
    fn assert_all(selector: bool, cases: &[(&str, &str)]) {
        for (text, expected) in cases {
            let printed = run(text, selector).unwrap();
            assert_eq!(printed, *expected, "from {text:?}");
            assert_eq!(run(&printed, selector).unwrap(), printed, "printed twice");
        }
    }

    #[test]
    fn selectors_keep_descendant_combinators() {
        assert_all(
            true,
            &[
                (" .a  \n .b , .c > .d + .e ~ .f ", ".a .b,.c>.d+.e~.f"),
                ("a :hover", "a :hover"),
                ("& .b", "& .b"),
                ("* .a *", "* .a *"),
                (":is( .a > .b , .c ) .d", ":is(.a>.b,.c) .d"),
                (
                    "[ data-a ~= \"b  c\" i ] [b = c]",
                    "[data-a~=\"b  c\" i] [b=c]",
                ),
                ("[a ~ = b]", "[a ~ =b]"),
                (":nth-child( 2n + 1 )", ":nth-child(2n + 1)"),
                ("> .a", ">.a"),
            ],
        );
    }

    #[test]
    fn comments_go_unless_tokens_would_join() {
        assert_all(
            true,
            &[
                ("a/* x */.b", "a.b"),
                ("a /* x */ .b", "a .b"),
                ("a/**/b", "a/**/b"),
                ("[a='/* x */']", "[a='/* x */']"),
            ],
        );
        assert_all(
            false,
            &[
                ("margin:1/**/px", "margin:1/**/px"),
                ("margin/**/:/**/0/* } */", "margin:0"),
                ("a:b / /**/ * c", "a:b/ *c"),
            ],
        );
    }

    #[test]
    fn escapes_keep_their_own_space() {
        assert_all(
            true,
            &[
                (".\\66 .b", ".\\66 .b"),
                (".\\66  .b", ".\\66  .b"),
                (".\\66/**/ .b", ".\\66/**/ .b"),
                (".sm\\:x\\,y , .b", ".sm\\:x\\,y,.b"),
            ],
        );
    }

    #[test]
    fn preludes_keep_keywords_and_arithmetic_apart() {
        assert_all(
            true,
            &[
                (
                    "@media screen  and ( min-width : calc( 1px + 2px ) )",
                    "@media screen and (min-width :calc(1px + 2px))",
                ),
                (
                    "(min-width: 1px) and (not (a: b))",
                    "(min-width:1px) and (not (a:b))",
                ),
                ("(400px <= width)", "(400px <= width)"),
                ("(.a :hover) to (.b)", "(.a :hover) to (.b)"),
                ("@page :first", "@page :first"),
                ("style(--x: a, b)", "style(--x: a, b)"),
            ],
        );
    }

    #[test]
    fn declarations_keep_significant_whitespace() {
        assert_all(
            false,
            &[
                ("color : red ! important", "color:red!important"),
                ("margin: 0  -1px\n+2px", "margin:0 -1px +2px"),
                (
                    "width: calc( (1px + 2px) * 3 - var( --a , ) )",
                    "width:calc((1px + 2px)*3 - var(--a,))",
                ),
                ("grid-area: 1 / 2 / -1", "grid-area:1/2/-1"),
                (
                    "grid-template: [ a ] 1fr [b] / auto",
                    "grid-template:[a] 1fr [b]/auto",
                ),
                (
                    "content: \"a  \\\" /* b */\"  'c'",
                    "content:\"a  \\\" /* b */\" 'c'",
                ),
                ("*zoom : 1", "*zoom:1"),
            ],
        );
    }

    #[test]
    fn fractions_are_shortened_only_in_values() {
        assert_all(
            false,
            &[
                ("opacity: 0.8", "opacity:.8"),
                ("color: oklch(45% 0.15 250)", "color:oklch(45% .15 250)"),
                ("transform: scale(0.2,0.75)", "transform:scale(.2,.75)"),
                ("--fraction: 0.8", "--fraction:0.8"),
                ("content: '0.8'", "content:'0.8'"),
            ],
        );
    }

    #[test]
    fn custom_properties_only_collapse_whitespace() {
        assert_all(
            false,
            &[
                ("--x :  a ,  b", "--x:a , b"),
                ("--x: ", "--x: "),
                ("--x:", "--x:"),
                ("--x:{ a : b;\n c:d }", "--x:{ a : b; c:d }"),
                ("--x:a/* c */b", "--x:a/**/b"),
                ("--x: ( 1 * 2 ) !important", "--x:( 1 * 2 ) !important"),
                ("--x: url( a.png )", "--x:url(\"/a.png\")"),
            ],
        );
    }

    #[test]
    fn rebases_every_form_of_url() {
        assert_all(
            false,
            &[
                ("a:url(b.png)", "a:url(\"/b.png\")"),
                ("a:URL( b\\29 \\ c.png\n)", "a:url(\"/b) c.png\")"),
                ("a:url( 'b\\\"c.png' )", "a:url(\"/b\\\"c.png\")"),
                ("a:url(b) url(c)", "a:url(\"/b\") url(\"/c\")"),
                (
                    "a:image-set( \"b.png\" type(\"image/png\") 1x , url(c) 2x)",
                    "a:image-set(\"/b.png\" type(\"image/png\") 1x,url(\"/c\") 2x)",
                ),
                ("a:format(\"b\") \"url(c)\"", "a:format(\"b\") \"url(c)\""),
            ],
        );
        assert_all(true, &[("@namespace a url(b)", "@namespace a url(\"b\")")]);
    }

    #[test]
    fn reports_a_url_that_cannot_be_rebased() {
        let result = print("a.css", "a:url(../b)", false, |_| Err("outside".into()));
        assert_eq!(result.unwrap_err(), "outside");
    }

    #[test]
    fn rejects_broken_tokens_and_open_groups() {
        for text in [
            "a:\"b\nc\"",
            "a:url(b c)",
            "a:url(b'c)",
            "a:\"b",
            "a:b\\\nc",
            "a:calc((1px",
        ] {
            let error = run(text, false).unwrap_err();
            assert!(error.starts_with("a.css: "), "{text:?}: {error}");
        }
        let deep = format!("a:{}", "(".repeat(300));
        assert!(run(&deep, false).unwrap_err().contains("too deeply"));
    }

    #[test]
    fn unquote_decodes_strings_and_urls() {
        for (text, expected) in [
            ("\"./b.css\"", "./b.css"),
            ("'a\"b'", "a\"b"),
            ("'\\62 .css'", "b.css"),
            ("'a\\\r\nb\\\nc'", "abc"),
            ("\"é\\é\"", "éé"),
            ("url( a.css )", "a.css"),
            ("url(a\\20 )", "a "),
            ("\"\"", ""),
        ] {
            assert_eq!(unquote(text).unwrap(), expected, "from {text:?}");
        }
        for text in [
            "", "\"", "a", "\"a", "\"a'", "\"a\\\"", "\"a\"b\"", "\"a\nb\"", "url(a b)",
        ] {
            assert!(unquote(text).is_err(), "{text:?}");
        }
    }
}
