// Parser trial: can we discover dependencies in one pass without retaining an AST?
use crate::Edge;
use crate::emit::{Plan, Role};
mod jsx;
mod members;
mod targets;
use crate::lexer::{Lexer, Result, cook, identifier};
use members::{Context, Kind, Owner, PrivateScope};
use targets::{Shape, Shape::*};

pub fn parse(source: &str, jsx: bool) -> Result<Vec<Edge<'_>>> {
    Ok(program(source, jsx, false)?.edges)
}

pub fn transform(source: &str, jsx: bool) -> Result<Box<Plan<'_>>> {
    let mut plan = program(source, jsx, true)?.lex.plan.unwrap();
    plan.resolve()?;
    Ok(plan)
}

fn program(source: &str, jsx: bool, emit: bool) -> Result<Parser<'_>> {
    let mut parser = Parser {
        lex: Lexer::new(source)?,
        jsx,
        edges: Vec::new(),
        shadowed: false,
        var_require: false,
        context: Context::MODULE,
        private: Vec::new(),
        targets: Vec::new(),
        target_base: 0,
    };
    if emit {
        parser.lex.plan = Some(Box::new(Plan::new(source)));
    }
    parser.scope(true, false, |p| {
        while !p.lex.token.is_empty() {
            p.statement(true)?;
        }
        Ok(())
    })?;
    Ok(parser)
}

struct Parser<'a> {
    lex: Lexer<'a>,
    jsx: bool,
    edges: Vec<Edge<'a>>,
    shadowed: bool,
    var_require: bool,
    context: Context,
    private: Vec<PrivateScope<'a>>,
    // The empty label is a loop or switch; only loop targets allow continue.
    targets: Vec<(&'a str, bool)>,
    target_base: usize,
}

fn quoted(token: &str) -> bool {
    token.starts_with(['\'', '"'])
}

