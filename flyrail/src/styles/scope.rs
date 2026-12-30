//! CSS Modules names. Classes, IDs, keyframes, containers and counter styles are local to a file,
//! and `:global` and `:local` switch that off and on. Everything else is copied as written.
use super::syntax::{Kind::*, Token, Values, parse};
use std::collections::BTreeSet;
use std::fmt::Write;

pub(super) struct Scope {
    suffix: Option<String>,
    /// Every local name so far, without its escapes.
    pub names: BTreeSet<String>,
}

impl Scope {
    /// A local `name` becomes `name_suffix`. Without a suffix, all CSS is left as it is.
    pub fn new(suffix: Option<String>) -> Self {
        Self {
            suffix,
            names: BTreeSet::new(),
        }
    }

    /// Takes the text before a rule's `{`, or a whole `@scope` prelude, which also has selectors.
    /// `nested` is whether `&` stands for a parent rule, so the selector can start with `>`.
    /// Returns the new text, and whether `:global` applies to the rules inside this one.
    /// A top level rule that is only `:global` becomes `@media all`, as it has no selector.
    pub fn selector(
        &mut self,
        css: &str,
        inherited_global: bool,
        nested: bool,
    ) -> Result<(String, bool), String> {
        if self.suffix.is_none() {
            return Ok((css.into(), inherited_global));
        }
        let tokens = parse(css);
        let Some(first) = tokens.first() else {
            return Err(format!("`{}` is not a selector", css.trim()));
        };
        let mut global = inherited_global;
        let mut rewriter = Rewriter::new(self, css);
        rewriter.copied = first.start;
        let place = Place {
            relative: nested,
            root: !nested,
            glued: false,
            whole: true,
        };
        let end = rewriter.selectors(Values(&tokens), first.start, place, &mut global)?;
        Ok((rewriter.finish(end), global))
    }

    /// Takes an at-rule from its `@` to before its `{`. Use `selector` for `@scope`.
    pub fn at_rule(&mut self, text: &str) -> String {
        if self.suffix.is_none() {
            return text.into();
        }
        let tokens = parse(text);
        let mut values = Values(&tokens);
        let Some((token, _)) = values.next().filter(|(token, _)| token.kind == At) else {
            return text.into();
        };
        let name = token.name(text);
        let name = unprefixed(&name);
        let mut rewriter = Rewriter::new(self, text);
        if name.eq_ignore_ascii_case("keyframes") {
            rewriter.idents(values, reserved, true);
        } else if name.eq_ignore_ascii_case("counter-style") {
            rewriter.idents(values, known_counter_style, false);
        } else if name.eq_ignore_ascii_case("container") {
            rewriter.container_query(values);
        }
        rewriter.finish(text.len())
    }

    /// Takes a declaration, with its property.
    pub fn declaration(&mut self, text: &str) -> String {
        let head = text.split(':').next().unwrap_or_default().trim();
        let plain = head.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-');
        if self.suffix.is_none() || (plain && Property::parse(head).is_none()) {
            return text.into();
        }
        let tokens = parse(text);
        let mut values = Values(&tokens);
        let property = values
            .next()
            .filter(|(token, _)| token.kind == Name)
            .and_then(|(token, _)| Property::parse(&token.name(text)));
        let colon = values
            .next()
            .is_some_and(|(token, _)| token.kind == Delim(b':'));
        let Some(property) = property.filter(|_| colon) else {
            return text.into();
        };
        let mut rewriter = Rewriter::new(self, text);
        match property {
            Property::Animation => rewriter.animation(values, [false; 5], false),
            Property::AnimationName => rewriter.idents(values, reserved, true),
            Property::Container => rewriter.idents(values, reserved_container, false),
            Property::CounterStyle => rewriter.idents(values, known_counter_style, false),
            Property::Content => rewriter.content(values),
            Property::System => {
                let extends = values
                    .next()
                    .is_some_and(|(token, _)| is(token, text, "extends"));
                if extends {
                    rewriter.idents(values, known_counter_style, false);
                }
            }
        }
        rewriter.finish(text.len())
    }

