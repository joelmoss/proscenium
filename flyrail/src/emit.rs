// Trial only. Tokens borrow the input. The parser annotates identifier roles, so the printer
// never has to infer a declaration from the spelling of a word or parse JavaScript again.
use crate::lexer::{Names, matches_key};
use crate::linker::{Binding as Export, Class, Records, Sites, Unit, letter};
use crate::sourcemap::RENAMED;
use std::borrow::Cow;
#[cfg(feature = "rails")]
use std::collections::HashMap;
use std::collections::HashSet;
use std::fmt::Write;
mod environment;
mod names;
mod optimize;
mod syntax;
#[cfg(all(test, feature = "rails"))]
mod tests;
pub(crate) use environment::Environment;
use names::Bindings;

#[derive(Clone, Copy, PartialEq)]
pub enum Role {
    Plain,
    Reference,
    Binding,
    Lexical,
    Class,
    Var,
    Fixed,
    Import,
}

#[derive(Clone, Copy)]
pub enum Helper {
    Jsx,
    Jsxs,
    Fragment,
    JsxDev,
    CreateElement,
}

/// How to compile the JSX of one module.
pub struct Jsx {
    /// The package that provides the runtime.
    pub source: Cow<'static, str>,
    /// A comment in the module names the source, so no config file can change it.
    #[cfg(feature = "rails")]
    pub pragma: bool,
    /// Call `jsxDEV`, which reports where each element is written.
    pub dev: bool,
    /// The file name to report.
    pub file: String,
}

impl Jsx {
    pub(crate) fn requests(&self, [runtime, create]: [bool; 2]) -> [Option<String>; 2] {
        let name = if self.dev {
            "jsx-dev-runtime"
        } else {
            "jsx-runtime"
        };
        [
            runtime.then(|| format!("{}/{name}", self.source)),
            create.then(|| self.source.to_string()),
        ]
    }
}

pub static REACT: Jsx = Jsx {
    source: Cow::Borrowed("react"),
    #[cfg(feature = "rails")]
    pragma: false,
    dev: false,
    file: String::new(),
};

#[cfg(feature = "rails")]
pub(crate) enum Request<'a> {
    Literal(&'a str),
    Pattern(&'a str, &'a str),
}

pub enum Text<'a> {
    Source(&'a str),
    Boolean(bool),
    // Original and compact spellings. Borrow the pair so rewrites don't widen every token.
    Rewrite(&'static [&'static str; 2]),
    Equality {
        original: &'a str,
        strict: bool,
        equal: bool,
    },
    Integer(u32),
    Default,
    NamedInitializer {
        name: &'a str,
        compact: bool,
    },
    Generated(&'a str),
    Quoted(Cow<'a, str>),
    #[cfg(feature = "rails")]
    Dispatch(String),
    Runtime(Helper),
    Layout(&'a str),
}

// The trivia immediately precedes the original offset, even after moving a JSX key.
// Keep the text itself directly accessible for the resolver's repeated reads.
struct Token<'a> {
    text: Text<'a>,
    gap_len: u32,
    offset: u32,
    // After resolution local identifiers carry a binding ID. Module patches keep the use scope.
    scope: u32,
    role: Role,
    flags: u16,
}

const SHORTHAND: u16 = 1;
const INITIALIZER: u16 = 2;
const SEMICOLON: u16 = 4;
const OMIT: u16 = 8;
const CHECK_GAP: u16 = 16;
const MODULE: u16 = 32;
const WRITE: u16 = 64;
const INFERRED: u16 = 128;
const DECLARATION: u16 = 256;
const JOIN: u16 = 512;
const RETURN_UNDEFINED: u16 = 1024;
const SPECIFIER: u16 = 2048;
const TEMPLATE_CONST: u16 = 4096;
const TEMPLATE_IMPORT: u16 = 8192;
const ENV_TARGET: u16 = 16384;
const GROUP: u16 = 32768;
const COMPUTED: &str = "computed dynamic import needs a known module URL";
// What follows an operand that only decides a condition.
const TESTS: [&str; 11] = [
    "?", "&&", "===", "!==", "==", "!=", "<", ">", "<=", ">=", "in",
];
const NODE_PATHS: &str = "FLYRAIL002: __dirname and __filename do not exist in browser ES modules. Use import.meta.url or write the path as a string";
// In the order of `Helper`. The runtime module exports all of them except the last, which its
// package exports.
const HELPERS: [&str; 5] = ["jsx", "jsxs", "Fragment", "jsxDEV", "createElement"];
const RUNTIME: [&str; 5] = [
    "*jsx*",
    "*jsxs*",
    "*Fragment*",
    "*jsxDEV*",
    "*createElement*",
];
const CREATE_ELEMENT: usize = Helper::CreateElement as usize;

#[derive(Clone, Copy)]
enum Alias {
    Original,
    Short(char),
    Generated,
}

struct Scope {
    parent: usize,
    head: u32,        // One-based slot index. Zero ends the chain.
    declarations: u8, // Saturates above the small scope limit.
    blocked: u64,     // Original single letters in this subtree.
    letters: u64,     // Visible single letters at module patch sites.
    inherits: bool,   // An independent function can restart the alphabet.
    function: bool,
    body: bool,
}

impl Token<'_> {
    fn binding_scope(&self, scopes: &[Scope]) -> usize {
        let mut target = self.scope as usize;
        if self.role == Role::Var {
            while !scopes[target].function {
                target = scopes[target].parent;
            }
        }
        target
    }

    fn slot(&self) -> usize {
        if self.role == Role::Plain || self.flags & MODULE != 0 {
            0
        } else {
            self.scope as usize
        }
    }
}

// Limit the allocation kept between files, not the size of a file we can transform.
const MAX_RETAINED_BYTES: usize = 128 * 1024;

#[derive(Default)]
pub struct TokenBuffer<'a>(Vec<Token<'a>>);

