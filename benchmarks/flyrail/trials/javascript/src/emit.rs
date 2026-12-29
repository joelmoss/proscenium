// Trial only. Tokens borrow the input. The parser annotates identifier roles, so the printer
// never has to infer a declaration from the spelling of a word or parse JavaScript again.
use crate::lexer::{Names, matches_key};
use crate::linker::{Binding as Export, Class, Records, Sites, Unit, letter};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fmt::Write;
mod optimize;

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
}

pub enum Text<'a> {
    Source(&'a str),
    Boolean(bool),
    Integer(u32),
    Default,
    NamedInitializer { name: &'a str, compact: bool },
    Generated(&'a str),
    Quoted(Cow<'a, str>),
    Runtime(Helper),
    Layout(&'a str),
}

// The trivia immediately precedes the original offset, even after moving a JSX key.
// Keep the text itself directly accessible for the resolver's repeated reads.
struct Token<'a> {
    text: Text<'a>,
    gap_len: u32,
    offset: u32,
    scope: u32,
    role: Role,
    flags: u8,
    replacement: u8, // Single ASCII letter, or zero to keep the spelling.
}

const SHORTHAND: u8 = 1;
const INITIALIZER: u8 = 2;
const SEMICOLON: u8 = 4;
const OMIT: u8 = 8;
const CHECK_GAP: u8 = 16;
const MODULE: u8 = 32;
const WRITE: u8 = 64;
const INFERRED: u8 = 128;
const RUNTIME: [&str; 3] = ["*jsx*", "*jsxs*", "*Fragment*"];

struct Scope {
    parent: usize,
    head: u32,        // One-based slot index. Zero ends the chain.
    declarations: u8, // Saturates above the small scope limit.
    short_names: u8,  // Upper bound on letters needed, excluding fixed names.
    letters: u64,     // Actual one-character bindings after local renaming.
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

    // Siblings share letters. Reserve an ancestor's range even for declarations
    // after a closure or a var hoisted from another block.
    fn short_name(&self, scopes: &[Scope], target: usize, letters: &[u8]) -> u8 {
        let mut index = self.replacement as usize - 1;
        let mut parent = scopes[target].parent;
        while parent != 0 && index < letters.len() {
            index += scopes[parent].short_names as usize;
            parent = scopes[parent].parent;
        }
        letters.get(index).copied().unwrap_or(0)
    }
}

struct Binding<'a> {
    name: &'a str,
    next: u32,
    value: (Role, u8),
}

// Small scopes share an array of linked slots. Bound the walk by sending wider
// scopes to a shared hash table from the start, before assigning any short names.
struct Bindings<'a> {
    slots: Vec<Binding<'a>>,
    wide: HashMap<(usize, &'a str), (Role, u8)>,
}

impl<'a> Bindings<'a> {
    const LIMIT: u8 = 8;

    fn new(scopes: &[Scope]) -> Self {
        let mut small = 0;
        let mut wide = 0;
        for scope in scopes {
            if scope.declarations > Self::LIMIT {
                wide += scope.declarations as usize;
            } else {
                small += scope.declarations as usize;
            }
        }
        Self {
            slots: Vec::with_capacity(small),
            wide: HashMap::with_capacity(wide),
        }
    }

    fn get(&self, scopes: &[Scope], index: usize, name: &'a str) -> Option<(Role, u8)> {
        let scope = &scopes[index];
        if scope.declarations > Self::LIMIT {
            return self.wide.get(&(index, name)).copied();
        }
        let mut head = scope.head;
        while head != 0 {
            let slot = &self.slots[head as usize - 1];
            if slot.name == name {
                return Some(slot.value);
            }
            head = slot.next;
        }
        None
    }

    fn insert(&mut self, scopes: &mut [Scope], index: usize, name: &'a str, value: (Role, u8)) {
        let scope = &mut scopes[index];
        if scope.declarations > Self::LIMIT {
            self.wide.insert((index, name), value);
        } else {
            self.slots.push(Binding {
                name,
                next: scope.head,
                value,
            });
            // Every binding consumes at least one byte of the 32-bit source.
            scope.head = self.slots.len() as u32;
        }
    }
}

// Limit the allocation kept between files, not the size of a file we can transform.
const MAX_RETAINED_BYTES: usize = 128 * 1024;

#[derive(Default)]
pub struct TokenBuffer<'a>(Vec<Token<'a>>);

pub struct Plan<'a> {
    pub link: Option<Box<Records>>,
    passes: optimize::Passes,
    locals: Vec<optimize::Local>,
    source: &'a str,
    tokens: Vec<Token<'a>>,
    scopes: Vec<Scope>,
    current: usize,
    helpers: [Cow<'static, str>; 3],
    aliases: [Option<char>; 3],
    used: [bool; 3],
    direct_eval: bool,
    preserved: HashSet<&'a str>,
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
            passes: Default::default(),
            locals: Vec::new(),
            source,
            tokens,
            scopes: vec![Scope {
                parent: 0,
                head: 0,
                declarations: 0,
                short_names: 0,
                letters: 0,
                function: true,
                body: false,
            }],
            current: 0,
            helpers: ["$jsx", "$jsxs", "$fragment"].map(Cow::Borrowed),
            aliases: [None; 3],
            used: [false; 3],
            direct_eval: false,
            preserved: HashSet::new(),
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

    pub fn linked(mut self) -> Result<Unit, String> {
        if self.direct_eval {
            return Err("direct eval can access unrewritten import names".into());
        }
        let records = self.link.as_mut().unwrap();
        if self.used.contains(&true) {
            let dep = records.requests.len();
            records.requests.push("react/jsx-runtime".into());
            records.runtime = Some(dep);
            for (i, name) in ["jsx", "jsxs", "Fragment"].iter().enumerate() {
                if self.used[i] {
                    let import = Export::Named(dep, name.to_string());
                    records.imports.insert(RUNTIME[i].into(), import);
                }
            }
        }
        let mut locations = Vec::new();
        let mut sites = Sites::default();
        let mut classes = std::mem::take(&mut records.classes);
        let body = self.render(true, Some(&mut locations), &mut sites, &mut classes);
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
            short_names: 0,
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
            replacement: 0,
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
            && let Text::Source(name) = self.tokens[start - 2].text
        {
            self.preserved.insert(name);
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

    pub fn preserve(&mut self, name: &'a str) {
        self.preserved.insert(name);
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

    pub fn finish_group(&mut self, open: usize, jsx: bool) {
        // After `return` and a line break the group starts a separate statement.
        if open == 0 || self.tokens[open - 1].flags & SEMICOLON != 0 {
            return;
        }
        match self.tokens[open - 1].text {
            Text::Source("return" | "throw") => self.omit_parentheses(open),
            // A lowered JSX element starts with a runtime call, never an object
            // literal or a block. A sequence still needs its parentheses.
            Text::Source("=>" | "=" | "?" | ":") if jsx => self.omit_parentheses(open),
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
    // Exclude original single letters and runtime helpers from every scope's alphabet.
    pub fn resolve(&mut self, identifiers: &mut Names<'a>) -> Result<(), String> {
        if identifiers.escaped() {
            let preserved = std::mem::take(&mut self.preserved);
            self.preserved = preserved.into_iter().map(|n| identifiers.get(n)).collect();
        }
        if self.link.is_some() {
            // A top-level var declared inside catch may initialize the catch
            // parameter instead. Keep both spellings together in that case.
            for token in &self.tokens {
                if token.role == Role::Var
                    && token.scope != 1
                    && token.binding_scope(&self.scopes) == 1
                    && let Text::Source(name) = token.text
                {
                    self.preserved.insert(identifiers.get(name));
                }
            }
        }
        let mut taken = [false; 128];
        for t in &mut self.tokens {
            if let Text::Runtime(h) = t.text {
                self.used[h as usize] = true;
            }
            let Text::Source(mut name) = t.text else {
                continue;
            };
            // A plain token can also be a string, which has different escapes.
            if t.role != Role::Plain {
                name = identifiers.get(name);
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
                    if t.flags & MODULE == 0
                        && !matches!(t.role, Role::Fixed | Role::Class | Role::Import)
                        && name.len() > 1
                        && !self.preserved.contains(name)
                    {
                        scope.short_names = scope.short_names.saturating_add(1);
                        // One-based local slot until we know every enclosing scope's size.
                        t.replacement = scope.short_names;
                    }
                }
            }
            if name.len() == 1 {
                taken[name.as_bytes()[0] as usize] = true;
            }
            if name == "eval" && t.role == Role::Reference {
                self.direct_eval = true;
            }
        }
        // Most frequent ASCII letters first across the public JS and JSX fixtures.
        // The earliest slots are shared by the most scopes.
        const ALPHABET: &[u8] = b"teroasncildupmfyhgbvCxkwSBNjEqDPTLIARMHGOFzKUJQVWXYZ";
        let mut available = ALPHABET.iter().copied().filter(|&b| !taken[b as usize]);
        for (i, name) in self.helpers.iter_mut().enumerate() {
            if !self.used[i] {
                continue;
            }
            while self.source.contains(name.as_ref()) || identifiers.contains(name) {
                name.to_mut().push('$');
            }
            if !self.direct_eval {
                self.aliases[i] = available.next().map(char::from);
            }
        }
        let mut letters = [0; ALPHABET.len()];
        for (slot, letter) in letters.iter_mut().zip(available) {
            *slot = letter;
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
            if let Some((role, replacement)) = names.get(&self.scopes, target, name) {
                if matches!(role, Role::Lexical | Role::Class)
                    || matches!(t.role, Role::Lexical | Role::Class)
                    || (role == Role::Binding && t.role == Role::Binding)
                {
                    return Err(format!("duplicate binding {name} at byte {}", t.offset));
                }
                t.replacement = replacement;
                continue;
            }
            let short = if self.direct_eval || t.replacement == 0 {
                0
            } else {
                t.short_name(&self.scopes, target, &letters)
            };
            if target > 1 && self.link.is_some() {
                if short != 0 {
                    self.scopes[target].letters |= letter(short);
                } else if name.len() == 1 {
                    self.scopes[target].letters |= letter(name.as_bytes()[0]);
                }
            }
            names.insert(&mut self.scopes, target, name, (t.role, short));
            t.replacement = short;
            self.bindings += 1;
        }
        for t in &mut self.tokens {
            // Most declarations already have their final spelling. A var can also
            // refer to a parameter or a catch binding at its initialization site.
            if !matches!(t.role, Role::Reference | Role::Var) {
                continue;
            }
            let Text::Source(name) = t.text else { continue };
            let name = identifiers.get(name);
            let mut scope = t.scope as usize;
            while scope > 0 {
                if let Some((role, replacement)) = names.get(&self.scopes, scope, name) {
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
                    t.replacement = replacement;
                    if t.role == Role::Reference {
                        self.references += 1;
                        // Liveness needs the local binding's scope. A module patch instead
                        // needs the use site to see all the locals that could capture it.
                        if scope != 1 {
                            t.scope = scope as u32;
                        }
                    }
                    break;
                }
                scope = self.scopes[scope].parent;
            }
            if scope == 0 {
                t.scope = 0; // Free read: reserve even a single letter across the bundle.
            }
        }
        if !self.locals.is_empty() {
            self.prune_locals(identifiers);
        }
        Ok(())
    }

    fn shadow(&self, token: &Token<'_>) -> u64 {
        let mut scope = token.scope as usize;
        let mut mask = 0;
        while scope > 1 {
            mask |= self.scopes[scope].letters;
            scope = self.scopes[scope].parent;
        }
        mask
    }

    fn helper(&self, out: &mut String, index: usize, compact: bool) {
        if compact && let Some(alias) = self.aliases[index] {
            out.push(alias);
        } else {
            out.push_str(&self.helpers[index]);
        }
    }

    // Locations are generated byte -> original byte pairs for this experiment, not a v3 map.
    pub fn print(&self, compact: bool, locations: Option<&mut Vec<[usize; 2]>>) -> String {
        self.render(compact, locations, &mut Sites::default(), &mut [])
    }

    fn render(
        &self,
        compact: bool,
        mut locations: Option<&mut Vec<[usize; 2]>>,
        sites: &mut Sites,
        classes: &mut [Class],
    ) -> String {
        let mut out = String::with_capacity(self.source.len() + 128);
        if self.link.is_none() && self.used.contains(&true) {
            out.push_str("import {");
            for (i, name) in ["jsx", "jsxs", "Fragment"].iter().enumerate() {
                if !self.used[i] {
                    continue;
                }
                if !out.ends_with('{') {
                    out.push_str(if compact { "," } else { ", " });
                }
                out.push_str(name);
                out.push_str(" as ");
                self.helper(&mut out, i, compact);
            }
            out.push_str(if compact {
                "}from\"react/jsx-runtime\";"
            } else {
                "} from \"react/jsx-runtime\";\n"
            });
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
                    Text::Integer(_) => b'0',
                    Text::Default => b'c',
                    Text::NamedInitializer { .. } => b'=',
                    Text::Source(s) | Text::Generated(s) => {
                        s.as_bytes().first().copied().unwrap_or(b' ')
                    }
                    Text::Quoted(_) => b'"',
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
                map.push([out.len(), offset]);
            }
            match &t.text {
                Text::Source(s) => {
                    if compact && (t.replacement != 0 || t.flags & MODULE != 0) {
                        if t.flags & SHORTHAND != 0 {
                            // A colon after a plain __proto__ would set the prototype.
                            if matches_key(s, "__proto__") == Ok(true) {
                                out.push_str("[\"__proto__\"]:");
                            } else {
                                out.push_str(s);
                                out.push(':');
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
                            out.push(char::from(t.replacement));
                        }
                    } else {
                        if self.link.is_some()
                            && t.role != Role::Plain
                            && (s.len() > 1 || t.scope == 0)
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