    fn write(&mut self, out: &mut String, name: &str) {
        let negative = name.starts_with('-');
        for (at, char) in name.char_indices() {
            let digit = char.is_ascii_digit() && (at == 0 || (at == 1 && negative));
            match char {
                '\0' => out.push(char::REPLACEMENT_CHARACTER),
                _ if digit || char.is_ascii_control() => {
                    let _ = write!(out, "\\{:x} ", char as u32);
                }
                '-' | '_' => out.push(char),
                _ if char.is_ascii_alphanumeric() || !char.is_ascii() => out.push(char),
                _ => out.extend(['\\', char]),
            }
        }
        if let Some(suffix) = &self.suffix {
            out.push('_');
            out.push_str(suffix);
        }
        if !self.names.contains(name) {
            self.names.insert(name.to_owned());
        }
    }
}

#[derive(Clone, Copy)]
enum Property {
    Animation,
    AnimationName,
    Container,
    CounterStyle,
    Content,
    System,
}

impl Property {
    fn parse(name: &str) -> Option<Self> {
        // `system` and `fallback` are only valid in `@counter-style`.
        const PROPERTIES: [(&str, Property); 9] = [
            ("animation", Property::Animation),
            ("animation-name", Property::AnimationName),
            ("container", Property::Container),
            ("container-name", Property::Container),
            ("list-style", Property::CounterStyle),
            ("list-style-type", Property::CounterStyle),
            ("fallback", Property::CounterStyle),
            ("content", Property::Content),
            ("system", Property::System),
        ];
        let name = unprefixed(name);
        PROPERTIES
            .iter()
            .find(|(property, _)| property.eq_ignore_ascii_case(name))
            .map(|&(_, property)| property)
    }
}

/// `-webkit-animation` to `animation`. Custom properties are left alone.
fn unprefixed(name: &str) -> &str {
    match name.strip_prefix('-') {
        Some(rest) if !rest.starts_with('-') => rest.split_once('-').map_or(name, |(_, name)| name),
        _ => name,
    }
}

fn any(names: &[&str], name: &str) -> bool {
    names.iter().any(|other| other.eq_ignore_ascii_case(name))
}

fn is(token: &Token, css: &str, name: &str) -> bool {
    matches!(token.kind, Name | Function) && token.name(css).eq_ignore_ascii_case(name)
}

fn reserved(name: &str) -> bool {
    any(
        &[
            "none",
            "initial",
            "inherit",
            "unset",
            "default",
            "revert",
            "revert-layer",
        ],
        name,
    )
}

fn reserved_container(name: &str) -> bool {
    reserved(name) || any(&["and", "or", "not"], name)
}

/// Names that `list-style` and `counter()` give a meaning to without a `@counter-style`.
fn known_counter_style(name: &str) -> bool {
    const KNOWN: &[&str] = &[
        "inside",
        "outside",
        "decimal",
        "decimal-leading-zero",
        "arabic-indic",
        "armenian",
        "upper-armenian",
        "lower-armenian",
        "bengali",
        "cambodian",
        "khmer",
        "cjk-decimal",
        "devanagari",
        "georgian",
        "gujarati",
        "gurmukhi",
        "hebrew",
        "kannada",
        "lao",
        "malayalam",
        "mongolian",
        "myanmar",
        "oriya",
        "persian",
        "lower-roman",
        "upper-roman",
        "tamil",
        "telugu",
        "thai",
        "tibetan",
        "lower-alpha",
        "lower-latin",
        "upper-alpha",
        "upper-latin",
        "lower-greek",
        "hiragana",
        "hiragana-iroha",
        "katakana",
        "katakana-iroha",
        "disc",
        "circle",
        "square",
        "disclosure-open",
        "disclosure-closed",
        "cjk-earthly-branch",
        "cjk-heavenly-stem",
        "cjk-ideographic",
        "japanese-informal",
        "japanese-formal",
        "korean-hangul-formal",
        "korean-hanja-informal",
        "korean-hanja-formal",
        "simp-chinese-informal",
        "simp-chinese-formal",
        "trad-chinese-informal",
        "trad-chinese-formal",
        "ethiopic-numeric",
    ];
    reserved(name) || any(KNOWN, name)
}

/// Whether whitespace separates two tokens. `gap` is the text between them.
fn spaced(mut gap: &str) -> bool {
    let space = |text: &str| text.bytes().any(|c| c.is_ascii_whitespace());
    while let Some((before, comment)) = gap.split_once("/*") {
        if space(before) {
            return true;
        }
        gap = comment.split_once("*/").map_or("", |(_, after)| after);
    }
    space(gap)
}