pub struct Plan<'a> {
    pub link: Option<Box<Records>>,
    pub native: bool,
    /// The module may call `import()`, so its initializers matter to `native_module`.
    pub dynamic: bool,
    // Source offsets stay valid when lowering a JSX key moves its tokens. These are the bindings
    // whose initializer is an unsupported specifier, or can be the value of another reference.
    initializers: Vec<(u32, Option<u32>)>,
    // References that a computed import() can use as its specifier.
    operands: Vec<u32>,
    pub jsx: &'a Jsx,
    // The quoted URLs of the runtime module and its package.
    runtime: [Cow<'static, str>; 2],
    passes: optimize::Passes,
    locals: Vec<optimize::Local>,
    guards: Vec<optimize::Guard>,
    repeats: Vec<std::ops::Range<usize>>,
    replacements: Vec<u8>,
    source: &'a str,
    tokens: Vec<Token<'a>>,
    scopes: Vec<Scope>,
    current: usize,
    helpers: [Cow<'static, str>; 5],
    aliases: [Alias; 5],
    uses: [u32; 5],
    direct_eval: bool,
    // Native export syntax fixes only module bindings. Catch parameters and hoisted
    // vars, in contrast, can need the same spelling in two different scopes.
    exports: HashSet<&'a str>,
    catch_names: HashSet<&'a str>,
    pub bindings: usize,
    pub references: usize,
}

impl<'a> Plan<'a> {
    pub fn new(source: &'a str, buffer: TokenBuffer<'a>) -> Result<Self, String> {
        // Every token offset and gap length is bounded by the input's byte length.
        if source.len() > u32::MAX as usize {
            return Err("module exceeds the 32-bit source map range".into());
        }
        let TokenBuffer(mut tokens) = buffer;
        tokens.reserve_exact(source.len() / 4);
        Ok(Self {
            link: None,
            native: false,
            dynamic: false,
            initializers: Vec::new(),
            operands: Vec::new(),
            jsx: &REACT,
            runtime: ["\"react/jsx-runtime\"", "\"react\""].map(Cow::Borrowed),
            passes: optimize::Passes::standalone(),
            locals: Vec::new(),
            guards: Vec::new(),
            repeats: Vec::new(),
            replacements: Vec::new(),
            source,
            tokens,
            scopes: vec![Scope {
                parent: 0,
                head: 0,
                declarations: 0,
                blocked: 0,
                inherits: false,
                letters: 0,
                function: true,
                body: false,
            }],
            current: 0,
            helpers: ["$jsx", "$jsxs", "$fragment", "$jsxDEV", "$createElement"].map(Cow::Borrowed),
            aliases: [Alias::Generated; 5],
            uses: [0; 5],
            direct_eval: false,
            exports: HashSet::new(),
            catch_names: HashSet::new(),
            bindings: 0,
            references: 0,
        })
    }

    pub fn removable(&mut self, start: usize) {
        self.link
            .as_mut()
            .unwrap()
            .removable
            .push(start..self.tokens.len());
    }

    // A single declaration can mix unused values with observable initializers.
    // Give each declarator a complete statement without changing its scope.
    pub fn split_declaration(&mut self, comma: usize, keyword: &'a str) {
        self.terminate_before(comma);
        if self.passes.declarations {
            self.tokens[comma].flags |= DECLARATION | JOIN;
        }
        self.tokens[comma].text = Text::Generated(match keyword {
            "const" => "const ",
            "let" => "let ",
            "var" => "var ",
            _ => unreachable!(),
        });
    }

    pub fn erase_from(&mut self, start: usize) {
        for token in &mut self.tokens[start..] {
            token.flags |= OMIT;
        }
    }

    pub fn anonymous_default(&mut self, at: usize, function: bool) {
        let link = self.link.as_mut().unwrap();
        link.exports.insert("default".into(), Export::Default);
        link.anonymous_function = function;
        self.push(Text::Default, "", at);
    }

    // `class C` has two bindings. Rename the mutable outer one as `let $a`,
    // but keep `class C` inside the expression for static fields and methods.
    pub fn class_expression(&mut self, name: &'a str, at: usize) {
        let keyword = self.tokens.len() - 2;
        self.tokens[keyword].text = Text::Source("let");
        self.generated("=class", at);
        self.push(Text::Source(name), "", at);
        self.role(Role::Class);
        self.tokens.last_mut().unwrap().flags |= CHECK_GAP;
    }

    pub fn anonymous_class(&mut self, at: usize) {
        self.anonymous_default(at, false);
        let last = self.tokens.len() - 1;
        self.tokens.swap(last - 1, last);
    }

    // The requests that JSX adds: the runtime module, and the package for `createElement`.
    fn implicit_requests(&self) -> [Option<String>; 2] {
        self.jsx.requests([
            self.uses[..CREATE_ELEMENT].iter().any(|&n| n != 0),
            self.uses[CREATE_ELEMENT] != 0,
        ])
    }

    pub fn linked(mut self, maps: bool) -> Result<Unit, String> {
        if self.direct_eval {
            return Err("direct eval can access unrewritten import names".into());
        }
        self.fold_guards();
        let implicit = self.implicit_requests();
        let records = self.link.as_mut().unwrap();
        if implicit.iter().any(Option::is_some) {
            let first = records.requests.len();
            records.requests.extend(implicit.into_iter().flatten());
            records.runtime = Some(first);
            for (i, name) in HELPERS.iter().enumerate() {
                if self.uses[i] != 0 {
                    let last = records.requests.len() - 1;
                    let dep = if i == CREATE_ELEMENT { last } else { first };
                    let import = Export::Named(dep, name.to_string());
                    records.imports.insert(RUNTIME[i].into(), import);
                }
            }
        }
        let mut locations = Vec::new();
        let mut sites = Sites::default();
        let mut classes = std::mem::take(&mut records.classes);
        let body = self.render(
            true,
            maps.then_some(&mut locations),
            &mut sites,
            &mut classes,
        );
        let mut records = *self.link.take().unwrap();
        records.classes = classes;
        records.removable = Vec::new();
        Ok(Unit {
            sites,
            records,
            body,
            locations,
        })
    }

    // Mark the literal, not its position in the input: lowering a JSX key can move it.
    pub(crate) fn specifier(&mut self, raw: &'a str) {
        let token = self
            .tokens
            .iter_mut()
            .rev()
            .find(|t| {
                matches!(t.text, Text::Source(s) if s.len() == raw.len() + 2 &&
                s.as_ptr().wrapping_add(1) == raw.as_ptr())
            })
            .expect("module source literal");
        token.flags |= SPECIFIER;
    }

    // Static specifiers live in Records. Only literal import() operands remain in a linked body.
    pub(crate) fn resolve_lazy(
        &mut self,
        mut resolve: impl FnMut(&str) -> Result<String, String>,
    ) -> Result<(), String> {
        for token in &mut self.tokens {
            if token.flags & SPECIFIER != 0
                && let Text::Source(s) = token.text
            {
                let path = crate::lexer::cook(&s[1..s.len() - 1])?;
                token.text = Text::Quoted(Cow::Owned(resolve(&path)?));
            }
        }
        Ok(())
    }

    // Only a whole, single-interpolation template is bounded. A concatenation or a second
    // substitution would require another matching rule. Keep the expression itself untouched.
    fn template(&self, start: usize) -> Option<(&'a str, &'a str, usize)> {
        let Text::Source(head) = self.tokens.get(start)?.text else {
            return None;
        };
        let prefix = head.strip_prefix('`')?.strip_suffix("${")?;
        for (index, t) in self.tokens.iter().enumerate().skip(start + 1) {
            if let Text::Source(s) = t.text {
                if let Some(tail) = s.strip_prefix('}').and_then(|s| s.strip_suffix('`')) {
                    return Some((prefix, tail, index + 1));
                }
                if s.starts_with('`') || s.ends_with("${") {
                    return None;
                }
            }
        }
        None
    }

    // Whether one whole template names files (true) or a URL for the browser (false). Without
    // a prefix its interpolation decides.
    fn names_files(&self, start: usize, end: usize) -> Option<bool> {
        let (prefix, suffix, stop) = self.template(start)?;
        (stop == end && !prefix.is_empty()).then(|| !browser_url(prefix, suffix))
    }

    // Remember what a variable holds, in case an import() uses it as the specifier.
    pub(crate) fn specifier_initializer(&mut self, start: usize, constant: bool) {
        let end = self.len();
        let binding = self.tokens[start - 2].offset;
        match self.names_files(start, end) {
            Some(true) if constant => self.tokens[start - 2].flags |= TEMPLATE_CONST,
            Some(true) => self.initializers.push((binding, None)),
            Some(false) => {}
            None => {
                let mut references = Vec::new();
                if self.runtime_specifier(start, end, &mut references) {
                    self.initializers
                        .extend(references.into_iter().map(|at| (binding, Some(at))));
                } else {
                    self.initializers.push((binding, None));
                }
            }
        }
    }

    // The browser resolves a URL that only exists at run time. A specifier written here that
    // needs the compiler must match a rule, or it would break once the files have versioned URLs.
    pub(crate) fn dynamic_specifier(&mut self, start: usize, end: usize) -> Result<(), String> {
        let variable = end == start + 1 && self.tokens[start].role == Role::Reference;
        let files = self.names_files(start, end);
        if variable || files == Some(true) {
            self.tokens[start - 2].flags |= TEMPLATE_IMPORT;
            return Ok(());
        }
        if files == Some(false) {
            return Ok(());
        }
        let mut references = std::mem::take(&mut self.operands);
        let supported = self.runtime_specifier(start, end, &mut references);
        self.operands = references;
        if supported {
            Ok(())
        } else {
            Err(COMPUTED.into())
        }
    }

    fn source_at(&self, at: usize) -> &'a str {
        match self.tokens[at].text {
            Text::Source(s) | Text::Equality { original: s, .. } => s,
            Text::Rewrite([original, _]) => original,
            _ => "",
        }
    }

    // The position after the group or template that encloses `at` by `depth` levels.
    fn close(&self, at: usize, mut depth: usize) -> usize {
        for i in at..self.len() {
            let s = self.source_at(i);
            if matches!(s, "(" | "[" | "{") || (s.starts_with('`') && s.ends_with("${")) {
                depth += 1;
            } else if matches!(s, ")" | "]" | "}") || (s.starts_with('}') && s.ends_with('`')) {
                depth -= 1;
                if depth == 0 {
                    return i + 1;
                }
            }
        }
        self.len()
    }

    // Find the strings and variables that can start the value of this expression. Conditions,
    // call arguments, property names and the rest of a concatenation do not. False means that
    // a string needs the compiler to resolve it.
    fn runtime_specifier(&self, start: usize, end: usize, references: &mut Vec<u32>) -> bool {
        // A path relative to import.meta.url breaks like a relative specifier.
        let relative_to_module =
            (start + 1..end).any(|i| self.source_at(i - 1) == "import" && self.source_at(i) == ".");
        if relative_to_module
            && (start..end).any(|i| {
                (i == start || self.source_at(i - 1) != "+")
                    && written(self.source_at(i))
                        .is_some_and(|s| !s.starts_with('/') && !browser_url(s, ""))
            })
        {
            return false;
        }
        let mut leading = true;
        let mut i = start;
        while i < end {
            let s = self.source_at(i);
            let head = s.starts_with('`') && s.ends_with("${");
            match s {
                "(" | "[" if leading => {}
                "`${" | "await" | "new" if leading => {}
                "{" if leading => leading = false,
                "(" | "[" | "{" => {
                    i = self.close(i, 0);
                    continue;
                }
                "?" | ":" | "||" | "&&" | "??" | "," | "=>" => leading = true,
                _ if head || (s.starts_with('}') && s.ends_with("${")) => {
                    if leading && written(s).is_none_or(|s| !browser_url(s, "")) {
                        return false;
                    }
                    i = self.close(i, usize::from(!head));
                    leading = false;
                    continue;
                }
                _ => {
                    let next = if i + 1 < end {
                        self.source_at(i + 1)
                    } else {
                        ""
                    };
                    let tested = TESTS.contains(&next) || next == "instanceof";
                    let key = next == ":" && i > start && self.source_at(i - 1) == ",";
                    if leading && !tested && !key {
                        if written(s).is_some_and(|s| !browser_url(s, "")) {
                            return false;
                        }
                        if self.tokens[i].role == Role::Reference
                            && !matches!(next, "." | "?." | "(" | "[" | "=>")
                            && !next.starts_with('`')
                        {
                            references.push(self.tokens[i].offset);
                        }
                    }
                    leading = false;
                }
            }
            i += 1;
        }
        true
    }

    // Bindings that can hold a specifier only the compiler can resolve, by binding ID.
    #[cfg(feature = "rails")]
    fn unsupported_bindings(&self) -> HashSet<usize> {
        let mut unsupported: HashSet<usize> = self
            .tokens
            .iter()
            .filter(|t| t.flags & TEMPLATE_CONST != 0 && t.slot() != 0)
            .map(|t| t.slot())
            .collect();
        if self.initializers.is_empty() {
            return unsupported;
        }
        let slots: HashMap<u32, usize> = self
            .tokens
            .iter()
            .filter(|t| t.slot() != 0)
            .map(|t| (t.offset, t.slot()))
            .collect();
        // One variable can be initialized from another, in any order.
        loop {
            let before = unsupported.len();
            for (binding, value) in &self.initializers {
                let holds = value.is_none_or(|at| {
                    slots
                        .get(&at)
                        .is_some_and(|slot| unsupported.contains(slot))
                });
                if holds && let Some(&slot) = slots.get(binding) {
                    unsupported.insert(slot);
                }
            }
            if unsupported.len() == before {
                return unsupported;
            }
        }
    }

    #[cfg(feature = "rails")]
    pub(crate) fn native_module(
        mut self,
        mut resolve: impl FnMut(Request<'_>) -> Result<String, String>,
        locations: Option<&mut Vec<[usize; 2]>>,
    ) -> Result<String, String> {
        self.fold_guards();
        for (i, request) in self.implicit_requests().into_iter().enumerate() {
            if let Some(request) = request {
                let url = resolve(Request::Literal(&request))?;
                self.runtime[i] = serde_json::to_string(&url).unwrap().into();
            }
        }
        let unsupported = if self.dynamic {
            self.unsupported_bindings()
        } else {
            HashSet::new()
        };
        for i in 0..self.tokens.len() {
            let t = &self.tokens[i];
            if t.flags & SPECIFIER != 0
                && let Text::Source(s) = t.text
            {
                let path = crate::lexer::cook(&s[1..s.len() - 1])?;
                self.tokens[i].text = Text::Quoted(Cow::Owned(resolve(Request::Literal(&path))?));
            } else if t.flags & TEMPLATE_IMPORT != 0 {
                let argument = &self.tokens[i + 2];
                let start = if argument.role == Role::Reference {
                    let slot = argument.slot();
                    if !unsupported.contains(&slot) {
                        continue;
                    }
                    let binding = self
                        .tokens
                        .iter()
                        .position(|t| t.flags & TEMPLATE_CONST != 0 && t.slot() == slot)
                        .ok_or(COMPUTED)?;
                    binding + 2
                } else {
                    i + 2
                };
                let (prefix, suffix, _) = self.template(start).ok_or(COMPUTED)?;
                self.tokens[i].text = Text::Dispatch(resolve(Request::Pattern(prefix, suffix))?);
            } else if t.role == Role::Reference
                && unsupported.contains(&t.slot())
                && self.operands.contains(&t.offset)
            {
                return Err(COMPUTED.into());
            }
        }
        Ok(self.render(true, locations, &mut Sites::default(), &mut []))
    }

    pub fn into_buffer(mut self) -> TokenBuffer<'a> {
        if self.tokens.capacity() > MAX_RETAINED_BYTES / size_of::<Token>() {
            return TokenBuffer::default();
        }
        self.tokens.clear();
        TokenBuffer(self.tokens)
    }

    pub fn len(&self) -> usize {
        self.tokens.len()
    }

    pub fn enter(&mut self, function: bool) -> Result<(), String> {
        if self.scopes.len() > u32::MAX as usize {
            return Err("module exceeds the 32-bit scope range".into());
        }
        let parent = self.current;
        self.current = self.scopes.len();
        self.scopes.push(Scope {
            parent,
            head: 0,
            declarations: 0,
            blocked: 0,
            inherits: !function,
            letters: 0,
            function,
            body: false,
        });
        Ok(())
    }

    pub fn function_body(&mut self) {
        self.scopes[self.current].body = true;
    }

    pub fn leave(&mut self) {
        self.current = self.scopes[self.current].parent;
    }

    pub fn push(&mut self, text: Text<'a>, gap: &str, offset: usize) {
        self.tokens.push(Token {
            text,
            gap_len: gap.len() as u32,
            offset: offset as u32,
            scope: self.current as u32,
            role: Role::Plain,
            flags: 0,
        });
    }

    pub fn generated(&mut self, text: &'a str, offset: usize) {
        self.push(Text::Generated(text), "", offset);
    }

    pub fn replace(&mut self, at: usize, text: Text<'a>) {
        self.tokens[at].text = text;
    }

    // Before the arrow, its parameters still look like reads. Keep the spelling even if
    // we discover the binding later. Parentheses do not prevent function name inference.
    pub fn keep_inferred_name(&mut self, mut start: usize) {
        while start > 0 && matches!(self.tokens[start - 1].text, Text::Source("(")) {
            start -= 1;
        }
        if start >= 2
            && matches!(
                self.tokens[start - 1].text,
                Text::Source("=" | "&&=" | "||=" | "??=")
            )
            && self.tokens[start - 2].role != Role::Plain
        {
            self.tokens[start - 2].flags |= INFERRED;
        }
    }

    // A renamed declarator would give its anonymous function or class the
    // generated name. Use a property with the original name for inference.
    pub fn named_initializer(&mut self, start: usize) {
        let binding = &mut self.tokens[start - 2];
        if binding.flags & INFERRED != 0
            && binding.binding_scope(&self.scopes) == 1
            && let Text::Source(name) = binding.text
        {
            binding.flags &= !INFERRED;
            let offset = binding.offset as usize;
            let compact = self.passes.fold && name != "__proto__" && !name.contains('\\');
            self.tokens[start - 1].text = Text::NamedInitializer { name, compact };
            self.generated(if compact { "}." } else { "})." }, offset);
            self.generated(name, offset);
        }
    }

    pub fn write_target(&mut self, start: usize) {
        for i in start..self.tokens.len() {
            if self.tokens[i].role != Role::Reference {
                continue;
            }
            // Calls in computed property names and default values are reads.
            let next = self.tokens[i + 1..]
                .iter()
                .find(|t| !matches!(t.text, Text::Source(")")));
            if !next.is_some_and(|t| {
                matches!(t.text, Text::Source(s)
                if matches!(s, "(" | "?.") || s.starts_with('`'))
            }) {
                self.tokens[i].flags |= WRITE;
            }
        }
    }

    pub(crate) fn preserve_export(&mut self, name: &'a str) {
        if self.link.is_none() {
            self.exports.insert(name);
        }
    }

    pub(crate) fn preserve_catch(&mut self, name: &'a str) {
        self.catch_names.insert(name);
    }

    pub fn move_key(&mut self, key: std::ops::Range<usize>) {
        self.move_locals(&key);
        self.tokens[key.start..].rotate_left(key.len());
    }

    pub fn reference_at(&mut self, index: usize) {
        self.tokens[index].role = Role::Reference;
    }

    pub fn role(&mut self, role: Role) {
        self.tokens.last_mut().unwrap().role = role;
    }

    // Keep the original tokens for readable output. The first surviving token may
    // now meet a keyword, as in `return(value)` or `async(value) => value`.
    pub fn omit_parentheses(&mut self, open: usize) {
        self.tokens[open].flags |= OMIT;
        self.tokens[open + 1].flags |= CHECK_GAP;
        self.tokens.last_mut().unwrap().flags |= OMIT;
    }

    pub fn finish_group(&mut self, open: usize, jsx: bool, single: bool) {
        // After `return` and a line break the group starts a separate statement.
        if open == 0 || self.tokens[open - 1].flags & SEMICOLON != 0 {
            return;
        }
        match self.tokens[open - 1].text {
            Text::Source("return" | "throw") => self.omit_parentheses(open),
            // A lowered JSX element starts with a runtime call, never an object
            // literal or a block. A sequence still needs its parentheses.
            Text::Source("=>" | "=" | "?" | ":") if jsx => self.omit_parentheses(open),
            // The parser has seen a complete assignment expression and a closing delimiter.
            // Preserve the NoIn grammar of for headers and any inner sequence expression.
            Text::Source("=" | "?" | "(" | "[" | ",")
                if self.passes.parentheses
                    && single
                    && !self.tokens[open + 1..]
                        .iter()
                        .any(|t| matches!(t.text, Text::Source("in" | ","))) =>
            {
                self.omit_parentheses(open);
            }
            _ => {}
        }
    }

    pub fn omit_semicolon(&mut self) {
        self.tokens.last_mut().unwrap().flags |= OMIT;
    }

    // Only the parser knows which line breaks separate statements or class fields.
    pub fn implicit_semicolon(&mut self) {
        self.terminate_before(self.tokens.len());
    }

    // Grouping parentheses and layout disappear in compact output. The separator belongs
    // to the preceding declarator, even if the next one is removed by the linker.
    fn terminate_before(&mut self, end: usize) {
        if let Some(token) = self.tokens[..end]
            .iter_mut()
            .rev()
            .find(|t| t.flags & OMIT == 0 && !matches!(t.text, Text::Layout(_)))
        {
            token.flags |= SEMICOLON;
        }
    }

    pub fn shorthand(&mut self) {
        let last = self.tokens.last_mut().unwrap();
        last.role = Role::Reference;
        last.flags |= SHORTHAND;
    }

    // Default initializers and computed property keys are reads, never binding sites.
    pub fn initializer(&mut self, start: usize) {
        for token in &mut self.tokens[start..] {
            token.flags |= INITIALIZER;
        }
    }

    pub fn pattern(&mut self, start: usize, role: Role) {
        for token in &mut self.tokens[start..] {
            if token.scope as usize == self.current
                && token.role == Role::Reference
                && token.flags & INITIALIZER == 0
            {
                token.role = role;
            }
        }
    }

    // Cover grammar: only the arrow tells us the preceding expressions were parameters.
    // Adopt any nested scopes in their defaults too, without re-reading those expressions.
    pub fn parameters(&mut self, start: usize) {
        let parent = self.scopes[self.current].parent;
        for token in &mut self.tokens[start..] {
            let scope = token.scope as usize;
            if scope == parent {
                token.scope = self.current as u32;
            } else if self.scopes[scope].parent == parent && scope != self.current {
                self.scopes[scope].parent = self.current;
            }
        }
        self.pattern(start, Role::Binding);
    }

    // Public names, named functions, and all names in an eval-using file stay intact.
    // Resolve to binding IDs first so pruning and renaming share the same lookup.
    pub fn resolve(&mut self, identifiers: &mut Names<'a>) -> Result<(), String> {
        phase!(bindings);
        let mut taken = 0;
        for t in &mut self.tokens {
            if let Text::Runtime(h) = t.text {
                self.uses[h as usize] += 1;
            }
            let Text::Source(mut name) = t.text else {
                continue;
            };
            // A plain token can also be a string, which has different escapes.
            if t.role != Role::Plain {
                name = identifiers.get(name);
                if name.len() == 1 {
                    let bit = letter(name.as_bytes()[0]);
                    taken |= bit;
                    // A new local must not capture a free read or collide with a fixed
                    // declaration or hoisted var. Unrelated subtrees can still use this letter.
                    let mut scope = t.scope as usize;
                    while scope != 0 && self.scopes[scope].blocked & bit == 0 {
                        self.scopes[scope].blocked |= bit;
                        scope = self.scopes[scope].parent;
                    }
                }
                if t.role != Role::Reference {
                    let target = t.binding_scope(&self.scopes);
                    if target == 1
                        && let Some(link) = &mut self.link
                    {
                        t.flags |= MODULE;
                        t.text = Text::Source(name);
                        // Destructuring defaults can infer the local's original name.
                        link.isolated |= t.flags & INFERRED != 0;
                        if t.role == Role::Fixed {
                            link.functions.push(name.to_owned());
                        }
                    }
                    let scope = &mut self.scopes[target];
                    scope.declarations = scope.declarations.saturating_add(1);
                    if name.len() == 1 && t.flags & MODULE == 0 {
                        scope.letters |= letter(name.as_bytes()[0]);
                    }
                }
            }
            if name == "eval" && t.role == Role::Reference {
                self.direct_eval = true;
            }
        }
        let mut helpers = 0;
        if self.link.is_none() && self.uses.iter().any(|&n| n != 0) {
            let mut available = names::ALPHABET
                .iter()
                .copied()
                .filter(|&b| taken & letter(b) == 0);
            for (i, name) in self.helpers.iter_mut().enumerate() {
                if self.uses[i] == 0 {
                    continue;
                }
                while self.source.contains(name.as_ref()) || identifiers.contains(name) {
                    name.to_mut().push('$');
                }
                if self.direct_eval {
                    continue;
                }
                // ` as t` costs five bytes. Don't spend them, or reserve a letter across
                // the module, if the original import is shorter and cannot capture a name.
                let export = HELPERS[i];
                if self.uses[i] <= 5 / (export.len() - 1) as u32
                    && !self.source.contains(export)
                    && !identifiers.contains(export)
                {
                    self.aliases[i] = Alias::Original;
                } else if let Some(byte) = available.next() {
                    self.aliases[i] = Alias::Short(char::from(byte));
                    helpers |= letter(byte);
                }
            }
        }
        let mut names = Bindings::new(&self.scopes);
        for t in &mut self.tokens {
            if matches!(t.role, Role::Plain | Role::Reference) {
                continue;
            }
            let Text::Source(name) = t.text else { continue };
            let name = identifiers.get(name);
            let target = t.binding_scope(&self.scopes);
            // A body var with a parameter's name starts with its value. Keep their spellings
            // together without making other body vars visible inside parameter defaults.
            let scope = &self.scopes[target];
            if scope.body
                && matches!(
                    names.get(&self.scopes, scope.parent, name),
                    Some((Role::Binding, _))
                )
            {
                if t.role == Role::Var {
                    continue;
                }
                if matches!(t.role, Role::Lexical | Role::Class) {
                    return Err(format!(
                        "binding conflicts with parameter {name} at byte {}",
                        t.offset
                    ));
                }
            }
            let slot = if let Some((role, id)) = names.get(&self.scopes, target, name) {
                if matches!(role, Role::Lexical | Role::Class)
                    || matches!(t.role, Role::Lexical | Role::Class)
                    || (role == Role::Binding && t.role == Role::Binding)
                {
                    return Err(format!("duplicate binding {name} at byte {}", t.offset));
                }
                if t.role == Role::Fixed || t.flags & INFERRED != 0 {
                    names.keep(id);
                }
                id
            } else {
                let eligible = !self.direct_eval
                    && t.flags & (MODULE | INFERRED) == 0
                    && !matches!(t.role, Role::Fixed | Role::Class | Role::Import)
                    && name.len() > 1
                    && !(target == 1 && self.exports.contains(name))
                    && !self.catch_names.contains(name);
                self.bindings += 1;
                names.insert(&mut self.scopes, target, name, t.role, eligible)
            };
            if t.role != Role::Var && t.flags & MODULE == 0 {
                names.bind(t, slot);
            }
        }
        for (index, t) in self.tokens.iter_mut().enumerate() {
            // Most declarations already have their binding ID. A var can also
            // refer to a parameter or a catch binding at its initialization site.
            if !matches!(t.role, Role::Reference | Role::Var) {
                continue;
            }
            let Text::Source(name) = t.text else { continue };
            let name = identifiers.get(name);
            let mut scope = t.scope as usize;
            while scope > 0 {
                if let Some((role, slot)) = names.get(&self.scopes, scope, name) {
                    // A var crosses blocks but cannot cross a lexical declaration of the
                    // same name. A class static block is its own var boundary.
                    if t.role == Role::Var && matches!(role, Role::Lexical | Role::Class) {
                        return Err(format!("conflicting var {name} at byte {}", t.offset));
                    }
                    if let Some(link) = &mut self.link {
                        if scope == 1 {
                            t.flags |= MODULE;
                            t.text = Text::Source(name);
                            link.isolated |= t.flags & INFERRED != 0 && role != Role::Import;
                            if role == Role::Class
                                && t.flags & WRITE != 0
                                && let Some(class) =
                                    link.classes.iter_mut().find(|c| c.name == name)
                            {
                                class.written = true;
                            }
                            if role != Role::Import {
                                t.flags &= !WRITE;
                            }
                        } else if t.flags & MODULE != 0 {
                            // A var initializer can target a shadowing catch parameter.
                            link.isolated = true;
                        }
                    }
                    if t.flags & MODULE == 0 {
                        // An assignment can infer a name from a binding in an outer scope.
                        // Only that binding must keep its name, not unrelated shadows.
                        if t.flags & INFERRED != 0 {
                            names.keep(slot);
                        }
                        if names.eligible(slot) {
                            let mut inner = t.scope as usize;
                            while inner != scope {
                                self.scopes[inner].inherits = true;
                                inner = self.scopes[inner].parent;
                            }
                        }
                        // Within the function body itself, a later statement cannot bypass
                        // the declaration. This isn't true of a switch clause or a closure.
                        if role == Role::Lexical
                            && t.scope as usize == scope
                            && self.scopes[scope].body
                            && t.flags & (WRITE | SHORTHAND | OMIT) == 0
                        {
                            names.direct_read(slot, index);
                        }
                        names.bind(t, slot);
                    }
                    if t.role == Role::Reference {
                        self.references += 1;
                    }
                    break;
                }
                scope = self.scopes[scope].parent;
            }
            if scope == 0 {
                if self.native || self.link.is_some() {
                    let advice = match name {
                        "require" | "module" | "exports" => Some(crate::linker::COMMONJS),
                        "__dirname" | "__filename" => Some(NODE_PATHS),
                        _ => None,
                    };
                    if let Some(advice) = advice {
                        return Err(format!("{advice}: free {name} at byte {}", t.offset));
                    }
                }
                t.scope = 0; // Free read: reserve even a single letter across the bundle.
            }
        }
        phase!(bindings, RESOLVE);
        self.fold_repeats(&mut names);
        if !self.locals.is_empty() {
            self.prune_locals(&mut names);
        }
        phase!(bindings, LOCAL_PRUNE);
        self.replacements = names.allocate(&mut self.scopes, helpers);
        phase!(bindings, LOCAL_NAMES);
        Ok(())
    }

    fn shadow(&self, token: &Token<'_>) -> u64 {
        self.scopes[token.scope as usize].letters
    }

    fn helper(&self, out: &mut String, index: usize, compact: bool) {
        match self.aliases[index] {
            Alias::Original if compact => out.push_str(HELPERS[index]),
            Alias::Short(alias) if compact => out.push(alias),
            _ => out.push_str(&self.helpers[index]),
        }
    }

    // Locations are generated byte -> original byte pairs for this experiment, not a v3 map.
    pub fn print(&self, compact: bool, mut locations: Option<&mut Vec<[usize; 2]>>) -> String {
        let out = self.render(
            compact,
            locations.as_deref_mut(),
            &mut Sites::default(),
            &mut [],
        );
        for point in locations.into_iter().flatten() {
            point[1] &= !RENAMED;
        }
        out
    }

    // Original offsets of renamed identifiers carry the RENAMED flag for the map writer.
    fn render(
        &self,
        compact: bool,
        mut locations: Option<&mut Vec<[usize; 2]>>,
        sites: &mut Sites,
        classes: &mut [Class],
    ) -> String {
        let mut out = String::with_capacity(self.source.len() + 128);
        for (group, url) in [0..CREATE_ELEMENT, CREATE_ELEMENT..HELPERS.len()]
            .into_iter()
            .zip(&self.runtime)
        {
            if self.link.is_some() || self.uses[group.clone()].iter().all(|&n| n == 0) {
                continue;
            }
            out.push_str(if compact { "import{" } else { "import {" });
            for i in group.filter(|&i| self.uses[i] != 0) {
                if !out.ends_with('{') {
                    out.push_str(if compact { "," } else { ", " });
                }
                out.push_str(HELPERS[i]);
                if !compact || !matches!(self.aliases[i], Alias::Original) {
                    out.push_str(" as ");
                    self.helper(&mut out, i, compact);
                }
            }
            out.push_str(if compact { "}from" } else { "} from " });
            out.push_str(url);
            out.push_str(if compact { ";" } else { ";\n" });
        }
        let mut boundaries = self
            .link
            .iter()
            .flat_map(|link| &link.removable)
            .flat_map(|range| [range.start, range.end]);
        let mut next = boundaries.next().unwrap_or(usize::MAX);
        let mut start = true;
        let mut bodies = classes
            .iter_mut()
            .flat_map(|c| [&mut c.body.start, &mut c.body.end])
            .peekable();
        for (i, t) in self.tokens.iter().enumerate() {
            while bodies.peek().is_some_and(|at| **at == i) {
                *bodies.next().unwrap() = out.len();
            }
            while i == next {
                sites.boundary(out.len(), start);
                start = !start;
                next = boundaries.next().unwrap_or(usize::MAX);
            }
            if let Text::Layout(indent) = t.text {
                if !compact {
                    if out.ends_with(' ') {
                        out.pop();
                    }
                    out.push('\n');
                    out.push_str(indent);
                }
                continue;
            }
            if compact && t.flags & OMIT != 0 {
                continue;
            }
            // Resolution distinguishes the global value from a parameter, import or
            // hoisted local. A concise arrow or rewritten branch still needs its value.
            if compact
                && t.flags & RETURN_UNDEFINED != 0
                && t.scope == 0
                && self.tokens[i - 1].flags & OMIT == 0
                && matches!(self.tokens[i - 1].text, Text::Source("return"))
            {
                if t.flags & SEMICOLON != 0 {
                    out.push(';');
                }
                continue;
            }
            let offset = t.offset as usize;
            let gap = if t.gap_len == 0 {
                ""
            } else {
                &self.source[offset - t.gap_len as usize..offset]
            };
            // `return<X/>` had a delimiter that `return$jsx(...)` would lose.
            if matches!(t.text, Text::Runtime(_))
                && gap.is_empty()
                && out.as_bytes().last().is_some_and(|&c| separate(c, b'$'))
            {
                out.push(' ');
            }
            if !compact {
                out.push_str(gap);
            } else if (!gap.is_empty() || t.flags & CHECK_GAP != 0) && !out.is_empty() {
                let next = match &t.text {
                    Text::Runtime(_) => b'$',
                    Text::Boolean(_) => b'!',
                    Text::Equality { .. } => b'=',
                    Text::Rewrite([_, replacement]) => replacement.as_bytes()[0],
                    Text::Integer(_) => b'0',
                    Text::Default => b'c',
                    Text::NamedInitializer { .. } => b'=',
                    Text::Source(s) | Text::Generated(s) => {
                        s.as_bytes().first().copied().unwrap_or(b' ')
                    }
                    Text::Quoted(_) => b'"',
                    #[cfg(feature = "rails")]
                    Text::Dispatch(_) => b'(',
                    Text::Layout(_) => unreachable!(),
                };
                let mut last = *out.as_bytes().last().unwrap();
                // Only an escaped identifier is longer than its final brace: in
                // `\u{61} in x` that brace is part of a word.
                if last == b'}' && matches!(self.tokens[i - 1].text, Text::Source(s) if s.len() > 1)
                {
                    last = b'a';
                }
                if separate(last, next) {
                    out.push(' ');
                }
            }
            // V8 rejects `<!--` in modules even when it means three operators. The input
            // may have no gap at all, or compact mode may have just removed the last one.
            if matches!(t.text, Text::Source("--")) && out.ends_with("<!") {
                out.push(' ');
            }
            if let Some(map) = &mut locations {
                // A shorthand key keeps its name. Its value gets a second position below.
                let renamed = compact
                    && matches!(t.text, Text::Source(_))
                    && t.flags & SHORTHAND == 0
                    && (t.flags & MODULE != 0 || self.replacements[t.slot()] != 0);
                map.push([out.len(), if renamed { offset | RENAMED } else { offset }]);
            }
            if t.flags & DECLARATION != 0 {
                let width = match t.text {
                    Text::Source(s) => s.len(),
                    Text::Generated(s) => s.trim_end().len(),
                    _ => unreachable!(),
                };
                sites
                    .declarations
                    .push((out.len(), width, t.flags & JOIN != 0));
            }
            match &t.text {
                Text::Source(s) => {
                    let replacement = self.replacements[t.slot()];
                    if compact && (replacement != 0 || t.flags & MODULE != 0) {
                        if t.flags & SHORTHAND != 0 {
                            // A colon after a plain __proto__ would set the prototype.
                            if matches_key(s, "__proto__") == Ok(true) {
                                out.push_str("[\"__proto__\"]:");
                            } else {
                                out.push_str(s);
                                out.push(':');
                            }
                            if let Some(map) = &mut locations {
                                map.push([out.len(), offset | RENAMED]);
                            }
                        }
                        if t.flags & MODULE != 0 {
                            if t.flags & WRITE != 0 {
                                // Keep import assignment a runtime TypeError, including
                                // updates and destructuring, without mutating its owner.
                                out.push_str("({get v(){return ");
                                sites.put(&mut out, s, self.shadow(t));
                                out.push_str("}}).v");
                            } else {
                                sites.put(&mut out, s, self.shadow(t));
                            }
                        } else {
                            out.push(char::from(replacement));
                        }
                    } else {
                        if self.link.is_some()
                            && t.role != Role::Plain
                            && (t.scope == 0 || (t.role != Role::Reference && s.len() > 1))
                        {
                            sites.reserved.push((out.len(), s.len()));
                        }
                        out.push_str(s);
                    }
                }
                Text::Default => {
                    let function = self.link.as_ref().unwrap().anonymous_function;
                    out.push_str(if function { " " } else { "const " });
                    sites.put(&mut out, "*default*", self.shadow(t));
                    if !function {
                        out.push_str("={default:");
                    }
                }
                Text::NamedInitializer { name, compact } => {
                    if *compact {
                        out.push_str("={");
                        out.push_str(name);
                        out.push(':');
                    } else {
                        out.push_str("=({[\"");
                        out.push_str(name);
                        out.push_str("\"]:");
                    }
                }
                Text::Integer(value) => write!(out, "{value}").unwrap(),
                Text::Rewrite([original, replacement]) => {
                    out.push_str(if compact { replacement } else { original })
                }
                Text::Equality {
                    original,
                    strict,
                    equal,
                } => {
                    if compact {
                        out.push_str(if *equal { "==" } else { "!=" });
                        if *strict {
                            out.push('=');
                        }
                    } else {
                        out.push_str(original);
                    }
                }
                Text::Boolean(value) => out.push_str(match (compact, value) {
                    (true, true) => "!0",
                    (true, false) => "!1",
                    (false, true) => "true",
                    (false, false) => "false",
                }),
                Text::Generated(s) => {
                    if compact {
                        out.push_str(match *s {
                            ", {" => ",{",
                            "children: [" => "children:[",
                            "const " | "let " | "var " => s,
                            _ => s.trim_end(),
                        });
                    } else {
                        out.push_str(s);
                    }
                }
                #[cfg(feature = "rails")]
                Text::Dispatch(s) => out.push_str(s),
                Text::Quoted(s) => {
                    if s.contains(['"', '\\', '\n', '\r', '\t']) || s.chars().any(char::is_control)
                    {
                        out.push_str(&serde_json::to_string(s).unwrap());
                    } else {
                        out.push('"');
                        out.push_str(s);
                        out.push('"');
                    }
                }
                Text::Runtime(h) if self.link.is_some() => {
                    sites.put(&mut out, RUNTIME[*h as usize], self.shadow(t))
                }
                Text::Runtime(h) => self.helper(&mut out, *h as usize, compact),
                Text::Layout(_) => unreachable!(),
            }
            if compact && t.flags & SEMICOLON != 0 {
                out.push(';');
            }
        }
        if next == self.tokens.len() {
            sites.boundary(out.len(), false);
        }
        out
    }
}

