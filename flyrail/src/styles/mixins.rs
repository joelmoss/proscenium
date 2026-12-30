//! `@define-mixin` and `@mixin`. A mixin belongs to the file that defines it, and has no parameters.
//! A body is inserted as written, so a position in it is `offset` plus its index in the text.
use super::syntax::{Kind, Values, parse};
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

// A chain of mixins that each include another twice doubles at every level, so nesting depth alone
// does not bound the work.
const MAX_EXPANSIONS: usize = 100_000;
const MAX_BYTES: usize = 4 << 20;

#[derive(Default)]
pub(super) struct Mixins {
    sheets: HashMap<String, Sheet>,
    /// The file each URL names, by importer then URL.
    resolved: HashMap<String, HashMap<String, Result<String, String>>>,
    expansions: usize,
    bytes: usize,
    exceeded: bool,
}

struct Sheet {
    source: Arc<str>,
    definitions: HashMap<String, Definition>,
}

struct Definition {
    body: Range<usize>,
    state: State,
}

#[derive(Clone, Copy)]
enum State {
    /// Not expanded yet, so not checked.
    Unchecked,
    Malformed,
    /// Where the body needs a semicolon to end its last declaration, if it was left out.
    Checked(Option<usize>),
}

#[derive(Debug)]
pub(super) struct Expansion {
    /// The file that defines the mixin. Resolve URLs, and `@mixin` without a URL, against it.
    pub file: String,
    /// The body, with its last declaration terminated. Only comments, `<!--` and `-->` can follow an
    /// added semicolon, so `offset` holds for everything else.
    pub text: String,
    /// Where the body starts in `original`.
    pub offset: usize,
    /// The whole source of `file`.
    pub original: Arc<str>,
}

impl Mixins {
    /// Defines the mixin named in `prelude`, replacing any of the same name in `file`.
    ///
    /// `body` is the range inside the braces. Define every mixin of a file before expanding any from
    /// it: a file with a definition is not read again.
    pub(super) fn define(
        &mut self,
        file: &str,
        source: &str,
        prelude: &str,
        body: Range<usize>,
    ) -> Result<(), String> {
        let tokens = parse(prelude);
        let name = Values(&tokens)
            .find(|(token, _)| token.kind == Kind::Name)
            .map(|(token, _)| token.name(prelude).into_owned())
            .ok_or_else(|| format!("{file}: @define-mixin needs a name"))?;
        let definition = Definition {
            body,
            state: State::Unchecked,
        };
        if !self.sheets.contains_key(file) {
            let sheet = Sheet {
                source: source.into(),
                definitions: HashMap::new(),
            };
            self.sheets.insert(file.into(), sheet);
        }
        let sheet = self.sheets.get_mut(file).unwrap();
        sheet.definitions.insert(name, definition);
        Ok(())
    }

    /// Expands `call`, an `@mixin` in `file` without its semicolon.
    ///
    /// The caller bounds the depth of nested calls, which is also what stops a cycle.
    pub(super) fn expand(
        &mut self,
        files: &super::Files<'_>,
        file: &str,
        call: &str,
    ) -> Result<Expansion, String> {
        if self.exceeded {
            return Err(limit());
        }
        let (name, url) = parse_call(call).map_err(|error| format!("{file}: {error}"))?;
        let file = match url {
            Some(url) => self.locate(files, file, &url).map_err(|error| {
                format!("{file}: could not resolve mixin file {url:?} for mixin {name:?}: {error}")
            })?,
            None => file.into(),
        };
        self.insert(file, &name)
    }

    /// The file that `url` names, with its definitions loaded. Failures are kept too, as they do not
    /// count towards the limits.
    fn locate(
        &mut self,
        files: &super::Files<'_>,
        importer: &str,
        url: &str,
    ) -> Result<String, String> {
        if let Some(found) = self.resolved.get(importer).and_then(|urls| urls.get(url)) {
            return found.clone();
        }
        let found = files.resolve(importer, url).and_then(|file| {
            if !self.sheets.contains_key(&file) {
                let source = files.read(&file)?;
                self.sheets.insert(file.clone(), Sheet::new(source));
            }
            Ok(file)
        });
        self.resolved
            .entry(importer.into())
            .or_default()
            .insert(url.into(), found.clone());
        found
    }