/// The end of the whitespace and comments at `at`.
fn skip(css: &str, mut at: usize) -> usize {
    loop {
        let rest = css[at..].trim_start_matches(|char: char| char.is_ascii_whitespace());
        at = css.len() - rest.len();
        let Some(comment) = rest.strip_prefix("/*") else {
            return at;
        };
        at = comment
            .find("*/")
            .map_or(css.len(), |length| at + length + "/**/".len());
    }
}

/// The end of a token, including its children and closing bracket.
fn end_of(css: &str, token: &Token, children: Values) -> usize {
    if !matches!(token.kind, Function | Parens | Brackets | Block) {
        return token.end;
    }
    let content = children.fold(token.end, |_, (token, children)| {
        end_of(css, token, children)
    });
    css.len().min(skip(css, content) + 1)
}

/// What comes after the first comma of a `var()`.
fn fallback(mut values: Values) -> Values {
    values.find(|(token, _)| token.kind == Delim(b','));
    values
}

#[derive(Clone, Copy, PartialEq)]
enum Last {
    Start,
    Comma,
    Combinator,
    Other,
}

/// Where a list of selectors is.
#[derive(Clone, Copy)]
struct Place {
    /// A selector can start with a combinator.
    relative: bool,
    /// This is all of a rule that is not nested.
    root: bool,
    /// The first selector continues a compound selector, as in `.a:global(.b)`.
    glued: bool,
    /// Nothing outside the list is part of the same selector, so it can have commas.
    whole: bool,
}

struct Rewriter<'a, 's> {
    scope: &'s mut Scope,
    css: &'a str,
    out: String,
    copied: usize,
}

impl<'a, 's> Rewriter<'a, 's> {
    fn new(scope: &'s mut Scope, css: &'a str) -> Self {
        Self {
            scope,
            css,
            out: String::with_capacity(css.len()),
            copied: 0,
        }
    }

    fn finish(mut self, end: usize) -> String {
        self.out.push_str(&self.css[self.copied..end]);
        self.out
    }

    fn replace(&mut self, start: usize, end: usize, text: &str) {
        self.out.push_str(&self.css[self.copied..start]);
        self.out.push_str(text);
        self.copied = end;
    }

    /// Writes a class, ID, identifier or string as a local name.
    fn rename(&mut self, token: &Token) {
        let name = token.name(self.css);
        let start = token.start + usize::from(token.kind == Id);
        self.replace(start, token.end, "");
        let name = if token.kind == Quoted {
            &name[1..name.len() - 1]
        } else {
            &name[..]
        };
        self.scope.write(&mut self.out, name);
    }

