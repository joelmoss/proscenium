// Parser trial: can we discover dependencies in one pass without retaining an AST?
use crate::Edge;
use crate::emit::{Environment, Jsx, Plan, REACT, Role, Text, TokenBuffer};
mod jsx;
mod members;
mod modules;
mod syntax;
mod targets;
use crate::lexer::{Lexer, Result, cook, identifier, reserved};
use members::{Context, Kind, Owner, PrivateScope};
use modules::{Blocks, Declaration, Module};
use targets::{Shape, Shape::*};

enum Output {
    Transform,
    Bundle,
    #[cfg(feature = "rails")]
    Native,
}

pub fn parse(source: &str, jsx: bool) -> Result<Vec<Edge<'_>>> {
    Ok(program(source, jsx.then_some(&REACT), None, Output::Transform)?.edges)
}

// The automatic JSX imports execute before explicit imports. A custom runtime can import CSS.
#[cfg(feature = "rails")]
pub(crate) fn stylesheet_edges<'a>(
    source: &'a str,
    jsx: Option<&'a Jsx>,
) -> Result<impl Iterator<Item = Edge<'a>>> {
    let parser = program(source, jsx, None, Output::Transform)?;
    let implicit = jsx.into_iter().flat_map(move |settings| {
        settings
            .requests(parser.jsx_imports)
            .into_iter()
            .flatten()
            .map(|path| Edge {
                kind: "static",
                path: path.into(),
            })
    });
    Ok(implicit.chain(parser.edges))
}

// Only the empty allocation crosses files. Each module gets fresh scopes and bindings.
// A parse or resolution error drops the unfinished plan and leaves the batch empty.
#[derive(Default)]
pub struct Batch<'a> {
    tokens: TokenBuffer<'a>,
}

impl<'a> Batch<'a> {
    pub fn transform<T>(
        &mut self,
        source: &'a str,
        jsx: bool,
        emit: impl FnOnce(&Plan<'a>) -> T,
    ) -> Result<T> {
        let tokens = std::mem::take(&mut self.tokens);
        let jsx = jsx.then_some(&REACT);
        let mut lex = program(source, jsx, Some(tokens), Output::Transform)?.lex;
        let mut plan = lex.plan.take().unwrap();
        plan.resolve(&mut lex.names)?;
        let output = emit(&plan);
        self.tokens = plan.into_buffer();
        Ok(output)
    }
}

pub fn link(source: &str, jsx: bool) -> Result<crate::linker::Unit> {
    link_group(source, jsx.then_some(&REACT), None, true, |_| {
        Err("only static ES module dependencies can be bundled".into())
    })
}

pub(crate) fn link_group(
    source: &str,
    jsx: Option<&Jsx>,
    environment: Option<Environment<'_>>,
    maps: bool,
    resolve: impl FnMut(&str) -> Result<String>,
) -> Result<crate::linker::Unit> {
    phase!(module);
    let mut parser = program(source, jsx, Some(TokenBuffer::default()), Output::Bundle)?;
    let mut plan = parser.lex.plan.take().unwrap();
    phase!(module, PARSE);
    plan.resolve(&mut parser.lex.names)?;
    if let Some(env) = environment {
        plan.define_environment(env)?;
    }
    if parser.edges.iter().any(|edge| edge.kind == "dynamic") {
        plan.resolve_lazy(resolve)?;
    }
    phase!(print);
    let unit = plan.linked(maps);
    phase!(print, MODULE_PRINT);
    unit
}

#[cfg(feature = "rails")]
pub(crate) fn native(
    source: &str,
    jsx: Option<&Jsx>,
    environment: Environment<'_>,
    resolve: impl FnMut(crate::emit::Request<'_>) -> Result<String>,
    locations: Option<&mut Vec<[usize; 2]>>,
) -> Result<String> {
    let mut lex = program(source, jsx, Some(TokenBuffer::default()), Output::Native)?.lex;
    let mut plan = lex.plan.take().unwrap();
    plan.resolve(&mut lex.names)?;
    plan.define_environment(environment)?;
    plan.native_module(resolve, locations)
}

fn program<'a>(
    source: &'a str,
    jsx: Option<&'a Jsx>,
    tokens: Option<TokenBuffer<'a>>,
    output: Output,
) -> Result<Parser<'a>> {
    let mut parser = Parser {
        lex: Lexer::new(source)?,
        jsx,
        position: (0, 1, 1),
        jsx_imports: [false; 2],
        edges: Vec::new(),
        shadowed: false,
        var_require: false,
        context: Context::MODULE,
        private: Vec::new(),
        targets: Vec::new(),
        target_base: 0,
        module: Module::default(),
        blocks: Blocks::default(),
    };
    if let Some(tokens) = tokens {
        let mut plan = Box::new(Plan::new(source, tokens)?);
        if let Some(jsx) = jsx {
            plan.jsx = jsx;
        }
        match output {
            Output::Bundle => {
                plan.link = Some(Box::default());
                plan.enable_optimizations();
            }
            #[cfg(feature = "rails")]
            Output::Native => {
                plan.native = true;
                plan.dynamic = source.match_indices("import").any(|(at, word)| {
                    source[at + word.len()..]
                        .trim_start()
                        .starts_with(['(', '/'])
                });
            }
            Output::Transform => {}
        }
        parser.lex.plan = Some(plan);
    }
    parser.scope(true, false, |p| {
        let mut previous = None;
        while !p.lex.token.is_empty() {
            p.list_item(true, &mut previous)?;
        }
        Ok(())
    })?;
    parser.module.finish()?;
    Ok(parser)
}