    fn insert(&mut self, file: String, name: &str) -> Result<Expansion, String> {
        let found = self.sheets.get_mut(&file).and_then(|sheet| {
            let definition = sheet.definitions.get_mut(name)?;
            Some((&sheet.source, definition))
        });
        let Some((source, definition)) = found else {
            return Err(format!("mixin {name:?} is not defined in {file}"));
        };
        let body = &source[definition.body.clone()];
        if matches!(definition.state, State::Unchecked) {
            definition.state = check(body);
        }
        let State::Checked(semicolon) = definition.state else {
            return Err(format!("mixin {name:?} in {file} is malformed CSS"));
        };

        let len = body.len() + usize::from(semicolon.is_some());
        if self.expansions >= MAX_EXPANSIONS || self.bytes + len > MAX_BYTES {
            self.exceeded = true;
            return Err(limit());
        }
        self.expansions += 1;
        self.bytes += len;

        let mut text = String::with_capacity(len);
        let (statements, rest) = body.split_at(semicolon.unwrap_or(body.len()));
        text.push_str(statements);
        if semicolon.is_some() {
            text.push(';');
        }
        text.push_str(rest);
        Ok(Expansion {
            text,
            offset: definition.body.start,
            original: source.clone(),
            file,
        })
    }
}

impl Sheet {
    /// Finds the definitions at the root of `source`. The last one of a name wins.
    fn new(source: String) -> Self {
        let mut definitions = HashMap::new();
        let tokens = parse(&source);
        let mut values = Values(&tokens);
        while let Some((token, _)) = values.next() {
            if token.kind != Kind::At || token.name(&source) != "define-mixin" {
                continue;
            }
            let mut name = None;
            for (token, _) in values.by_ref() {
                match token.kind {
                    Kind::Name if name.is_none() => name = Some(token.name(&source).into_owned()),
                    Kind::Delim(b';') => break,
                    Kind::Block | Kind::Bad => {
                        let Some(name) = name else { break };
                        let definition = if token.kind == Kind::Block {
                            Definition {
                                body: token.end..token.stop - 1,
                                state: State::Unchecked,
                            }
                        } else {
                            Definition {
                                body: 0..0,
                                state: State::Malformed,
                            }
                        };
                        definitions.insert(name, definition);
                        break;
                    }
                    _ => {}
                }
            }
        }
        Self {
            source: source.into(),
            definitions,
        }
    }
}

fn limit() -> String {
    format!(
        "the stylesheet exceeds the limit of {MAX_EXPANSIONS} mixin expansions, or {MAX_BYTES} bytes \
         of mixin definitions"
    )
}

/// The name and URL in `@mixin name from url(...)`.
fn parse_call(call: &str) -> Result<(String, Option<String>), String> {
    let tokens = parse(call);
    if is_malformed(&tokens) {
        return Err(format!("malformed CSS in {call:?}"));
    }
    let mut name = None;
    let mut url = None;
    for (token, mut children) in Values(&tokens) {
        match token.kind {
            Kind::Name if name.is_none() => name = Some(token.name(call).into_owned()),
            Kind::Url => {
                let text = token.name(call);
                url = Some(text["url(".len()..text.len() - 1].trim().to_owned());
            }
            Kind::Function if token.name(call).eq_ignore_ascii_case("url") => {
                if let Some((quoted, _)) = children.find(|(token, _)| token.kind == Kind::Quoted) {
                    let text = quoted.name(call);
                    url = Some(text[1..text.len() - 1].to_owned());
                }
            }
            _ => {}
        }
    }
    let name = name.ok_or_else(|| format!("{call:?} needs the name of a mixin"))?;
    Ok((name, url))
}

/// Whether there is a broken string or URL, or a backslash that escapes nothing.
fn is_malformed(tokens: &[super::syntax::Token]) -> bool {
    tokens
        .iter()
        .any(|token| matches!(token.kind, Kind::Bad | Kind::TooDeep | Kind::Delim(b'\\')))
}