    /// `end` is where the list starts. Returns where its last token ends.
    fn selectors(
        &mut self,
        mut values: Values,
        mut end: usize,
        place: Place,
        global: &mut bool,
    ) -> Result<usize, String> {
        let css = self.css;
        let mut last = Last::Start;
        // The colons before a pseudo-class or pseudo-element, and where they start.
        let mut colons = 0;
        let mut colon = 0;
        // Whether they continue a compound selector.
        let mut glued = false;
        while let Some((token, children)) = values.next() {
            let start = token.start;
            let previous = end;
            end = token.end;
            if token.kind == Delim(b':') {
                if colons == 0 {
                    colon = start;
                    glued = match last {
                        Last::Start => place.glued,
                        Last::Comma | Last::Combinator => false,
                        Last::Other => !spaced(&css[previous..start]),
                    };
                }
                colons += 1;
                continue;
            }
            let pseudo = colons == 1 && previous == start;
            colons = 0;
            let switch = if pseudo && is(token, css, "global") {
                Some(true)
            } else if pseudo && is(token, css, "local") {
                Some(false)
            } else {
                None
            };
            let next = values.0.first();
            let ends = next.is_none_or(|next| next.kind == Delim(b','));
            match (token.kind, switch) {
                (Name, Some(mode)) => {
                    *global = mode;
                    if ends && last == Last::Combinator {
                        return Err(self.error("has nothing after a combinator"));
                    }
                    let text = if !ends || last == Last::Other {
                        ""
                    } else if place.root && last == Last::Start && next.is_none() {
                        "@media all"
                    } else {
                        "&"
                    };
                    // Keep one space of the two in `.a :global .b`, and the only one in
                    // `.a:global .b`.
                    let stop = match next {
                        Some(next) if !ends && !glued => next.start,
                        _ => end,
                    };
                    self.replace(colon, stop, text);
                    if !text.is_empty() {
                        last = Last::Other;
                    }
                    continue;
                }
                (Function, Some(mode)) => {
                    let Some(first) = children.0.first() else {
                        return Err(self.error("has an empty `:global()` or `:local()`"));
                    };
                    let starts = matches!(last, Last::Start | Last::Comma);
                    let alone = place.whole && starts && !glued && ends;
                    let mut siblings = children;
                    let list = siblings.any(|(token, _)| token.kind == Delim(b','));
                    let element = matches!(first.kind, Name | Delim(b'*' | b'|'));
                    let joins = next.is_some_and(|next| {
                        matches!(next.kind, Name | Function | Other)
                            && next.start == end_of(css, token, children)
                    });
                    // Without `:is()`, these would lose their grouping or join the text beside them.
                    let wrap = (list && !alone) || (element && glued) || joins;
                    self.replace(colon, first.start, if wrap { ":is(" } else { "" });
                    let inner = Place {
                        relative: !wrap
                            && (last == Last::Other
                                || (last != Last::Combinator && place.relative)),
                        root: false,
                        glued: glued && !wrap,
                        whole: wrap || alone,
                    };
                    let mut mode = mode;
                    let content = self.selectors(children, first.start, inner, &mut mode)?;
                    let close = skip(css, content);
                    if close == css.len() {
                        return Err(self.error("has an unclosed bracket"));
                    }
                    end = close + 1;
                    self.replace(content, end, if wrap { ")" } else { "" });
                    last = Last::Other;
                }
                (Function | Parens, _) => {
                    // The classes in `::view-transition-group(.a)` are not those of elements.
                    let transition = token.kind == Function
                        && token
                            .name(css)
                            .to_ascii_lowercase()
                            .starts_with("view-transition");
                    end = if transition {
                        end_of(css, token, children)
                    } else {
                        let inner = Place {
                            relative: true,
                            root: false,
                            glued: false,
                            whole: true,
                        };
                        let content = self.selectors(children, end, inner, global)?;
                        css.len().min(skip(css, content) + 1)
                    };
                    last = Last::Other;
                }
                (Brackets, _) => {
                    end = end_of(css, token, children);
                    last = Last::Other;
                }
                (Block, _) => return Err(self.error("has an unexpected `{`")),
                (Delim(b'.'), _) => {
                    if let Some(name) = next
                        && name.kind == Name
                        && name.start == end
                    {
                        values.next();
                        end = name.end;
                        if !*global {
                            self.rename(name);
                        }
                    }
                    last = Last::Other;
                }
                (Id, _) => {
                    if !*global {
                        self.rename(token);
                    }
                    last = Last::Other;
                }
                (Delim(b','), _) => {
                    if last == Last::Combinator {
                        return Err(self.error("has nothing after a combinator"));
                    }
                    last = Last::Comma;
                }
                (Delim(b'>' | b'+' | b'~'), _) => {
                    if last == Last::Combinator || (last != Last::Other && !place.relative) {
                        return Err(self.error("has nothing before a combinator"));
                    }
                    last = Last::Combinator;
                }
                _ => last = Last::Other,
            }
        }
        if last == Last::Combinator {
            return Err(self.error("has nothing after a combinator"));
        }
        Ok(end)
    }

    fn error(&self, problem: &str) -> String {
        format!("the selector `{}` {problem}", self.css.trim())
    }

    /// Renames every identifier up to a `/` or `!`, except those that `keep` returns true for.
    fn idents(&mut self, values: Values, keep: fn(&str) -> bool, strings: bool) {
        for (token, children) in values {
            match token.kind {
                Delim(b'/' | b'!') => return,
                Name if !keep(&token.name(self.css)) => self.rename(token),
                Quoted if strings => self.string(token),
                Function if is(token, self.css, "var") || is(token, self.css, "env") => {
                    self.idents(fallback(children), keep, strings);
                }
                _ => {}
            }
        }
    }

    /// The name of an animation can be a string, where a reserved word is not special.
    fn string(&mut self, token: &Token) {
        let name = token.name(self.css);
        // It would be special as an identifier in a browser without support for strings.
        if !reserved(&name[1..name.len() - 1]) {
            self.rename(token);
        }
    }