struct Parser<'a> {
    lex: Lexer<'a>,
    jsx: Option<&'a Jsx>,
    // The offset, line and column of the last element, when development JSX needs them.
    position: (usize, u32, u32),
    jsx_imports: [bool; 2],
    edges: Vec<Edge<'a>>,
    shadowed: bool,
    var_require: bool,
    context: Context,
    private: Vec<PrivateScope<'a>>,
    // The empty label is a loop or switch; only loop targets allow continue.
    targets: Vec<(&'a str, bool)>,
    target_base: usize,
    module: Module<'a>,
    blocks: Blocks<'a>,
}

fn quoted(token: &str) -> bool {
    token.starts_with(['\'', '"'])
}

impl<'a> Parser<'a> {
    // A declaration later in a block can shadow an earlier call, even in a nested function.
    fn scope(
        &mut self,
        function: bool,
        binds: bool,
        body: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<()> {
        if let Some(plan) = &mut self.lex.plan {
            plan.enter(function)?;
        }
        let start = self.edges.len();
        let outer = std::mem::replace(&mut self.shadowed, binds);
        let var = self.var_require;
        let base = self.target_base;
        let outer_blocks = self.blocks.active.start;
        if function {
            self.blocks.active.start = self.blocks.active.end;
            self.target_base = self.targets.len();
            self.var_require = false;
        }
        body(self)?;
        if self.shadowed || (function && self.var_require) {
            self.remove_shadowed(start);
        }
        if let Some(plan) = &mut self.lex.plan {
            plan.leave();
        }
        self.shadowed = outer;
        if function {
            self.var_require = var;
            self.target_base = base;
            self.blocks.active.start = outer_blocks;
        }
        Ok(())
    }

    fn remove_shadowed(&mut self, start: usize) {
        let mut i = start;
        while i < self.edges.len() {
            if self.edges[i].kind == "require" {
                self.edges.swap_remove(i);
            } else {
                i += 1;
            }
        }
    }

    fn end(&mut self) -> Result<()> {
        // Only a statement terminator can disappear. Empty loop bodies and the
        // separators in a for header consume their own semicolons elsewhere.
        if self.lex.eat(";")? {
            if matches!(self.lex.token, "}" | "")
                && let Some(plan) = &mut self.lex.plan
            {
                plan.omit_semicolon();
            }
            return Ok(());
        }
        if matches!(self.lex.token, "}" | "") {
            return Ok(());
        }
        if !self.lex.line_break {
            return Err(self.lex.error("end of statement"));
        }
        if let Some(plan) = &mut self.lex.plan {
            plan.implicit_semicolon();
        }
        Ok(())
    }

    fn block_scope(&mut self, body: impl FnOnce(&mut Self) -> Result<()>) -> Result<()> {
        self.blocks.active.end += 1;
        self.scope(false, false, body)?;
        self.blocks.leave();
        Ok(())
    }

    fn block(&mut self) -> Result<()> {
        self.block_scope(Self::block_contents)
    }

    fn block_contents(&mut self) -> Result<()> {
        self.lex.expect("{")?;
        let mut previous = None;
        while !self.lex.eat("}")? {
            self.list_item(false, &mut previous)?;
        }
        Ok(())
    }

    fn function_body(&mut self, simple: bool) -> Result<()> {
        self.lex.expect("{")?;
        let start = self.lex.mark();
        // Parameter defaults cannot see a var declared by the body.
        self.scope(true, false, |p| {
            if let Some(plan) = &mut p.lex.plan {
                plan.function_body();
            }
            let mut directives = !simple;
            let mut previous = None;
            let mut last = start;
            while !p.lex.eat("}")? {
                directives &= quoted(p.lex.token);
                if directives && matches!(p.lex.token, "\"use strict\"" | "'use strict'") {
                    let next = Lexer::new(p.lex.rest)?;
                    if matches!(next.token, ";" | "}")
                        || (next.line_break && identifier(next.token))
                    {
                        return Err("use strict with non-simple parameters".into());
                    }
                }
                last = p.lex.mark();
                p.list_item(false, &mut previous)?;
            }
            if let Some(plan) = &mut p.lex.plan {
                plan.finish_returns(start, last, p.context.kind == Kind::Plain);
            }
            Ok(())
        })
    }

    fn single_statement(&mut self) -> Result<()> {
        if matches!(self.lex.token, "class" | "let" | "const" | "function")
            || (self.lex.token == "async" && self.async_declaration()?)
            || self.using_declaration(false)?
        {
            return Err(self.lex.error("statement, not declaration"));
        }
        self.statement(false, false)
    }

    fn loop_body(&mut self) -> Result<()> {
        self.targets.push(("", true));
        self.controlled()?;
        self.targets.pop();
        Ok(())
    }

    fn async_declaration(&self) -> Result<bool> {
        let next = Lexer::new(self.lex.rest)?;
        Ok(!next.line_break && next.token == "function")
    }

    // Both words are also ordinary expressions. Only a binding name on the same line makes
    // this a declaration; `using [x]` is always a property access.
    fn using_declaration(&self, in_loop: bool) -> Result<bool> {
        let asynchronous = self.lex.token == "await";
        if !asynchronous && self.lex.token != "using" {
            return Ok(false);
        }
        let mut next = Lexer::new(self.lex.rest)?;
        if asynchronous {
            if next.line_break || next.token != "using" {
                return Ok(false);
            }
            next.advance()?;
        }
        if next.line_break || !identifier(next.token) || matches!(next.token, "in" | "instanceof") {
            return Ok(false);
        }
        // `for (using of xs)` assigns to a variable called using, but
        // `for (using of = x;;)` declares one called of.
        if in_loop && !asynchronous && next.token == "of" {
            next.advance()?;
            return Ok(next.token == "=");
        }
        Ok(true)
    }

    fn condition(&mut self) -> Result<()> {
        self.lex.expect("(")?;
        let start = self.lex.mark();
        self.expression(0)?;
        if let Some(plan) = &mut self.lex.plan {
            plan.truth_test(start);
        }
        self.lex.expect(")")
    }

    fn statement(&mut self, module: bool, list: bool) -> Result<()> {
        let decl = if module {
            Declaration::Local
        } else {
            Declaration::Nested
        };
        match self.lex.token {
            "" => return Err(self.lex.error("statement")),
            ";" => {
                self.lex.advance()?;
                return Ok(());
            }
            "{" => return self.block(),
            "debugger" => {
                self.lex.advance()?;
                return self.end();
            }
            "export" if module => return self.export_declaration(),
            "export" => return Err(self.lex.error("module scope")),
            "import" if module => {
                self.lex.advance()?;
                if !matches!(self.lex.token, "(" | ".") {
                    let start = self.lex.mark();
                    self.import_declaration()?;
                    if let Some(plan) = &mut self.lex.plan
                        && plan.link.is_some()
                    {
                        plan.erase_from(start - 1);
                    }
                    return Ok(());
                }
                self.import_expr()?;
                self.tail(Other, 0, self.lex.mark(), true)?;
            }
            "class" => {
                self.lex.advance()?;
                return self.class(decl);
            }
            "function" => {
                self.lex.advance()?;
                return self.function(decl, false);
            }
            "async" if self.async_declaration()? => {
                self.lex.advance()?;
                self.lex.expect("function")?;
                return self.function(decl, true);
            }
            "const" | "let" | "var" => self.declarations(false, decl)?,
            "using" | "await" if self.using_declaration(false)? => {
                self.declarations(false, decl)?;
            }
            "if" | "while" => {
                let start = self.lex.mark();
                let branch = self.lex.advance()? == "if";
                self.condition()?;
                if !branch {
                    return self.loop_body();
                }
                return self.branch(start, list);
            }
            "do" => {
                self.lex.advance()?;
                self.loop_body()?;
                self.lex.expect("while")?;
                self.condition()?;
                self.lex.eat(";")?;
                return Ok(());
            }
            label if identifier(label) && self.lex.rest.trim_start().starts_with(':') => {
                let start = self.targets.len();
                while identifier(self.lex.token) && self.lex.rest.trim_start().starts_with(':') {
                    let label = self.lex.canonical(self.lex.token);
                    if reserved(label) && !matches!(label, "eval" | "arguments") {
                        return Err(self.lex.error("label identifier"));
                    }
                    self.lex.advance()?;
                    self.lex.expect(":")?;
                    if self.targets[self.target_base..]
                        .iter()
                        .any(|&(name, _)| name == label)
                    {
                        return Err(format!("duplicate label {label}"));
                    }
                    self.targets.push((label, false));
                }
                if matches!(self.lex.token, "for" | "while" | "do") {
                    for (_, iteration) in &mut self.targets[start..] {
                        *iteration = true;
                    }
                }
                self.single_statement()?;
                self.targets.truncate(start);
                return Ok(());
            }
            "for" => {
                self.lex.advance()?;
                let asynchronous = self.context.asynchronous() && self.lex.eat("await")?;
                if asynchronous
                    && self.context.owner == Owner::Module
                    && !self.context.returning
                    && self
                        .lex
                        .plan
                        .as_ref()
                        .is_some_and(|plan| plan.link.is_some())
                {
                    return Err("top-level for await needs an asynchronous module graph".into());
                }
                self.lex.expect("(")?;
                return self.block_scope(|p| {
                    // Only the outer expression excludes `in`. Parentheses, computed keys
                    // and defaults nested inside a pattern still allow the operator.
                    // Only the unescaped spelling is forbidden before `of`.
                    let bare_async = p.lex.token == "async";
                    let start = p.lex.mark();
                    let head = if matches!(p.lex.token, "let" | "var" | "const")
                        || p.using_declaration(true)?
                    {
                        p.declarations(true, Declaration::Nested)?;
                        None
                    } else if p.lex.token == ";" {
                        Some(Other)
                    } else {
                        Some(p.cover(0, false)?)
                    };
                    let of = p.lex.token == "of";
                    if of || (!asynchronous && p.lex.token == "in") {
                        if let Some(target) = head
                            && (!target.assignable()
                                || (of && !asynchronous && bare_async && target == Name("async")))
                        {
                            return Err(p.lex.error("loop assignment target"));
                        }
                        if let Some(target) = head {
                            p.write_target(start, target);
                        }
                        p.lex.advance()?;
                        p.expression(u8::from(of))?;
                    } else if asynchronous {
                        return Err(p.lex.error("of"));
                    } else {
                        if head.is_some_and(|s| !s.value()) {
                            return Err(p.lex.error("assignment"));
                        }
                        p.lex.expect(";")?;
                        if p.lex.token != ";" {
                            p.expression(0)?;
                        }
                        p.lex.expect(";")?;
                        if p.lex.token != ")" {
                            p.expression(0)?;
                        }
                    }
                    p.lex.expect(")")?;
                    p.loop_body()
                });
            }
            "switch" => {
                self.lex.advance()?;
                self.lex.expect("(")?;
                self.expression(0)?;
                self.lex.expect(")")?;
                self.lex.expect("{")?;
                return self.block_scope(|p| {
                    p.targets.push(("", false));
                    let mut seen_default = false;
                    while !p.lex.eat("}")? {
                        if p.lex.eat("case")? {
                            p.expression(0)?;
                        } else if !seen_default && p.lex.eat("default")? {
                            seen_default = true;
                        } else if seen_default {
                            return Err(p.lex.error("case or }"));
                        } else {
                            return Err(p.lex.error("case, default or }"));
                        }
                        p.lex.expect(":")?;
                        let mut previous = None;
                        while !matches!(p.lex.token, "case" | "default" | "}") {
                            // A clause has no scope of its own to dispose the resource.
                            if p.using_declaration(false)? {
                                return Err(p.lex.error("block around using declaration"));
                            }
                            p.list_item(false, &mut previous)?;
                        }
                    }
                    p.targets.pop();
                    Ok(())
                });
            }
            "try" => {
                self.lex.advance()?;
                self.block()?;
                let caught = self.lex.eat("catch")?;
                if caught {
                    self.block_scope(|p| {
                        if !p.lex.eat("(")? {
                            return p.block_contents();
                        }
                        let role = if identifier(p.lex.token) {
                            // In catch (x) { var x = value }, var declares a function
                            // binding but the initializer writes to the catch binding.
                            let name = p.lex.canonical(p.lex.token);
                            if let Some(plan) = &mut p.lex.plan {
                                plan.preserve_catch(name);
                            }
                            Role::Binding
                        } else {
                            Role::Lexical
                        };
                        p.shadowed = p.binding(role, Declaration::Nested)?;
                        p.lex.expect(")")?;
                        // Check declarations against the parameter, but don't let its
                        // defaults see lexical names declared inside the catch body.
                        p.scope(false, false, Self::block_contents)
                    })?;
                }
                if self.lex.eat("finally")? {
                    self.block()?;
                } else if !caught {
                    return Err(self.lex.error("catch or finally"));
                }
                return Ok(());
            }
            "return" if !self.context.returning => {
                return Err(self.lex.error("return inside a function"));
            }
            "break" | "continue" | "return" | "throw" => {
                let keyword = self.lex.advance()?;
                let argument = !self.lex.line_break && !matches!(self.lex.token, "" | ";" | "}");
                if keyword == "throw" && !argument {
                    return Err(self.lex.error("throw argument"));
                }
                if matches!(keyword, "break" | "continue") {
                    let label = if argument {
                        let raw = self.lex.name()?;
                        self.lex.canonical(raw)
                    } else {
                        ""
                    };
                    if !self.targets[self.target_base..]
                        .iter()
                        .rev()
                        .any(|&(name, iteration)| {
                            name == label && (keyword == "break" || iteration)
                        })
                    {
                        return Err(format!("invalid {keyword} target {label}"));
                    }
                } else if argument {
                    let start = self.lex.mark();
                    self.expression(0)?;
                    if keyword == "return"
                        && self.context.kind == Kind::Plain
                        && let Some(plan) = &mut self.lex.plan
                    {
                        plan.returned_identifier(start);
                    }
                }
            }
            _ => {
                self.expression(0)?;
            }
        }
        self.end()
    }

    fn declarations(&mut self, in_loop: bool, mut decl: Declaration) -> Result<()> {
        if self.lex.token == "await" {
            if self.context.owner == Owner::Module
                && !self.context.returning
                && self
                    .lex
                    .plan
                    .as_ref()
                    .is_some_and(|plan| plan.link.is_some())
            {
                return Err("top-level await using needs an asynchronous module graph".into());
            }
            if !self.context.asynchronous() {
                return Err(self.lex.error("async context"));
            }
            self.lex.advance()?;
        }
        let mut mark = self.lex.mark();
        let keyword = self.lex.advance()?;
        let using = keyword == "using";
        let split = !using
            && !in_loop
            && matches!(decl, Declaration::Local | Declaration::Exported)
            && self.records().is_some();
        if using
            && decl == Declaration::Local
            && let Some(records) = self.records()
        {
            // Resources must be disposed before the next module starts.
            records.isolated = true;
        }
        let role = if keyword == "var" {
            Role::Var
        } else {
            Role::Lexical
        };
        // A block or loop at module level can contribute a var, but not a lexical binding.
        if role == Role::Var
            && decl == Declaration::Nested
            && self.context.owner == Owner::Module
            && !self.context.returning
        {
            decl = Declaration::Local;
        }
        let mut first = true;
        loop {
            let pattern = matches!(self.lex.token, "[" | "{");
            if using && pattern {
                return Err(self.lex.error("resource name"));
            }
            let binds = self.binding(role, decl)?;
            if keyword == "var" {
                self.var_require |= binds;
            } else {
                self.shadowed |= binds;
            }
            let initialized = self.lex.eat("=")?;
            let mut pure = true;
            if initialized {
                let start = self.lex.mark();
                pure = self.value(1, !in_loop)?.pure();
                if !pattern
                    && let Some(plan) = &mut self.lex.plan
                    && plan.dynamic
                {
                    plan.specifier_initializer(start, keyword == "const");
                }
                if !pattern
                    && let Some(plan) = &mut self.lex.plan
                    && plan.link.is_some()
                {
                    plan.named_initializer(start);
                }
            }
            if !pattern && pure {
                if split {
                    self.lex.plan.as_mut().unwrap().removable(mark);
                } else if !in_loop
                    && !using
                    && role == Role::Lexical
                    && decl == Declaration::Nested
                    && let Some(plan) = &mut self.lex.plan
                {
                    plan.local(mark, mark + 1, keyword == "const");
                }
            }
            if in_loop && matches!(self.lex.token, "of" | "in") {
                if using && self.lex.token == "in" {
                    return Err(self.lex.error("of"));
                }
                if initialized || !first {
                    return Err(self.lex.error("single uninitialized loop binding"));
                }
                return Ok(());
            }
            if !initialized && (pattern || using || keyword == "const") {
                return Err(self.lex.error("initializer"));
            }
            mark = self.lex.mark();
            if !self.lex.eat(",")? {
                return Ok(());
            }
            if split {
                self.lex
                    .plan
                    .as_mut()
                    .unwrap()
                    .split_declaration(mark, keyword);
            }
            first = false;
        }
    }

    fn function(&mut self, decl: Declaration, asynchronous: bool) -> Result<()> {
        let start = self.lex.mark();
        self.function_body_and_name(decl, asynchronous)?;
        if matches!(
            decl,
            Declaration::Local | Declaration::Exported | Declaration::Default
        ) && let Some(plan) = &mut self.lex.plan
            && plan.link.is_some()
        {
            plan.removable(start - 1 - usize::from(asynchronous));
        } else if decl == Declaration::Nested
            && let Some(plan) = &mut self.lex.plan
        {
            plan.local_function(start, asynchronous);
        }
        Ok(())
    }

    fn function_body_and_name(&mut self, decl: Declaration, asynchronous: bool) -> Result<()> {
        let generator = self.lex.eat("*")?;
        let kind = Kind::method(asynchronous, generator);
        if decl == Declaration::Expression && identifier(self.lex.token) {
            return self.scope(false, false, |p| {
                let binds = p.lex.binding_name()? == "require";
                if let Some(plan) = &mut p.lex.plan {
                    plan.role(Role::Fixed);
                }
                p.callable(Owner::Function, kind, binds)
            });
        }
        if decl == Declaration::Expression
            || (decl == Declaration::Default && self.lex.token == "(")
        {
            if decl == Declaration::Expression
                && let Some(plan) = &mut self.lex.plan
            {
                plan.keep_inferred_name(
                    plan.len() - 1 - usize::from(asynchronous) - usize::from(generator),
                );
            }
            if decl == Declaration::Default {
                let offset = self.lex.offset();
                if let Some(plan) = &mut self.lex.plan
                    && plan.link.is_some()
                {
                    plan.anonymous_default(offset, true);
                }
            }
            return self.callable(Owner::Function, kind, false);
        }
        let at = self.lex.offset();
        let name = self.lex.binding_name()?;
        self.declare(name, decl, Role::Fixed, at)?;
        if let Some(plan) = &mut self.lex.plan {
            plan.role(Role::Fixed);
        }
        self.shadowed |= name == "require";
        self.callable(Owner::Function, kind, name == "require")
    }

    fn import_expr(&mut self) -> Result<()> {
        if self.lex.eat(".")? {
            if self.records().is_some() {
                return Err("import.meta needs a separate module URL".into());
            }
            self.lex.expect("meta")
        } else {
            self.dependency("dynamic")
        }
    }

    fn dependency(&mut self, kind: &'static str) -> Result<()> {
        self.lex.expect("(")?;
        if kind == "require" && self.lex.eat(")")? {
            return Ok(());
        }
        let start = self.lex.mark();
        let argument = self.expression(1)?;
        let end = self.lex.mark();
        let mut extra = false;
        while self.separator(")")? && self.lex.token != ")" {
            if extra && kind == "dynamic" {
                return Err(self.lex.error("at most two import arguments"));
            }
            extra = true;
            self.expression(1)?;
        }
        self.lex.expect(")")?;
        if kind == "dynamic"
            && let Some(plan) = &mut self.lex.plan
            && plan.native
        {
            if extra {
                return Err("dynamic import options need a loader".into());
            }
            if let Literal(raw) = argument {
                plan.specifier(raw);
            } else {
                plan.dynamic_specifier(start, end)?;
            }
            return Ok(());
        }
        if kind == "dynamic"
            && let Some(plan) = &mut self.lex.plan
            && plan.link.is_some()
        {
            let Literal(raw) = argument else {
                return Err("computed dynamic import needs a native module".into());
            };
            if extra {
                return Err("dynamic import options need a loader".into());
            }
            plan.specifier(raw);
        }
        if let Literal(raw) = argument
            && (!extra || kind == "dynamic")
        {
            self.edges.push(Edge {
                kind,
                path: cook(raw)?,
            });
        }
        Ok(())
    }
}

impl<'a> Parser<'a> {
    // Unlike a binding, a read may name eval or arguments. A class initializer has no
    // arguments object, including inside its arrow functions.
    #[inline]
    fn reference(&mut self, raw: &'a str) -> Result<&'a str> {
        let name = self.lex.canonical(raw);
        let allowed = match name {
            "arguments"
                if self.context.owner == Owner::Module
                    && self
                        .lex
                        .plan
                        .as_ref()
                        .is_some_and(|plan| plan.link.is_some()) =>
            {
                return Err("module arguments would refer to the bundle wrapper".into());
            }
            "arguments" => self.context.owner != Owner::Initializer,
            "eval" => true,
            _ => !reserved(name),
        };
        if allowed {
            Ok(name)
        } else {
            Err(self.lex.error("identifier reference"))
        }
    }

    fn expression(&mut self, min: u8) -> Result<Shape<'a>> {
        self.value(min, true)
    }

