//! Walk component values in cascade order. Only imports and mixin calls switch input buffers.
use super::{
    Files, Origins, Style, Trace, facade, is_external, is_module,
    mixins::Mixins,
    print::{Scratch, unquote},
    scope::Scope,
    syntax::{Kind, Token, Values, parse},
};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};

struct Exports {
    scope: Scope,
    composed: HashMap<String, Vec<String>>,
}
struct Compiler<'a> {
    files: &'a Files<'a>,
    stack: Vec<String>,
    composed: HashMap<String, Exports>,
    mixins: Mixins,
    css: String,
    scratch: Scratch,
    licenses: String,
    origins: Option<Origins>,
    hash: Option<Sha256>,
    tracked: HashSet<String>,
}

struct Module {
    scope: Scope,
    // Local references are resolved after all rules, including forward declarations.
    refs: HashMap<String, Vec<Reference>>,
}

enum Reference {
    Local(String),
    Literal(String),
}

impl Module {
    fn exports(self) -> Result<Exports, String> {
        let mut composed = HashMap::with_capacity(self.refs.len());
        let mut pending = Vec::new();
        for (name, refs) in &self.refs {
            let suffix = self.scope.suffix.as_deref().expect("module composition");
            let mut classes = vec![format!("{name}_{suffix}")];
            pending.extend(refs.iter().rev());
            while let Some(reference) = pending.pop() {
                let value = match reference {
                    Reference::Literal(value) => value.clone(),
                    Reference::Local(local) => {
                        if !self.scope.names.contains(local) {
                            return Err(format!("unknown composed class {local:?}"));
                        }
                        let scoped = format!("{local}_{suffix}");
                        if classes.contains(&scoped) {
                            continue;
                        }
                        if let Some(refs) = self.refs.get(local) {
                            pending.extend(refs.iter().rev());
                        }
                        scoped
                    }
                };
                if !classes.contains(&value) {
                    classes.push(value);
                }
            }
            composed.insert(name.clone(), classes);
        }
        Ok(Exports {
            scope: self.scope,
            composed,
        })
    }
}

#[derive(Clone, Copy)]
struct Source<'a> {
    file: &'a str,
    id: Option<usize>,
    text: &'a str,
    offset: usize,
}

struct Statement<'a> {
    first: &'a Token,
    tokens: &'a [Token],
    head: &'a str,
    block: Option<(&'a Token, Values<'a>)>,
}

fn statements<'a>(
    text: &'a str,
    mut values: Values<'a>,
    end: usize,
) -> impl Iterator<Item = Statement<'a>> {
    std::iter::from_fn(move || {
        loop {
            let first = values.0.first()?;
            if first.kind == Kind::Delim(b';') {
                values.next();
                continue;
            }
            let property = first.kind == Kind::Name
                && first.name(text).starts_with("--")
                && values.0.get(1).is_some_and(|t| t.kind == Kind::Delim(b':'));
            let mut stop = end;
            let mut block = None;
            let tokens = values.0;
            let mut length = 0;
            let mut last = first.start;
            for (token, children) in values.by_ref() {
                if token.kind == Kind::Delim(b';') {
                    stop = token.start;
                    break;
                }
                if token.kind == Kind::Block && !property {
                    stop = token.start;
                    block = Some((token, children));
                    break;
                }
                length += 1 + children.0.len();
                last = token.stop;
            }
            // Trim only trivia, never the space ending an escape or a non-ASCII identifier.
            if !property {
                stop = last;
            }
            return Some(Statement {
                first,
                tokens: &tokens[..length],
                head: &text[first.start..stop],
                block,
            });
        }
    })
}

/// Validate the final order, including joins across files. Only layer statements can precede
/// the first import and nothing can interrupt the imports. A value containing `@import` is not
/// a rule. Never hoist a late import: that would reverse the order of the cascade.
pub(crate) fn check_imports(css: &str) -> Result<(), String> {
    let Some(last) = css.rfind("@import") else {
        return Ok(());
    };
    fn check(
        css: &str,
        values: Values,
        end: usize,
        last: usize,
        mut closed: bool,
    ) -> Result<(), String> {
        let mut imported = false;
        for rule in statements(css, values, end) {
            if rule.first.start > last {
                break;
            }
            if let Some((block, children)) = rule.block {
                closed = true;
                if block.end <= last {
                    check(css, children, block.stop - 1, last, true)?;
                }
            } else if rule.first.kind == Kind::At && rule.first.name(css) == "import" {
                if closed {
                    let url = rule.tokens.get(1).map_or(rule.first.stop, |t| t.stop);
                    return Err(format!(
                        "browsers would ignore `{}`; external imports must lead the stylesheet, \
                         after any initial @layer statements",
                        &css[rule.first.start..url]
                    ));
                }
                imported = true;
            } else {
                closed |= imported
                    || rule.first.kind != Kind::At
                    || !rule.first.name(css).eq_ignore_ascii_case("layer");
            }
        }
        Ok(())
    }
    check(css, Values(&parse(css)), css.len(), last, false)
}