    /// A keyword has its own meaning the first time, and after that it can be the name.
    /// `used` is which of the `KEYWORDS` have been found in this item, and `named` is for the name.
    fn animation(&mut self, mut values: Values, mut used: [bool; 5], mut named: bool) {
        const EASING: usize = 0;
        const COUNT: usize = 1;
        const KEYWORDS: [&[&str]; 5] = [
            &[
                "linear",
                "ease",
                "ease-in",
                "ease-out",
                "ease-in-out",
                "step-start",
                "step-end",
            ],
            &["infinite"],
            &["normal", "reverse", "alternate", "alternate-reverse"],
            &["none", "forwards", "backwards", "both"],
            &["running", "paused"],
        ];
        let css = self.css;
        while let Some((token, children)) = values.next() {
            match token.kind {
                Delim(b'!') => return,
                Delim(b',') => {
                    used = [false; 5];
                    named = false;
                }
                Name => {
                    let name = token.name(css);
                    let keyword = (0..KEYWORDS.len())
                        .find(|&index| !used[index] && any(KEYWORDS[index], &name));
                    if let Some(index) = keyword {
                        used[index] = true;
                    } else if !named {
                        named = true;
                        if !reserved(&name) {
                            self.rename(token);
                        }
                    }
                }
                Quoted if !named => {
                    named = true;
                    self.string(token);
                }
                Other => {
                    // `1.5s` is three tokens, and only the last one shows that it is a time.
                    let continues = values
                        .0
                        .first()
                        .is_some_and(|next| next.kind == Delim(b'.') && next.start == token.end);
                    if !continues && css[token.start..token.end].parse::<f64>().is_ok() {
                        used[COUNT] = true;
                    }
                }
                Function => {
                    let name = token.name(css);
                    if any(&["cubic-bezier", "steps", "linear"], &name) {
                        used[EASING] = true;
                    } else if any(&["var", "env"], &name) {
                        self.animation(fallback(children), used, named);
                    }
                }
                _ => {}
            }
        }
    }

    /// Renames the counter styles in `counter(name, style)` and `counters(name, "string", style)`.
    fn content(&mut self, values: Values) {
        for (token, children) in values {
            if is(token, self.css, "counter") {
                self.idents(fallback(children), known_counter_style, false);
            } else if is(token, self.css, "counters") {
                self.idents(fallback(fallback(children)), known_counter_style, false);
            } else if is(token, self.css, "var") || is(token, self.css, "env") {
                self.content(fallback(children));
            }
        }
    }