// These are legal property names but not bindings in an ES module.
fn reserved(name: &str) -> bool {
    matches!(
        name,
        "arguments"
            | "await"
            | "break"
            | "case"
            | "catch"
            | "class"
            | "const"
            | "continue"
            | "debugger"
            | "default"
            | "delete"
            | "do"
            | "else"
            | "enum"
            | "eval"
            | "export"
            | "extends"
            | "false"
            | "finally"
            | "for"
            | "function"
            | "if"
            | "implements"
            | "import"
            | "in"
            | "instanceof"
            | "interface"
            | "let"
            | "new"
            | "null"
            | "package"
            | "private"
            | "protected"
            | "public"
            | "return"
            | "static"
            | "super"
            | "switch"
            | "this"
            | "throw"
            | "true"
            | "try"
            | "typeof"
            | "var"
            | "void"
            | "while"
            | "with"
            | "yield"
    )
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
            plan.enter(function);
        }
        let start = self.edges.len();
        let outer = std::mem::replace(&mut self.shadowed, binds);
        let var = self.var_require;
        let base = self.target_base;
        if function {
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
        if self.lex.eat(";")? || self.lex.line_break || matches!(self.lex.token, "}" | "") {
            Ok(())
        } else {
            Err(self.lex.error("end of statement"))
        }
    }

    fn block(&mut self) -> Result<()> {
        self.lex.expect("{")?;
        self.scope(false, false, |p| {
            while !p.lex.eat("}")? {
                p.statement(false)?;
            }
            Ok(())
        })
    }

    fn function_body(&mut self, simple: bool) -> Result<()> {
        self.lex.expect("{")?;
        // Parameter defaults cannot see a var declared by the body.
        self.scope(true, false, |p| {
            if let Some(plan) = &mut p.lex.plan {
                plan.function_body();
            }
            let mut directives = !simple;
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
                p.statement(false)?;
            }
            Ok(())
        })
    }

    fn single_statement(&mut self) -> Result<()> {
        if matches!(self.lex.token, "class" | "let" | "const" | "function") {
            return Err(self.lex.error("statement, not declaration"));
        }
        self.statement(false)
    }

    fn loop_body(&mut self) -> Result<()> {
        self.targets.push(("", true));
        self.single_statement()?;
        self.targets.pop();
        Ok(())
    }

    fn async_declaration(&self) -> Result<bool> {
        let next = Lexer::new(self.lex.rest)?;
        Ok(!next.line_break && next.token == "function")
    }

    fn condition(&mut self) -> Result<()> {
        self.lex.expect("(")?;
        self.expression(0)?;
        self.lex.expect(")")
    }

    fn statement(&mut self, module: bool) -> Result<()> {
        match self.lex.token {
            "" => return Err(self.lex.error("statement")),
            ";" => {
                self.lex.advance()?;
                return Ok(());
            }
            "{" => return self.block(),
            "export" if module => {
                self.lex.advance()?;
                if self.lex.eat("*")? {
                    if self.lex.eat("as")? {
                        self.lex.name()?;
                    }
                    self.lex.expect("from")?;
                    return self.specifier();
                }
                if self.lex.token == "{" {
                    self.named(false)?;
                    if self.lex.eat("from")? {
                        return self.specifier();
                    }
                    return self.end();
                }
                if !self.lex.eat("default")? {
                    return self.statement(false);
                }
                if self.lex.eat("class")? {
                    return self.class(true, true);
                }
                if self.lex.eat("function")? {
                    return self.function(false, false);
                }
                if self.lex.token == "async" && self.async_declaration()? {
                    self.lex.advance()?;
                    self.lex.expect("function")?;
                    return self.function(false, true);
                }
                self.expression(1)?;
                return self.end();
            }
            "import" if module => {
                self.lex.advance()?;
                if matches!(self.lex.token, "(" | ".") {
                    self.import_expr()?;
                    self.tail(Other, 0, self.lex.mark(), true)?;
                } else {
                    if !quoted(self.lex.token) {
                        let named = if identifier(self.lex.token) {
                            self.shadowed |= self.lex.name()? == "require";
                            if let Some(plan) = &mut self.lex.plan {
                                plan.role(Role::Fixed);
                            }
                            self.lex.eat(",")?
                        } else {
                            true
                        };
                        if named {
                            if self.lex.eat("*")? {
                                self.lex.expect("as")?;
                                self.shadowed |= self.lex.name()? == "require";
                                if let Some(plan) = &mut self.lex.plan {
                                    plan.role(Role::Fixed);
                                }
                            } else {
                                self.named(true)?;
                            }
                        }
                        self.lex.expect("from")?;
                    }
                    return self.specifier();
                }
            }
            "class" => {
                self.lex.advance()?;
                return self.class(true, false);
            }
            "function" => {
                self.lex.advance()?;
                return self.function(true, false);
            }
            "async" if self.async_declaration()? => {
                self.lex.advance()?;
                self.lex.expect("function")?;
                return self.function(true, true);
            }
            "const" | "let" | "var" => self.declarations(false)?,
            "if" | "while" => {
                let branch = self.lex.advance()? == "if";
                self.condition()?;
                if !branch {
                    return self.loop_body();
                }
                self.single_statement()?;
                if self.lex.eat("else")? {
                    self.single_statement()?;
                }
                return Ok(());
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
                    let label = self.lex.advance()?;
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
                self.lex.expect("(")?;
                return self.scope(false, false, |p| {
                    // Only the outer expression excludes `in`. Parentheses, computed keys
                    // and defaults nested inside a pattern still allow the operator.
                    let head = if matches!(p.lex.token, "let" | "var" | "const") {
                        p.declarations(true)?;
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
                                || (of && !asynchronous && target == Name("async")))
                        {
                            return Err(p.lex.error("loop assignment target"));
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
                self.condition()?;
                self.lex.expect("{")?;
                return self.scope(false, false, |p| {
                    p.targets.push(("", false));
                    while !p.lex.eat("}")? {
                        if p.lex.eat("case")? {
                            p.expression(0)?;
                            p.lex.expect(":")?;
                        } else if p.lex.eat("default")? {
                            p.lex.expect(":")?;
                        } else {
                            p.statement(false)?;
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
                    self.scope(false, false, |p| {
                        if p.lex.eat("(")? {
                            let mark = p.lex.mark();
                            p.shadowed = p.binding(Role::Binding)?;
                            if let Some(plan) = &mut p.lex.plan {
                                plan.catch_parameter(mark);
                            }
                            p.lex.expect(")")?;
                        }
                        p.block()
                    })?;
                }
                if self.lex.eat("finally")? {
                    self.block()?;
                } else if !caught {
                    return Err(self.lex.error("catch or finally"));
                }
                return Ok(());
            }
            "break" | "continue" | "return" | "throw" => {
                let keyword = self.lex.advance()?;
                if keyword == "return"
                    && !self.context.returning
                    && self.context.owner == Owner::Initializer
                {
                    return Err(self.lex.error("static block statement"));
                }
                if keyword == "throw" && self.lex.line_break {
                    return Err(self.lex.error("throw argument"));
                }
                let argument = !self.lex.line_break && !matches!(self.lex.token, "" | ";" | "}");
                if matches!(keyword, "break" | "continue") {
                    let label = if argument { self.lex.name()? } else { "" };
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
                    self.expression(0)?;
                }
            }
            _ => {
                self.expression(0)?;
            }
        }
        self.end()
    }

    fn binding(&mut self, role: Role) -> Result<bool> {
        let mark = self.lex.mark();
        let binds = match self.lex.token {
            "{" | "[" => {
                let pattern = self.aggregate()?;
                if !pattern.binding() {
                    return Err(self.lex.error("binding pattern"));
                }
                pattern.binds_require
            }
            name if reserved(name) => {
                return Err(self.lex.error("binding identifier"));
            }
            _ => {
                let name = self.lex.name()?;
                if let Some(plan) = &mut self.lex.plan {
                    plan.role(Role::Reference);
                }
                name == "require"
            }
        };
        if let Some(plan) = &mut self.lex.plan {
            plan.pattern(mark, role);
        }
        Ok(binds)
    }

    fn declarations(&mut self, in_loop: bool) -> Result<()> {
        let keyword = self.lex.advance()?;
        let mut first = true;
        loop {
            let pattern = matches!(self.lex.token, "[" | "{");
            let binds = self.binding(if keyword == "var" {
                Role::Var
            } else {
                Role::Lexical
            })?;
            if keyword == "var" {
                self.var_require |= binds;
            } else {
                self.shadowed |= binds;
            }
            let initialized = self.lex.eat("=")?;
            if initialized {
                self.value(1, !in_loop)?;
            }
            if in_loop && matches!(self.lex.token, "of" | "in") {
                if initialized || !first {
                    return Err(self.lex.error("single uninitialized loop binding"));
                }
                return Ok(());
            }
            if !initialized && (pattern || keyword == "const") {
                return Err(self.lex.error("initializer"));
            }
            if !self.lex.eat(",")? {
                return Ok(());
            }
            first = false;
        }
    }

    fn function(&mut self, declaration: bool, asynchronous: bool) -> Result<()> {
        let kind = Kind::method(asynchronous, self.lex.eat("*")?);
        if !declaration && identifier(self.lex.token) {
            return self.scope(false, false, |p| {
                let binds = p.lex.name()? == "require";
                if let Some(plan) = &mut p.lex.plan {
                    plan.role(Role::Fixed);
                }
                p.callable(Owner::Function, kind, binds)
            });
        }
        let binds = declaration && self.lex.name()? == "require";
        if declaration {
            if let Some(plan) = &mut self.lex.plan {
                plan.role(Role::Fixed);
            }
            self.shadowed |= binds;
        }
        self.callable(Owner::Function, kind, binds)
    }

    fn named(&mut self, import: bool) -> Result<()> {
        self.lex.expect("{")?;
        while !self.lex.eat("}")? {
            let mut name = if quoted(self.lex.token) {
                self.lex.advance()?
            } else {
                self.lex.name()?
            };
            if self.lex.eat("as")? {
                name = self.lex.name()?;
            }
            if import && let Some(plan) = &mut self.lex.plan {
                plan.role(Role::Fixed);
            }
            self.shadowed |= import && name == "require";
            if !self.lex.eat(",")? {
                return self.lex.expect("}");
            }
        }
        Ok(())
    }

    fn specifier(&mut self) -> Result<()> {
        if !quoted(self.lex.token) {
            return Err(self.lex.error("module string"));
        }
        let text = self.lex.advance()?;
        self.edges.push(Edge {
            kind: "static",
            path: cook(&text[1..text.len() - 1])?,
        });
        if self.lex.eat("with")? {
            if self.lex.token != "{" || self.aggregate()?.shorthand_default {
                return Err(self.lex.error("import attributes"));
            }
        }
        self.end()
    }

    fn import_expr(&mut self) -> Result<()> {
        if self.lex.eat(".")? {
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
        let argument = self.expression(1)?;
        let mut extra = false;
        while self.lex.eat(",")? && self.lex.token != ")" {
            extra = true;
            self.expression(1)?;
        }
        self.lex.expect(")")?;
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

    fn cover(&mut self, min: u8, allow_in: bool) -> Result<Shape<'a>> {
        let mark = self.lex.mark();
        let mut shape = Other;
        match self.lex.token {
            "(" => shape = self.parentheses(false)?,
            "[" | "{" => shape = Destructure(self.aggregate()?),
            "`" => shape = self.template()?,
            "/" | "/=" => self.lex.regexp()?,
            "<" if self.jsx => {
                let offset = self.lex.offset();
                self.element(offset, self.lex.gap)?;
                self.lex.advance()?;
            }
            "import" => {
                self.lex.advance()?;
                self.import_expr()?;
            }
            "function" | "class" => {
                if let Some(plan) = &mut self.lex.plan {
                    plan.keep_inferred_name(mark);
                }
                if self.lex.advance()? == "class" {
                    self.class(false, true)?;
                } else {
                    self.function(false, false)?;
                }
            }
            "async" => {
                self.lex.advance()?;
                if !self.lex.line_break && self.lex.eat("function")? {
                    if let Some(plan) = &mut self.lex.plan {
                        plan.keep_inferred_name(mark);
                    }
                    self.function(false, true)?;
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
                    let name = self.lex.name()?;
                    if reserved(name) || self.lex.token != "=>" {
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
                    self.expression(16)?;
                    if self.lex.token == "(" {
                        self.arguments()?;
                    }
                }
            }
            "arguments" if self.context.owner == Owner::Initializer => {
                return Err(self.lex.error("class initializer expression"));
            }
            "await" if !self.context.asynchronous() => return Err(self.lex.error("async context")),
            "!" | "~" | "+" | "-" | "++" | "--" | "typeof" | "void" | "delete" | "await" => {
                let op = self.lex.advance()?;
                let operand = self.expression(15)?;
                if matches!(op, "++" | "--") && !operand.simple() {
                    return Err(self.lex.error("update target"));
                }
                if op == "delete" && matches!(operand, PrivateAccess { .. }) {
                    return Err(self.lex.error("deletable property"));
                }
            }
            "yield" => {
                if !matches!(self.context.kind, Kind::Generator | Kind::AsyncGenerator) {
                    return Err(self.lex.error("generator context"));
                }
                self.lex.advance()?;
                let delegated = !self.lex.line_break && self.lex.eat("*")?;
                if delegated
                    || (!self.lex.line_break
                        && !matches!(self.lex.token, ";" | "}" | "" | "," | ")" | "]" | ":"))
                {
                    self.value(1, allow_in)?;
                }
            }
            s if quoted(s) => {
                shape = Literal(&s[1..s.len() - 1]);
                self.lex.advance()?;
            }
            s if identifier(s)
                || s.starts_with(|c: char| c.is_ascii_digit())
                || s.starts_with('.') && s.len() > 1 && s != "..." =>
            {
                self.lex.advance()?;
                if identifier(s) {
                    shape = Name(s);
                    if let Some(plan) = &mut self.lex.plan {
                        plan.role(Role::Reference);
                    }
                }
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
                "(" if matches!(shape, Name("require") | GroupedRequire) => {
                    self.dependency("require")?
                }
                "(" => self.arguments()?,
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
                    self.template()?;
                }
                "++" | "--" if min < 16 && !self.lex.line_break => {
                    if !shape.simple() {
                        return Err(self.lex.error("update target"));
                    }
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
                        return Ok(Other);
                    }
                }
                "?" if min <= 2 => {
                    self.lex.advance()?;
                    self.expression(1)?;
                    self.lex.expect(":")?;
                    self.value(1, allow_in)?;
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
                    self.lex.advance()?;
                    let init = self.lex.mark();
                    let right = if prec == 1 || prec == 13 {
                        prec
                    } else {
                        prec + 1
                    };
                    self.value(right, allow_in)?;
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
                }
            }
            shape = Other;
        }
        Ok(shape)
    }

    fn template(&mut self) -> Result<Shape<'a>> {
        let mut interpolated = false;
        loop {
            let raw = self.lex.rest;
            let mut i = 0;
            loop {
                match raw.as_bytes().get(i) {
                    Some(b'\\') => i += 2,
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