#[derive(Clone, Copy, Default)]
struct Context {
    global: bool,
    nested: bool,
    depth: usize,
}

pub(super) fn compile(
    files: &Files<'_>,
    file: &str,
    source: &str,
    trace: Trace,
) -> Result<(String, Style), String> {
    let mut compiler = Compiler {
        files,
        stack: Vec::new(),
        composed: HashMap::new(),
        mixins: Mixins::default(),
        css: String::with_capacity(source.len()),
        scratch: Scratch::default(),
        licenses: String::new(),
        origins: (trace == Trace::Origins).then(Origins::default),
        hash: (trace != Trace::Skip).then(Sha256::new),
        tracked: HashSet::new(),
    };
    let exports = compiler.file(file, source)?;
    check_imports(&compiler.css)?;
    let js = if let Some(suffix) = &exports.scope.suffix {
        facade(&exports.scope.names, &exports.composed, suffix)
    } else {
        "export {};\n".into()
    };
    let revision = compiler
        .hash
        .filter(|_| !compiler.css.is_empty())
        .map(|hash| hash.finalize().into());
    if !compiler.licenses.is_empty() {
        if let Some(map) = &mut compiler.origins {
            map.prepend(compiler.licenses.len());
        }
        compiler.css.insert_str(0, &compiler.licenses);
    }
    Ok((
        js,
        Style {
            css: compiler.css,
            revision,
            origins: compiler.origins,
        },
    ))
}