/// Checks a mixin body, and finds where it needs a semicolon to keep it apart from what follows the
/// call. That is straight after the last token: trimming space instead could cut an escape short.
fn check(body: &str) -> State {
    let tokens = parse(body);
    if is_malformed(&tokens) {
        return State::Malformed;
    }
    let values: Vec<_> = Values(&tokens).collect();
    let mut values = values.as_slice();
    // `<!--` and `-->` are not statements, and would stick to the next selector after a semicolon.
    loop {
        values = match values {
            [rest @ .., (dashes, _), (end, _)] if &body[dashes.start..end.end] == "-->" => rest,
            [rest @ .., (start, _), _, (dashes, _)] if &body[start.start..dashes.end] == "<!--" => {
                rest
            }
            _ => break,
        };
    }
    match values.last() {
        None => State::Checked(None),
        Some((token, _)) if matches!(token.kind, Kind::Block | Kind::Delim(b';')) => {
            State::Checked(None)
        }
        Some((token, _)) => State::Checked(Some(token.stop)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(source: &str) -> Mixins {
        let mut mixins = Mixins::default();
        mixins
            .sheets
            .insert("m.css".into(), Sheet::new(source.into()));
        mixins
    }

    fn expand(source: &str) -> Result<String, String> {
        let expansion = load(source).insert("m.css".into(), "m")?;
        Ok(expansion.text)
    }

    #[test]
    fn reads_the_name_and_url_of_a_call() {
        for (call, name, url) in [
            ("@mixin red", "red", None),
            (r"@mixin a\#b", "a#b", None),
            ("@mixin red from url(/lib/a.css)", "red", Some("/lib/a.css")),
            (
                "@mixin red from URL( \"/lib/a.css\" )",
                "red",
                Some("/lib/a.css"),
            ),
            (
                "@mixin red/* c */from url( ./a.css )",
                "red",
                Some("./a.css"),
            ),
            (r"@mixin red from url('a\'b.css')", "red", Some("a'b.css")),
        ] {
            let expected = (name.to_owned(), url.map(str::to_owned));
            assert_eq!(parse_call(call), Ok(expected), "{call}");
        }
        assert!(parse_call("@mixin").is_err());
        assert!(parse_call("@mixin red from url(a\"b)").is_err());
    }

    #[test]
    fn ends_the_last_declaration_of_a_body() {
        for (body, expected) in [
            ("", ""),
            ("/* c */", "/* c */"),
            ("x{y:z}", "x{y:z}"),
            ("color:red;", "color:red;"),
            ("color:red\n", "color:red;\n"),
            ("color:red/* c; */", "color:red;/* c; */"),
            ("a{b:c}/* c */", "a{b:c}/* c */"),
            ("a{b:c}-->", "a{b:c}-->"),
            ("a{b:c}<!--", "a{b:c}<!--"),
            ("color:red -->", "color:red; -->"),
            (
                "width:calc((1px + 2px)/* ) */ ) ",
                "width:calc((1px + 2px)/* ) */ ); ",
            ),
            ("width:var(--x)", "width:var(--x);"),
            ("content:'}'", "content:'}';"),
            (r"font:foo\ ", r"font:foo\ ;"),
            ("@mixin n", "@mixin n;"),
        ] {
            let source = format!("@define-mixin m{{{body}}}a{{}}");
            assert_eq!(expand(&source).as_deref(), Ok(expected), "{body}");
        }
    }

    #[test]
    fn refuses_only_the_malformed_definition() {
        for body in [
            " color: red;",
            " color: red; /* note",
            " color: red\\",
            " background: url(x.png}",
            " a{color:red}",
            " content: \"x\n;}",
            " width: calc(1px }",
        ] {
            let source = format!("@define-mixin n{{x:y}}@define-mixin m{{{body}");
            let mut mixins = load(&source);
            let error = mixins.insert("m.css".into(), "m").unwrap_err();
            assert!(error.contains("malformed"), "{body}: {error}");
            assert!(mixins.insert("m.css".into(), "n").is_ok(), "{body}");
        }
    }

    #[test]
    fn finds_the_last_definition_at_the_root() {
        let source =
            "}@define-mixin m{content:\"x\n;}\n@define-mixin m{a:b;}x{@define-mixin m{c:d;}}";
        assert_eq!(expand(source).as_deref(), Ok("a:b;"));
        assert!(expand("@media print{@define-mixin m{a:b}}").is_err());
    }

    #[test]
    fn keeps_same_named_mixins_apart_and_locates_their_bodies() {
        let mut mixins = load("/* é */@define-mixin m { a:b }");
        let source = "@define-mixin m{c:d;}";
        mixins
            .define("other.css", source, "@define-mixin m", 16..20)
            .unwrap();

        let first = mixins.insert("m.css".into(), "m").unwrap();
        assert_eq!(first.text, " a:b; ");
        assert!(first.original[first.offset..].starts_with(" a:b }"));
        let second = mixins.insert("other.css".into(), "m").unwrap();
        assert_eq!((second.text.as_str(), second.offset), ("c:d;", 16));
        assert_eq!(&*second.original, source);
    }

    #[test]
    fn refuses_every_call_past_a_limit() {
        let mut mixins = load("@define-mixin m{a:b;}");
        mixins.expansions = MAX_EXPANSIONS - 1;
        assert!(mixins.insert("m.css".into(), "m").is_ok());
        assert!(mixins.insert("m.css".into(), "m").is_err());
        assert!(mixins.exceeded);

        let mut mixins = load("@define-mixin m{a:b}");
        mixins.bytes = MAX_BYTES - 4;
        assert!(mixins.insert("m.css".into(), "m").is_ok());
        assert!(mixins.insert("m.css".into(), "m").is_err());
    }
}