    fn value(&mut self, min: u8, allow_in: bool) -> Result<Shape<'a>> {
        let shape = self.cover(min, allow_in)?;
        if !shape.value() {
            return Err(self.lex.error("destructuring assignment"));
        }
        Ok(shape)
    }

    fn write_target(&mut self, start: usize, shape: Shape<'_>) {
        if let Some(plan) = &mut self.lex.plan {
            plan.environment_target(start, matches!(shape, Destructure(_)));
        }
        if matches!(shape, Name(_) | GroupedName(_) | Destructure(_))
            && let Some(plan) = &mut self.lex.plan
            && plan.link.is_some()
        {
            plan.write_target(start);
        }
    }

    fn cover(&mut self, min: u8, allow_in: bool) -> Result<Shape<'a>> {
        let mark = self.lex.mark();
        let mut shape = Other;
        match self.lex.token {
            "(" => shape = self.parentheses(false)?,
            "[" | "{" => shape = Destructure(self.aggregate()?),
            "`" => shape = self.template(false)?,
            "/" | "/=" => self.lex.regexp()?,
            "<" if self.jsx.is_some() => {
                let offset = self.lex.offset();
                self.element(offset, self.lex.gap)?;
                self.lex.advance()?;
                shape = Shape::Jsx;
            }
            "import" => {
                self.lex.advance()?;
                // `new import.meta.C()` is a member expression, but an import call isn't.
                if min == 16 && self.lex.token == "(" {
                    return Err(self.lex.error("constructor expression"));
                }
                self.import_expr()?;
            }
            "function" | "class" => {
                if self.lex.advance()? == "class" {
                    self.class(Declaration::Expression)?;
                } else {
                    self.function(Declaration::Expression, false)?;
                    shape = Pure;
                }
            }
            "async" => {
                self.lex.advance()?;
                if !self.lex.line_break && self.lex.eat("function")? {
                    self.function(Declaration::Expression, true)?;
                    shape = Pure;
                } else if min < 16 && !self.lex.line_break && self.lex.token == "(" {
                    shape = self.parentheses(true)?;
                    if shape == Other
                        && let Some(plan) = &mut self.lex.plan
                    {
                        plan.reference_at(mark);
                    }
                } else if !self.lex.line_break
                    && identifier(self.lex.token)
                    && !matches!(self.lex.token, "in" | "instanceof")
                    && (self.lex.token != "of" || self.lex.rest.trim_start().starts_with("=>"))
                {
                    let name = self.lex.binding_name()?;
                    if self.lex.token != "=>" {
                        return Err(self.lex.error("async arrow parameter"));
                    }
                    shape = Parameters {
                        asynchronous: true,
                        simple: true,
                        binds: name == "require",
                    };
                    if let Some(plan) = &mut self.lex.plan {
                        plan.role(Role::Reference);
                    }
                } else {
                    shape = Name("async");
                    if let Some(plan) = &mut self.lex.plan {
                        plan.role(Role::Reference);
                    }
                }
            }
            "#" if min <= 9 => {
                self.private_use()?;
                self.lex.expect("in")?;
                self.expression(10)?;
            }
            "super" => {
                self.lex.advance()?;
                match (self.context.owner, self.lex.token) {
                    (Owner::DerivedConstructor, "(") => {}
                    (Owner::Method | Owner::Initializer | Owner::DerivedConstructor, ".") => {
                        self.lex.advance()?;
                        self.lex.name()?;
                        shape = Member;
                    }
                    (Owner::Method | Owner::Initializer | Owner::DerivedConstructor, "[") => {}
                    _ => return Err(self.lex.error("valid super access")),
                }
            }
            "new" => {
                self.lex.advance()?;
                if self.lex.eat(".")? {
                    if self.context.owner == Owner::Module {
                        return Err(self.lex.error("new.target in function"));
                    }
                    self.lex.expect("target")?;
                } else {
                    if self.lex.token == "super" && self.lex.rest.trim_start().starts_with('(') {
                        return Err(self.lex.error("constructor expression"));
                    }
                    // Parse the constructor up to its argument list. A property after that
                    // belongs to the constructed value and can be a write target.
                    let constructor = self.expression(16)?;
                    let annotated = matches!(constructor, Name(_))
                        && self
                            .lex
                            .plan
                            .as_ref()
                            .is_some_and(|plan| plan.annotated(mark));
                    let pure = self.lex.token != "(" || self.arguments()?;
                    if annotated && pure {
                        shape = Pure;
                    }
                }
            }
            "await"
                if self.context.owner == Owner::Module
                    && !self.context.returning
                    && self
                        .lex
                        .plan
                        .as_ref()
                        .is_some_and(|plan| plan.link.is_some()) =>
            {
                return Err("top-level await needs an asynchronous module graph".into());
            }
            "await" if !self.context.asynchronous() => return Err(self.lex.error("async context")),
            "!" | "~" | "+" | "-" | "++" | "--" | "typeof" | "void" | "delete" | "await" => {
                if min == 16 {
                    return Err(self.lex.error("constructor expression"));
                }
                if self.lex.token == "await" {
                    self.context.last_suspend = self.lex.offset();
                }
                let op = self.lex.advance()?;
                let operand = self.expression(15)?;
                if op == "typeof" {
                    shape = Typeof;
                }
                if op == "!"
                    && let Some(plan) = &mut self.lex.plan
                {
                    plan.negated_literal(mark);
                }
                if op == "delete"
                    && let Some(plan) = &mut self.lex.plan
                {
                    plan.environment_target(mark, false);
                }
                if matches!(op, "++" | "--") {
                    if !operand.simple() {
                        return Err(self.lex.error("update target"));
                    }
                    self.write_target(mark, operand);
                } else if self.lex.token == "**" {
                    return Err(self
                        .lex
                        .error("parentheses around unary exponentiation base"));
                }
                if op == "delete"
                    && matches!(operand, Name(_) | GroupedName(_) | PrivateAccess { .. })
                {
                    return Err(self.lex.error("deletable operand"));
                }
            }
            "yield" => {
                if !matches!(self.context.kind, Kind::Generator | Kind::AsyncGenerator) {
                    return Err(self.lex.error("generator context"));
                }
                if min > 1 {
                    return Err(self.lex.error("parenthesized yield expression"));
                }
                self.context.last_suspend = self.lex.offset();
                self.lex.advance()?;
                if !self.lex.line_break
                    && !matches!(self.lex.token, ";" | "}" | "" | "," | ")" | "]" | ":")
                {
                    self.lex.eat("*")?;
                    self.value(1, allow_in)?;
                }
                // Yield is an assignment expression. Only a sequence can continue it;
                // in particular, a star after a line break cannot be multiplication.
                if min > 0 || self.lex.token != "," {
                    return Ok(Other);
                }
            }
            "true" | "false" => {
                let value = self.lex.advance()? == "true";
                shape = Pure;
                // A unary expression cannot be a constructor, superclass or exponentiation
                // base. Calls, tags and member access bind more tightly than negation.
                if min < 15
                    && !matches!(self.lex.token, "." | "?." | "[" | "(" | "`" | "**")
                    && let Some(plan) = &mut self.lex.plan
                {
                    plan.replace(mark, Text::Boolean(value));
                }
            }
            "this" | "null" => {
                // A derived constructor can read `this` before super(), even through an arrow.
                if self.lex.advance()? == "null" || self.context.owner != Owner::DerivedConstructor
                {
                    shape = Pure;
                }
            }
            s if quoted(s) => {
                shape = Literal(&s[1..s.len() - 1]);
                self.lex.advance()?;
            }
            s if identifier(s) => {
                shape = Name(self.reference(s)?);
                self.lex.advance()?;
                if let Some(plan) = &mut self.lex.plan {
                    plan.role(Role::Reference);
                }
            }
            s if s.starts_with(|c: char| c.is_ascii_digit())
                || s.starts_with('.') && s.len() > 1 && s != "..." =>
            {
                self.lex.advance()?;
                shape = Pure;
            }
            _ => return Err(self.lex.error("expression")),
        }
        self.tail(shape, min, mark, allow_in)
    }

    fn tail(
        &mut self,
        mut shape: Shape<'a>,
        min: u8,
        mark: usize,
        allow_in: bool,
    ) -> Result<Shape<'a>> {
        // `a?.b.c` is one chain. `(a?.b).c` starts a new tail outside the parentheses.
        let mut chain = false;
        loop {
            if !shape.value() && self.lex.token != "=" {
                break;
            }
            match self.lex.token {
                "(" if min == 16 => break,
                "(" if matches!(shape, Name("require") | GroupedName("require")) => {
                    self.dependency("require")?
                }
                "(" => {
                    // The annotation covers only this direct call, not an argument, property
                    // lookup, subsequent invocation or spread iterator.
                    let annotated = matches!(shape, Name(_))
                        && self
                            .lex
                            .plan
                            .as_ref()
                            .is_some_and(|plan| plan.annotated(mark));
                    if self.arguments()? && annotated {
                        shape = Pure;
                        continue;
                    }
                }
                "." | "?." => {
                    let optional = self.lex.advance()? == "?.";
                    if optional && min == 16 {
                        return Err(self.lex.error("non-optional constructor"));
                    }
                    chain |= optional;
                    if self.lex.token == "#" {
                        self.private_use()?;
                        shape = PrivateAccess { optional: chain };
                    } else if optional && matches!(self.lex.token, "[" | "(") {
                        shape = Other;
                    } else {
                        self.lex.name()?;
                        shape = if chain { Other } else { Member };
                    }
                    continue;
                }
                "[" => {
                    self.lex.advance()?;
                    self.expression(0)?;
                    self.lex.expect("]")?;
                    shape = if chain { Other } else { Member };
                    continue;
                }
                "`" => {
                    if chain {
                        return Err(self.lex.error("non-optional template tag"));
                    }
                    self.template(true)?;
                }
                "++" | "--" if min < 16 && !self.lex.line_break => {
                    if !shape.simple() {
                        return Err(self.lex.error("update target"));
                    }
                    self.write_target(mark, shape);
                    self.lex.advance()?;
                    if matches!(self.lex.token, "." | "?." | "(" | "[" | "`") {
                        if self.lex.line_break {
                            return Ok(Other);
                        }
                        return Err(self.lex.error("operator after update"));
                    }
                }
                "=>" if min <= 1 => {
                    let (asynchronous, simple, binds) = match shape {
                        Parameters {
                            asynchronous,
                            simple,
                            binds,
                        } => (asynchronous, simple, binds),
                        Name(name) if !reserved(name) => (false, true, name == "require"),
                        _ => return Err(self.lex.error("arrow parameter")),
                    };
                    if self.lex.line_break {
                        return Err(self.lex.error("arrow on same line"));
                    }
                    if let Some(plan) = &mut self.lex.plan {
                        plan.keep_inferred_name(mark);
                    }
                    self.lex.advance()?;
                    let previous = self.context;
                    self.context.kind = if asynchronous {
                        Kind::Async
                    } else {
                        Kind::Plain
                    };
                    self.context.returning = true;
                    self.scope(true, binds, |p| {
                        if let Some(plan) = &mut p.lex.plan {
                            plan.parameters(mark);
                        }
                        if p.lex.token == "{" {
                            p.function_body(simple)
                        } else {
                            p.value(1, allow_in).map(|_| ())
                        }
                    })?;
                    self.context = previous;
                    if min > 0 || self.lex.token != "," {
                        return Ok(Pure);
                    }
                }
                "?" if min <= 2 => {
                    let question = self.lex.mark();
                    self.lex.advance()?;
                    let yes = self.expression(1)?;
                    let colon = self.lex.mark();
                    self.lex.expect(":")?;
                    let no = self.value(1, allow_in)?;
                    if let Some(plan) = &mut self.lex.plan {
                        if let Comparison(operator) = shape {
                            plan.comparison_arms(operator, question, colon);
                        } else if let Name(_) = shape {
                            // Only atomic alternatives: a lower-precedence assignment, arrow
                            // or nested conditional would need parentheses after || or &&.
                            let atom = |arm, len| {
                                matches!(arm, Jsx | Literal(_) | Name(_))
                                    || (arm == Pure && len == 1)
                            };
                            if yes == shape && atom(no, plan.len() - colon - 1) {
                                plan.repeated_arm(question, question + 1);
                            } else if no == shape && atom(yes, colon - question - 1) {
                                plan.repeated_arm(question, colon + 1);
                            }
                        }
                    }
                }
                "in" if !allow_in => break,
                op => {
                    let prec = match op {
                        "," => 0,
                        "=" | "+=" | "-=" | "*=" | "/=" | "%=" | "||=" | "&&=" | "??=" | "|="
                        | "^=" | "&=" | "**=" | ">>=" | "<<=" | ">>>=" => 1,
                        "||" | "??" => 3,
                        "&&" => 4,
                        "|" => 5,
                        "^" => 6,
                        "&" => 7,
                        "==" | "!=" | "===" | "!==" => 8,
                        "<" | ">" | "<=" | ">=" | "in" | "instanceof" => 9,
                        ">>" | "<<" | ">>>" => 10,
                        "+" | "-" => 11,
                        "*" | "/" | "%" => 12,
                        "**" => 13,
                        _ => break,
                    };
                    if prec < min {
                        break;
                    }
                    if prec == 1 && !(shape.simple() || (op == "=" && shape.assignable())) {
                        return Err(self.lex.error("assignment target"));
                    }
                    if prec == 1 {
                        self.write_target(mark, shape);
                    }
                    self.lex.advance()?;
                    let init = self.lex.mark();
                    // Coalescing takes a bitwise OR operand, not a logical AND operand.
                    // Leave the next short-circuit operator here to check for a mixed chain.
                    let right = match prec {
                        1 | 13 => prec,
                        3 if op == "??" => 5,
                        _ => prec + 1,
                    };
                    let rhs = self.value(right, allow_in)?;
                    if matches!(prec, 3 | 4)
                        && matches!(
                            (op, self.lex.token),
                            ("??", "&&" | "||") | ("&&" | "||", "??")
                        )
                    {
                        return Err(self
                            .lex
                            .error("parentheses between ?? and logical operators"));
                    }
                    if op == "=" {
                        if let Some(plan) = &mut self.lex.plan {
                            plan.initializer(init);
                        }
                        shape = shape.with_default();
                        if min > 0 || self.lex.token != "," {
                            break;
                        }
                        continue;
                    }
                    if matches!(prec, 8 | 9)
                        && let Some(plan) = &mut self.lex.plan
                    {
                        // Both sides are primitive strings. Loose equality cannot coerce either
                        // operand, including when typeof reads an undeclared identifier.
                        if matches!(op, "===" | "!==")
                            && matches!(shape, Typeof | Literal(_))
                            && matches!(rhs, Typeof | Literal(_))
                        {
                            plan.replace(
                                init - 1,
                                Text::Equality {
                                    original: op,
                                    strict: false,
                                    equal: op == "===",
                                },
                            );
                        }
                        shape = Comparison(init - 1);
                        continue;
                    }
                    if shape.pure()
                        && let Some(plan) = &mut self.lex.plan
                        && plan.fold(mark, op, init, rhs.pure())
                    {
                        shape = Pure;
                        continue;
                    }
                }
            }
            shape = Other;
        }
        Ok(shape)
    }

    fn template(&mut self, tagged: bool) -> Result<Shape<'a>> {
        let mut interpolated = false;
        loop {
            let raw = self.lex.rest;
            let mut i = 0;
            loop {
                match raw.as_bytes().get(i) {
                    // The runtime gives a tag the raw segment and an undefined cooked
                    // value for a bad escape. Only skip the escaped delimiter here.
                    Some(b'\\') if tagged => i += 2,
                    Some(b'\\') => i = self.lex.escape_end(raw, i)?,
                    Some(b'`') => {
                        self.lex.extend(&raw[i + 1..]);
                        self.lex.advance()?;
                        return Ok(if interpolated {
                            Other
                        } else {
                            Literal(&raw[..i])
                        });
                    }
                    Some(b'$') if raw.as_bytes().get(i + 1) == Some(&b'{') => {
                        interpolated = true;
                        self.lex.extend(&raw[i + 2..]);
                        self.lex.advance()?;
                        self.expression(0)?;
                        if self.lex.token != "}" {
                            return Err(self.lex.error("}"));
                        }
                        break;
                    }
                    None => return Err("unclosed template".into()),
                    _ => i += 1,
                }
            }
        }
    }
}