// The contents of a string, or of a template up to its first interpolation.
fn written(token: &str) -> Option<&str> {
    if let Some(s) = token.strip_prefix('`') {
        return s.strip_suffix("${").or_else(|| s.strip_suffix('`'));
    }
    let quote = token.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
    token.strip_prefix(quote)?.strip_suffix(quote)
}

// Whether the browser can load a URL that starts and ends like this. Rails serves `.rjs` routes
// from the root. Any other path names a file, and an empty start says nothing.
fn browser_url(start: &str, end: &str) -> bool {
    let Ok(start) = crate::lexer::cook(start) else {
        return false;
    };
    let rjs = |s: &str| s.split(['?', '#']).next().unwrap().ends_with(".rjs");
    start.is_empty()
        || ["//", "http:", "https:", "data:", "blob:"]
            .iter()
            .any(|scheme| {
                start
                    .get(..scheme.len())
                    .is_some_and(|s| s.eq_ignore_ascii_case(scheme))
            })
        || (start.starts_with('/') && (rjs(&start) || (!start.contains(['?', '#']) && rjs(end))))
}

fn separate(a: u8, b: u8) -> bool {
    let word = |c: u8| !c.is_ascii() || c.is_ascii_alphanumeric() || matches!(c, b'_' | b'$');
    // Without the gap in `/x/ instanceof RegExp`, the keyword becomes regexp flags.
    // An escaped key must not join its modifier: `get \u0061` is a getter, not `geta`.
    // Keep a separator between a word and an opening brace, including anonymous class
    // headers. Class source can be observed by implicit coercion to a string.
    ((word(a) || a == b'/') && word(b))
        || (word(a) && matches!(b, b'{' | b'\\'))
        || (a.is_ascii_digit() && b == b'.')
        || matches!(
            (a, b),
            (b'+', b'+') | (b'-', b'-') | (b'/', b'/' | b'*') | (b'?', b'?')
        )
}