impl Compiler<'_> {
    fn track(&mut self, file: &str, text: &str) {
        if let Some(hash) = &mut self.hash
            && !self.tracked.contains(file)
        {
            self.tracked.insert(file.to_owned());
            for part in [file, text] {
                hash.update((part.len() as u64).to_le_bytes());
                hash.update(part);
            }
        }
    }
    fn register(&mut self, file: &str, text: &str) -> Option<usize> {
        self.origins
            .as_mut()
            .map(|map| map.register(file.to_owned(), text))
    }

    fn mark(&mut self, source: Source, at: usize) {
        if let (Some(map), Some(id)) = (&mut self.origins, source.id) {
            map.mark(self.css.len(), id, source.offset + at);
        }
    }
    fn file(&mut self, file: &str, text: &str) -> Result<Exports, String> {
        if self.stack.len() >= 100 || self.stack.iter().any(|p| p == file) {
            return Err(format!("circular or too deep CSS import: {file}"));
        }
        self.stack.push(file.to_owned());
        self.track(file, text);
        let tokens = parse(text);
        if let Some(token) = tokens.iter().find(|t| {
            matches!(
                t.kind,
                Kind::Bad | Kind::TooDeep | Kind::Delim(b'}' | b']' | b')')
            )
        }) {
            return Err(format!("{file}: malformed CSS at byte {}", token.start));
        }
        let mut rest = text.trim_start();
        while let Some(comment) = rest.strip_prefix("/*") {
            let Some((content, tail)) = comment.split_once("*/") else {
                return Err(format!("{file}: unclosed comment"));
            };
            if content.starts_with('!') {
                self.licenses.push_str(&rest[..content.len() + 4]);
                self.licenses.push('\n');
            }
            rest = tail.trim_start();
        }
        let source = Source {
            file,
            text,
            id: self.register(file, text),
            offset: 0,
        };
        let suffix = if is_module(file) {
            Some(self.files.suffix(file)?)
        } else {
            None
        };
        let mut module = Module {
            scope: Scope::new(suffix),
            refs: HashMap::new(),
        };
        if text.contains("@define-mixin") {
            for item in statements(text, Values(&tokens), text.len()) {
                if item.first.kind == Kind::At
                    && item.first.name(text) == "define-mixin"
                    && let Some((block, _)) = item.block
                {
                    self.mixins
                        .define(file, text, item.head, block.end..block.stop - 1)?;
                }
            }
        }
        self.rules(
            source,
            Values(&tokens),
            text.len(),
            &mut module,
            Context::default(),
        )?;
        self.stack.pop();
        module.exports()
    }

    /// Only rewritten CSS needs a second tokenization.
    fn emit(&mut self, src: Source, item: &Statement, text: &str) -> Result<(), String> {
        let start = item.first.start;
        self.mark(src, start);
        let rewritten;
        let (text, tokens) = if text == item.head {
            (&src.text[..start + text.len()], item.tokens)
        } else {
            rewritten = parse(text);
            (text, rewritten.as_slice())
        };
        self.scratch
            .compact(&mut self.css, src.file, text, tokens, item.block.is_some())
    }

    fn rules(
        &mut self,
        src: Source,
        values: Values,
        end: usize,
        module: &mut Module,
        context: Context,
    ) -> Result<(), String> {
        let Context {
            global,
            nested,
            depth,
        } = context;
        if depth > 100 {
            return Err("CSS nesting or mixin expansion exceeds 100 levels".into());
        }
        for item in statements(src.text, values, end) {
            let at = item.first.start;
            if item.tokens.is_empty() {
                return Err(format!("{}: missing selector at byte {at}", src.file));
            }
            let name = (item.first.kind == Kind::At).then(|| item.first.name(src.text));
            match name.as_deref() {
                Some("define-mixin") if depth == 0 => continue,
                Some("mixin") if item.block.is_none() => {
                    let expansion = self.mixins.expand(self.files, src.file, item.head)?;
                    self.track(&expansion.file, &expansion.original);
                    let source = Source {
                        file: &expansion.file,
                        id: self.register(&expansion.file, &expansion.original),
                        text: &expansion.text,
                        offset: expansion.offset,
                    };
                    let tokens = parse(source.text);
                    self.rules(
                        source,
                        Values(&tokens),
                        source.text.len(),
                        module,
                        Context {
                            depth: depth + 1,
                            ..context
                        },
                    )?;
                    continue;
                }
                Some(keyword) if keyword.eq_ignore_ascii_case("charset") => continue,
                Some(keyword) if keyword.eq_ignore_ascii_case("import") => {
                    self.import(src, &item, depth)?;
                    continue;
                }
                _ => {}
            }
            if let Some((block, children)) = item.block {
                let scope_rule = name
                    .as_deref()
                    .is_some_and(|key| key.eq_ignore_ascii_case("scope"));
                let rewritten;
                let plain_pseudo = matches!(item.tokens, [amp, colon, pseudo]
                    if amp.kind == Kind::Delim(b'&') && colon.kind == Kind::Delim(b':')
                    && pseudo.kind == Kind::Name && !pseudo.name(src.text).eq_ignore_ascii_case("local")
                    && !pseudo.name(src.text).eq_ignore_ascii_case("global"));
                let (head, inner) = if !module.scope.scoped() || plain_pseudo {
                    (item.head, global)
                } else if name.is_some() && !scope_rule {
                    rewritten = module.scope.at_rule(item.head);
                    (rewritten.as_str(), global)
                } else {
                    if is_module(src.file)
                        && item.head.starts_with('.')
                        && src.text[block.end..block.stop - 1].contains("composes")
                    {
                        self.compose(src, &item, module)?;
                    }
                    if let [dot, class] = item.tokens
                        && dot.kind == Kind::Delim(b'.')
                        && class.kind == Kind::Name
                        && dot.end == class.start
                        && !global
                    {
                        self.mark(src, at);
                        self.css.push('.');
                        module.scope.write(&mut self.css, &class.name(src.text));
                        ("", global)
                    } else {
                        let (selector, inner) = module.scope.selector(item.head, global, nested)?;
                        rewritten = selector;
                        (rewritten.as_str(), inner)
                    }
                };
                if !head.is_empty() {
                    self.emit(src, &item, head)?;
                }
                self.css.push('{');
                self.rules(
                    src,
                    children,
                    block.stop - 1,
                    module,
                    Context {
                        global: inner,
                        nested: nested || scope_rule || name.is_none(),
                        depth: depth + 1,
                    },
                )?;
                if self.css.ends_with(';') {
                    self.css.pop();
                }
                self.css.push('}');
            } else {
                if item
                    .head
                    .split_once(':')
                    .is_some_and(|(key, _)| key.trim() == "composes")
                    && is_module(src.file)
                {
                    continue;
                }
                if name.is_none() && (!item.head.contains(':') || depth == 0) {
                    return Err(format!("{}: expected a CSS rule at byte {at}", src.file));
                }
                let text = module.scope.declaration(item.head);
                self.emit(src, &item, &text)?;
                self.css.push(';');
            }
        }
        Ok(())
    }

    fn compose(
        &mut self,
        src: Source,
        item: &Statement,
        module: &mut Module,
    ) -> Result<(), String> {
        let (block, children) = item.block.unwrap();
        for declaration in statements(src.text, children, block.stop - 1) {
            let Some((key, value)) = declaration.head.split_once(':') else {
                continue;
            };
            if key.trim() != "composes" {
                continue;
            }
            let selector = parse(item.head);
            if selector.len() != 2 || selector[1].kind != Kind::Name {
                return Err("composes needs a single local class".into());
            }
            let local = selector[1].name(item.head).into_owned();
            let refs = module.refs.entry(local).or_default();
            let tokens = parse(value);
            let from = tokens
                .iter()
                .position(|t| t.kind == Kind::Name && t.name(value) == "from");
            let target = from.map(|i| value[tokens[i].end..].trim());
            let dep = if let Some(spec) = target
                && spec != "global"
            {
                let file = self.files.resolve(src.file, &unquote(spec)?)?;
                if !self.composed.contains_key(&file) {
                    let exports = self.file(&file, &self.files.read(&file)?)?;
                    self.composed.insert(file.clone(), exports);
                }
                self.composed.get(&file)
            } else {
                None
            };
            for token in &tokens[..from.unwrap_or(tokens.len())] {
                if token.kind != Kind::Name {
                    return Err("invalid composed class".into());
                }
                let class = token.name(value).into_owned();
                if let Some(exports) = dep {
                    if let Some(names) = exports.composed.get(&class) {
                        refs.extend(names.iter().cloned().map(Reference::Literal));
                    } else if let Some(suffix) = &exports.scope.suffix
                        && exports.scope.names.contains(&class)
                    {
                        refs.push(Reference::Literal(format!("{class}_{suffix}")));
                    } else {
                        return Err(format!("unknown composed class {class}"));
                    }
                } else if target.is_some() {
                    refs.push(Reference::Literal(class));
                } else {
                    refs.push(Reference::Local(class));
                }
            }
        }
        Ok(())
    }

    fn import(&mut self, src: Source, item: &Statement, depth: usize) -> Result<(), String> {
        let tokens = parse(item.head);
        let mut values = Values(&tokens).peekable();
        values.next();
        let (url, _) = values.next().ok_or("missing CSS import path")?;
        let spec = match url.kind {
            Kind::Quoted => unquote(&item.head[url.start..url.end])?,
            Kind::Url => unquote(&item.head[url.start..url.stop])?,
            Kind::Function if url.name(item.head).eq_ignore_ascii_case("url") => {
                unquote(item.head[url.end..url.stop - 1].trim())?
            }
            _ => return Err("invalid CSS import URL".into()),
        };
        // `unbundle:` is an instruction for the resolver, not a scheme.
        let has_origin = is_external(&spec) && !spec.starts_with("unbundle:");
        if has_origin || self.files.resolver.external(&spec) {
            // The CSS is served from another path, so the browser would look in the wrong place.
            if !has_origin && !spec.starts_with('/') {
                return Err(format!(
                    "{}: external must use a root URL: {spec}",
                    src.file
                ));
            }
            self.mark(src, item.first.start);
            // `check_imports` looks for the plain keyword, so do not keep its case or escapes.
            self.css.push_str("@import");
            self.css.push_str(&item.head[tokens[0].end..]);
            self.css.push(';');
            return Ok(());
        }
        if depth > 0 {
            return Err(format!(
                "{}: `{}` is not at the top level",
                src.file, item.head
            ));
        }
        let file = self.files.resolve(src.file, &spec)?;
        // A failed condition must not establish a layer's position in the cascade.
        let layer = values.next_if(|(token, _)| {
            matches!(token.kind, Kind::Function | Kind::Name)
                && token.name(item.head).eq_ignore_ascii_case("layer")
        });
        let mut wrappers = 0;
        if let Some((token, _)) = values.next_if(|(token, _)| {
            token.kind == Kind::Function && token.name(item.head).eq_ignore_ascii_case("supports")
        }) {
            self.mark(src, item.first.start);
            self.css.push_str("@supports ");
            self.css.push_str(&item.head[token.end - 1..token.stop]);
            self.css.push('{');
            wrappers += 1;
        }
        if let Some((token, _)) = values.next() {
            self.mark(src, item.first.start);
            self.css.push_str("@media ");
            self.css.push_str(&item.head[token.start..]);
            self.css.push('{');
            wrappers += 1;
        }
        if let Some((token, _)) = layer {
            self.mark(src, item.first.start);
            self.css.push_str("@layer");
            if token.kind == Kind::Function {
                self.css.push(' ');
                self.css.push_str(&item.head[token.end..token.stop - 1]);
            }
            self.css.push('{');
            wrappers += 1;
        }
        self.file(&file, &self.files.read(&file)?)?;
        for _ in 0..wrappers {
            self.css.push('}');
        }
        Ok(())
    }
}
