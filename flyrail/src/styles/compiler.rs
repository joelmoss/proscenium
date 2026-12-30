//! Walk component values in cascade order. Only imports and mixin calls switch input buffers.
use super::{
    Files, Origins, Style, Trace, facade, is_external, is_module,
    mixins::Mixins,
    print::{compact, unquote},
    scope::Scope,
    syntax::{Kind, Token, Values, parse},
};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};

type Exports = BTreeMap<String, Vec<String>>;
struct Compiler<'a> {
    files: &'a Files<'a>,
    stack: Vec<String>,
    composed: HashMap<String, Exports>,
    mixins: Mixins,
    css: String,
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
    fn exports(self, suffix: &str) -> Result<Exports, String> {
        let mut exports = Exports::new();
        for name in &self.scope.names {
            let mut classes = Vec::new();
            let mut pending = vec![Reference::Local(name.clone())];
            while let Some(reference) = pending.pop() {
                let value = match reference {
                    Reference::Literal(value) => value,
                    Reference::Local(local) => {
                        if !self.scope.names.contains(&local) {
                            return Err(format!("unknown composed class {local:?}"));
                        }
                        let scoped = format!("{local}_{suffix}");
                        if classes.contains(&scoped) {
                            continue;
                        }
                        if let Some(refs) = self.refs.get(&local) {
                            for item in refs.iter().rev() {
                                pending.push(match item {
                                    Reference::Local(s) => Reference::Local(s.clone()),
                                    Reference::Literal(s) => Reference::Literal(s.clone()),
                                });
                            }
                        }
                        scoped
                    }
                };
                if !classes.contains(&value) {
                    classes.push(value);
                }
            }
            exports.insert(name.clone(), classes);
        }
        Ok(exports)
    }
}

#[derive(Clone, Copy)]
struct Source<'a> {
    file: &'a str,
    original: &'a str,
    text: &'a str,
    offset: usize,
}

struct Statement<'a> {
    first: &'a Token,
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
            }
            let head = &text[first.start..stop];
            return Some(Statement {
                first,
                head: if property { head } else { head.trim_end() },
                block,
            });
        }
    })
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
        licenses: String::new(),
        origins: (trace == Trace::Origins).then(Origins::default),
        hash: (trace != Trace::Skip).then(Sha256::new),
        tracked: HashSet::new(),
    };
    let exports = compiler.file(file, source)?;
    let js = if is_module(file) {
        facade(&exports, &files.suffix(file))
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
            for part in [self.files.prefix, file, text] {
                hash.update((part.len() as u64).to_le_bytes());
                hash.update(part);
            }
        }
    }
    fn mark(&mut self, source: Source, at: usize) {
        if let Some(map) = &mut self.origins {
            map.mark(
                self.css.len(),
                &format!("/{}{}", self.files.prefix, source.file),
                source.original,
                source.offset + at,
            );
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
            original: text,
            offset: 0,
        };
        let suffix = is_module(file).then(|| self.files.suffix(file));
        let mut module = Module {
            scope: Scope::new(suffix.clone()),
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
            false,
            false,
            0,
        )?;
        self.stack.pop();
        if let Some(suffix) = suffix {
            module.exports(&suffix)
        } else {
            Ok(Exports::new())
        }
    }

    fn rules(
        &mut self,
        src: Source,
        values: Values,
        end: usize,
        module: &mut Module,
        global: bool,
        nested: bool,
        depth: usize,
    ) -> Result<(), String> {
        if depth > 100 {
            return Err("CSS nesting or mixin expansion exceeds 100 levels".into());
        }
        for item in statements(src.text, values, end) {
            let at = item.first.start;
            let name = (item.first.kind == Kind::At).then(|| item.first.name(src.text));
            match name.as_deref() {
                Some("define-mixin") if depth == 0 => continue,
                Some("mixin") if item.block.is_none() => {
                    let expansion = self.mixins.expand(self.files, src.file, item.head)?;
                    self.track(&expansion.file, &expansion.original);
                    let source = Source {
                        file: &expansion.file,
                        original: &expansion.original,
                        text: &expansion.text,
                        offset: expansion.offset,
                    };
                    let tokens = parse(source.text);
                    self.rules(
                        source,
                        Values(&tokens),
                        source.text.len(),
                        module,
                        global,
                        nested,
                        depth + 1,
                    )?;
                    continue;
                }
                Some(keyword) if keyword.eq_ignore_ascii_case("charset") => continue,
                Some(keyword) if keyword.eq_ignore_ascii_case("import") && depth == 0 => {
                    self.import(src, &item)?;
                    continue;
                }
                _ => {}
            }
            if let Some((block, children)) = item.block {
                let scope_rule = name
                    .as_deref()
                    .is_some_and(|key| key.eq_ignore_ascii_case("scope"));
                let (head, inner) = if name.is_some() && !scope_rule {
                    (module.scope.at_rule(item.head), global)
                } else {
                    if is_module(src.file)
                        && item.head.starts_with('.')
                        && src.text[block.end..block.stop - 1].contains("composes")
                    {
                        self.compose(src, &item, module)?;
                    }
                    module.scope.selector(item.head, global, nested)?
                };
                self.mark(src, at);
                self.css
                    .push_str(&compact(self.files, src.file, &head, true)?);
                self.css.push('{');
                self.rules(
                    src,
                    children,
                    block.stop - 1,
                    module,
                    inner,
                    nested || scope_rule || name.is_none(),
                    depth + 1,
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
                self.mark(src, at);
                self.css
                    .push_str(&compact(self.files, src.file, &text, false)?);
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
                    let names = exports
                        .get(&class)
                        .ok_or_else(|| format!("unknown composed class {class}"))?;
                    refs.extend(names.iter().cloned().map(Reference::Literal));
                } else if target.is_some() {
                    refs.push(Reference::Literal(class));
                } else {
                    refs.push(Reference::Local(class));
                }
            }
        }
        Ok(())
    }

    fn import(&mut self, src: Source, item: &Statement) -> Result<(), String> {
        let tokens = parse(item.head);
        let mut values = Values(&tokens);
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
        if is_external(&spec) {
            self.mark(src, item.first.start);
            self.css.push_str(item.head);
            self.css.push(';');
            return Ok(());
        }
        let file = self.files.resolve(src.file, &spec)?;
        let mut wrappers = 0;
        for (token, _) in values {
            let keyword = token.name(item.head);
            let arg = &item.head[token.start..token.stop];
            self.mark(src, item.first.start);
            wrappers += 1;
            if keyword.eq_ignore_ascii_case("layer")
                && matches!(token.kind, Kind::Function | Kind::Name)
            {
                self.css.push_str("@layer");
                if token.kind == Kind::Function {
                    self.css.push(' ');
                    self.css.push_str(&arg[6..arg.len() - 1]);
                }
                self.css.push('{');
            } else if keyword.eq_ignore_ascii_case("supports") && token.kind == Kind::Function {
                self.css.push_str("@supports ");
                self.css.push_str(&arg[8..]);
                self.css.push('{');
            } else {
                self.css.push_str("@media ");
                self.css.push_str(&item.head[token.start..]);
                self.css.push('{');
                break;
            }
        }
        self.file(&file, &self.files.read(&file)?)?;
        for _ in 0..wrappers {
            self.css.push('}');
        }
        Ok(())
    }
}