    /// Each query in a list can start with the name of a container.
    fn container_query(&mut self, values: Values) {
        let mut starts = true;
        for (token, _) in values {
            if starts && token.kind == Name && !reserved_container(&token.name(self.css)) {
                self.rename(token);
            }
            starts = token.kind == Delim(b',');
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope() -> Scope {
        Scope::new(Some("s".into()))
    }

    #[track_caller]
    fn selectors(nested: bool, cases: &[(&str, &str, bool)]) {
        for &(css, expected, global) in cases {
            let found = scope().selector(css, false, nested);
            assert_eq!(found, Ok((expected.into(), global)), "{css}");
        }
    }

    #[test]
    fn scopes_classes_and_ids_but_not_lookalikes() {
        selectors(
            false,
            &[
                (" .a#b.c > d ", ".a_s#b_s.c_s > d", false),
                (r#"[x=".a"].b[y]"#, r#"[x=".a"].b_s[y]"#, false),
                (".a/* .b */ .c", ".a_s/* .b */ .c_s", false),
                (
                    ":is(.a, :not(#b)):nth-child(2n + 1 of .c)",
                    ":is(.a_s, :not(#b_s)):nth-child(2n + 1 of .c_s)",
                    false,
                ),
                (
                    "::view-transition-group(*.a)",
                    "::view-transition-group(*.a)",
                    false,
                ),
            ],
        );
    }

    #[test]
    fn decodes_and_escapes_names() {
        let mut scope = scope();
        let (css, _) = scope
            .selector(r".sm\:x.\31 0 .\66 oo#é\ ", false, false)
            .unwrap();
        assert_eq!(css, r".sm\:x_s.\31 0_s .foo_s#é\ _s");
        let names: Vec<_> = scope.names.iter().map(String::as_str).collect();
        assert_eq!(names, ["10", "foo", "sm:x", "é "]);
    }

    #[test]
    fn bare_switches_apply_to_the_rest_of_the_rule() {
        selectors(
            false,
            &[
                (":global .a .b", ".a .b", true),
                (".a :global .b, .c", ".a_s .b, .c", true),
                (".a:global .b", ".a_s .b", true),
                (".a:global.b", ".a_s.b", true),
                (".a > :global .b", ".a_s > .b", true),
                (":global .a :local .b", ".a .b_s", false),
                (":global .a:local(.b) .c", ".a.b_s .c", true),
                (":global", "@media all", true),
                (":local", "@media all", false),
            ],
        );
        selectors(
            true,
            &[
                (":global", "&", true),
                (":global > .a", "> .a", true),
                (".a, :global", ".a_s, &", true),
            ],
        );
    }

    #[test]
    fn nested_rules_inherit_global() {
        let mut scope = scope();
        let mut nested = |css| scope.selector(css, true, true).unwrap();
        assert_eq!(nested("&.a #b"), ("&.a #b".into(), true));
        assert_eq!(nested(":local(.a) .b"), (".a_s .b".into(), true));
        assert_eq!(nested(":local .a"), (".a_s".into(), false));
        assert_eq!(
            nested("@scope (.a) to (:local(.b))"),
            ("@scope (.a) to (.b_s)".into(), true)
        );
        assert_eq!(scope.names.len(), 2);
    }

    #[test]
    fn functional_switches_keep_their_grouping() {
        selectors(
            false,
            &[
                (":global(.a) .b", ".a .b_s", false),
                (":global( .a ):hover", ".a:hover", false),
                (":global(.a :local(.b))", ".a .b_s", false),
                (":global(.a, .b)", ".a, .b", false),
                (":global(.a, .b) .c", ":is(.a, .b) .c_s", false),
                (":global(:local(.a, .b)) .c", ":is(.a_s, .b_s) .c_s", false),
                (".a:global(div)", ".a_s:is(div)", false),
                (".a :global(div)", ".a_s div", false),
                (":not(:global(.a, .b), .c)", ":not(.a, .b, .c_s)", false),
            ],
        );
    }

    #[test]
    fn rejects_combinators_without_a_selector() {
        for css in [
            ".a > :global",
            ".a > :global, .b",
            ".a > :global > .b",
            ".a > :global(> .b)",
            ".a >",
            ":global > .a",
            ":global()",
        ] {
            assert!(scope().selector(css, false, false).is_err(), "{css}");
        }
    }

    #[test]
    fn scopes_names_in_at_rules() {
        for (css, expected) in [
            ("@keyframes a", "@keyframes a_s"),
            ("@-webkit-keyframes 'a b'", r"@-webkit-keyframes a\ b_s"),
            ("@counter-style a", "@counter-style a_s"),
            ("@counter-style upper-roman", "@counter-style upper-roman"),
            ("@container a (width > 1px)", "@container a_s (width > 1px)"),
            (
                "@container not (width > 1px)",
                "@container not (width > 1px)",
            ),
            ("@layer a", "@layer a"),
        ] {
            assert_eq!(scope().at_rule(css), expected);
        }
    }

    #[test]
    fn scopes_names_in_declarations() {
        for (css, expected) in [
            ("animation: 1.5s a both", "animation: 1.5s a_s both"),
            (
                "animation: 3s none backwards, ease 2s ease !important",
                "animation: 3s none backwards_s, ease 2s ease_s !important",
            ),
            ("animation: 2 infinite 1s", "animation: 2 infinite_s 1s"),
            ("animation: 1.5s infinite a", "animation: 1.5s infinite a_s"),
            (
                "animation: var(--a, b 1s) steps(2, end)",
                "animation: var(--a, b_s 1s) steps(2, end)",
            ),
            (
                "-webkit-animation-name: a, none, \"b\"",
                "-webkit-animation-name: a_s, none, b_s",
            ),
            ("container: a b / size", "container: a_s b_s / size"),
            ("list-style: inside a", "list-style: inside a_s"),
            ("list-style-type: disc", "list-style-type: disc"),
            (
                "content: counter(a) counters(a, '.', b)",
                "content: counter(a) counters(a, '.', b_s)",
            ),
            ("system: extends a", "system: extends a_s"),
            ("--animation: a", "--animation: a"),
            ("grid-area: a", "grid-area: a"),
        ] {
            assert_eq!(scope().declaration(css), expected);
        }
    }

    #[test]
    fn leaves_css_without_a_suffix_alone() {
        let mut scope = Scope::new(None);
        assert_eq!(
            scope.selector(":global .a", false, false),
            Ok((":global .a".into(), false))
        );
        assert_eq!(scope.at_rule("@keyframes a"), "@keyframes a");
        assert_eq!(scope.declaration("animation: a"), "animation: a");
        assert!(scope.names.is_empty());
    }
}
