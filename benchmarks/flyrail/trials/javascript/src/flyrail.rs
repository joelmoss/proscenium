// Parser trial: can we discover dependencies in one pass without retaining an AST?
use crate::Edge;
use crate::emit::{Plan, Role};
mod jsx;
use crate::lexer::{Lexer, Result, cook, identifier};

pub fn parse(source: &str, jsx: bool) -> Result<Vec<Edge<'_>>> {
    Ok(program(source, jsx, false)?.edges)
}

pub fn transform(source: &str, jsx: bool) -> Result<Box<Plan<'_>>> {
    let mut plan = program(source, jsx, true)?.lex.plan.unwrap();
    plan.resolve();
    Ok(plan)
}

fn program(source: &str, jsx: bool, emit: bool) -> Result<Parser<'_>> {
    let mut parser = Parser {
        lex: Lexer::new(source)?,
        jsx,
        edges: Vec::new(),
        shadowed: false,
        var_require: false,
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
}

// Parenthesized expressions may become arrow parameters. Retain only the facts needed
// to identify a literal argument or a binding of the one name that matters for calls.
#[derive(Clone, Copy, PartialEq)]
enum Shape<'a> {
    Literal(&'a str),
    Require,
    PatternWithRequire,
    Other,
}
use Shape::*;

impl Shape<'_> {
    fn binds(self) -> bool {
        matches!(self, Require | PatternWithRequire)
    }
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
            plan.enter(function);
        }
        let start = self.edges.len();
        let outer = std::mem::replace(&mut self.shadowed, binds);
        let var = self.var_require;
        if function {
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
                let default = self.lex.eat("default")?;
                if default && self.lex.eat("function")? {
                    return self.function(false);
                }
                return self.statement(false);
            }
            "import" if module => {
                self.lex.advance()?;
                if matches!(self.lex.token, "(" | ".") {
                    self.import_expr()?;
                    self.tail(Other, 0, self.lex.mark())?;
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
            "function" => {
                self.lex.advance()?;
                return self.function(true);
            }
            "const" | "let" | "var" => self.declarations(false)?,
            "if" | "while" => {
                let branch = self.lex.advance()? == "if";
                self.condition()?;
                self.statement(false)?;
                if branch && self.lex.eat("else")? {
                    self.statement(false)?;
                }
                return Ok(());
            }
            "do" => {
                self.lex.advance()?;
                self.statement(false)?;
                self.lex.expect("while")?;
                self.condition()?;
                self.lex.eat(";")?;
                return Ok(());
            }
            label if identifier(label) && self.lex.rest.trim_start().starts_with(':') => {
                self.lex.advance()?;
                self.lex.expect(":")?;
                return self.statement(false);
            }
            "for" => {
                self.lex.advance()?;
                self.lex.expect("(")?;
                return self.scope(false, false, |p| {
                    if matches!(p.lex.token, "let" | "var" | "const") {
                        p.declarations(true)?;
                    } else if p.lex.token != ";" {
                        p.expression(0)?;
                    }
                    if p.lex.eat("of")? || p.lex.eat("in")? {
                        p.expression(0)?;
                    } else if p.lex.eat(";")? {
                        if p.lex.token != ";" {
                            p.expression(0)?;
                        }
                        p.lex.expect(";")?;
                        if p.lex.token != ")" {
                            p.expression(0)?;
                        }
                    }
                    p.lex.expect(")")?;
                    p.statement(false)
                });
            }
            "switch" => {
                self.lex.advance()?;
                self.condition()?;
                self.lex.expect("{")?;
                return self.scope(false, false, |p| {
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
                    Ok(())
                });
            }
            "try" => {
                self.lex.advance()?;
                self.block()?;
                let caught = self.lex.eat("catch")?;
                if caught {
                    self.scope(false, false, |p| {
                        let mark = p.lex.mark();
                        p.shadowed = p.lex.token == "(" && p.list("(", ")")?;
                        if let Some(plan) = &mut p.lex.plan {
                            plan.catch_parameter(mark);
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
                if keyword == "throw" && self.lex.line_break {
                    return Err(self.lex.error("throw argument"));
                }
                if !self.lex.line_break && !matches!(self.lex.token, "" | ";" | "}") {
                    if matches!(keyword, "break" | "continue") {
                        // Statement labels have a separate namespace from lexical bindings.
                        self.lex.name()?;
                    } else {
                        self.expression(0)?;
                    }
                }
            }
            _ => {
                self.expression(0)?;
            }
        }
        self.end()
    }

    fn declarations(&mut self, in_loop: bool) -> Result<()> {
        let keyword = self.lex.advance()?;
        loop {
            let mark = self.lex.mark();
            let binds = match self.lex.token {
                "{" => self.object()?,
                "[" => self.list("[", "]")?,
                _ => {
                    let name = self.lex.name()?;
                    if let Some(plan) = &mut self.lex.plan {
                        plan.role(Role::Reference);
                    }
                    name == "require"
                }
            };
            if let Some(plan) = &mut self.lex.plan {
                plan.pattern(mark, keyword == "var");
            }
            if keyword == "var" {
                self.var_require |= binds;
            } else {
                self.shadowed |= binds;
            }
            if self.lex.eat("=")? {
                self.expression(1)?;
            } else if keyword == "const" && !(in_loop && matches!(self.lex.token, "of" | "in")) {
                return Err(self.lex.error("const initializer"));
            }
            if !self.lex.eat(",")? {
                return Ok(());
            }
        }
    }

    fn function(&mut self, declaration: bool) -> Result<()> {
        self.lex.eat("*")?;
        if !declaration && identifier(self.lex.token) {
            return self.scope(false, false, |p| {
                let binds = p.lex.name()? == "require";
                if let Some(plan) = &mut p.lex.plan {
                    plan.role(Role::Fixed);
                }
                p.method(binds)
            });
        }
        let binds = declaration && self.lex.name()? == "require";
        if declaration {
            if let Some(plan) = &mut self.lex.plan {
                plan.role(Role::Fixed);
            }
            self.shadowed |= binds;
        }
        self.method(binds)
    }

    fn method(&mut self, binds: bool) -> Result<()> {
        self.scope(true, binds, |p| {
            let mark = p.lex.mark();
            let params = p.list("(", ")")?;
            if let Some(plan) = &mut p.lex.plan {
                plan.pattern(mark, false);
            }
            p.shadowed |= params;
            p.block()
        })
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
            self.object()?;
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
    fn list(&mut self, open: &str, close: &str) -> Result<bool> {
        self.lex.expect(open)?;
        let mut binds = false;
        while !self.lex.eat(close)? {
            if open == "[" && self.lex.eat(",")? {
                continue;
            }
            self.lex.eat("...")?;
            binds |= self.expression(1)?.binds();
            if !self.lex.eat(",")? {
                self.lex.expect(close)?;
                break;
            }
        }
        Ok(binds)
    }

    fn object(&mut self) -> Result<bool> {
        self.lex.expect("{")?;
        let mut binds = false;
        while !self.lex.eat("}")? {
            if self.lex.eat("...")? {
                binds |= self.expression(1)?.binds();
            } else {
                let key = if self.lex.eat("[")? {
                    let mark = self.lex.mark();
                    self.expression(0)?;
                    if let Some(plan) = &mut self.lex.plan {
                        plan.initializer(mark);
                    }
                    self.lex.expect("]")?;
                    ""
                } else if identifier(self.lex.token)
                    || quoted(self.lex.token)
                    || self.lex.token.starts_with(|c: char| c.is_ascii_digit())
                {
                    self.lex.advance()?
                } else {
                    return Err(self.lex.error("object key"));
                };
                if self.lex.eat(":")? {
                    binds |= self.expression(1)?.binds();
                } else if self.lex.token == "(" {
                    self.method(false)?;
                } else {
                    binds |= key == "require";
                    if let Some(plan) = &mut self.lex.plan {
                        plan.shorthand();
                    }
                    if self.lex.eat("=")? {
                        let mark = self.lex.mark();
                        self.expression(1)?;
                        if let Some(plan) = &mut self.lex.plan {
                            plan.initializer(mark);
                        }
                    }
                }
            }
            if !self.lex.eat(",")? {
                self.lex.expect("}")?;
                break;
            }
        }
        Ok(binds)
    }

    // Only ')' followed by '=>' tells us these were parameters, not ordinary expressions.
    // A binding also shadows calls in earlier default values in that parameter list.
    fn parentheses(&mut self) -> Result<Shape<'a>> {
        let start = self.edges.len();
        self.lex.expect("(")?;
        let mut single = Other;
        let mut binds = false;
        let mut count = 0;
        while !self.lex.eat(")")? {
            self.lex.eat("...")?;
            single = self.expression(1)?;
            binds |= single.binds();
            count += 1;
            if !self.lex.eat(",")? {
                self.lex.expect(")")?;
                break;
            }
        }
        if self.lex.token == "=>" && binds {
            self.remove_shadowed(start);
            return Ok(PatternWithRequire);
        }
        Ok(if count == 1 { single } else { Other })
    }

    fn expression(&mut self, min: u8) -> Result<Shape<'a>> {
        let mark = self.lex.mark();
        let mut shape = Other;
        match self.lex.token {
            "(" => shape = self.parentheses()?,
            "[" => {
                if self.list("[", "]")? {
                    shape = PatternWithRequire;
                }
            }
            "{" => {
                if self.object()? {
                    shape = PatternWithRequire;
                }
            }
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
            "function" => {
                if let Some(plan) = &mut self.lex.plan {
                    plan.keep_inferred_name(mark);
                }
                self.lex.advance()?;
                self.function(false)?;
            }
            "async" => {
                self.lex.advance()?;
                if self.lex.eat("function")? {
                    if let Some(plan) = &mut self.lex.plan {
                        plan.keep_inferred_name(mark);
                    }
                    self.function(false)?;
                } else if self.lex.token == "(" {
                    let params = self.parentheses()?;
                    if self.lex.token == "=>" {
                        shape = params;
                    }
                } else if identifier(self.lex.token) {
                    if self.lex.name()? == "require" {
                        shape = Require;
                    }
                    if let Some(plan) = &mut self.lex.plan {
                        plan.role(Role::Reference);
                    }
                }
            }
            "!" | "~" | "+" | "-" | "++" | "--" | "new" | "typeof" | "void" | "delete"
            | "await" => {
                self.lex.advance()?;
                self.expression(15)?;
            }
            "yield" => {
                self.lex.advance()?;
                self.lex.eat("*")?;
                if !self.lex.line_break && !matches!(self.lex.token, ";" | "}" | "") {
                    self.expression(1)?;
                }
            }
            "require" => {
                self.lex.advance()?;
                if let Some(plan) = &mut self.lex.plan {
                    plan.role(Role::Reference);
                }
                shape = Require;
            }
            s if quoted(s) => {
                shape = Literal(&s[1..s.len() - 1]);
                self.lex.advance()?;
            }
            s if identifier(s)
                || s.starts_with(|c: char| c.is_ascii_digit())
                || s.starts_with('.') && s.len() > 1 =>
            {
                self.lex.advance()?;
                if identifier(s)
                    && let Some(plan) = &mut self.lex.plan
                {
                    plan.role(Role::Reference);
                }
            }
            _ => return Err(self.lex.error("expression")),
        }
        self.tail(shape, min, mark)
    }

    fn tail(&mut self, mut shape: Shape<'a>, min: u8, mark: usize) -> Result<Shape<'a>> {
        loop {
            match self.lex.token {
                "(" if shape == Require => self.dependency("require")?,
                "(" => {
                    self.list("(", ")")?;
                }
                "." => {
                    self.lex.advance()?;
                    self.lex.name()?;
                }
                "?." => {
                    self.lex.advance()?;
                    if !matches!(self.lex.token, "[" | "(") {
                        self.lex.name()?;
                    }
                }
                "[" => {
                    self.lex.advance()?;
                    self.expression(0)?;
                    self.lex.expect("]")?;
                }
                "`" => {
                    self.template()?;
                }
                "++" | "--" if !self.lex.line_break => {
                    self.lex.advance()?;
                }
                "=>" if min <= 1 => {
                    if let Some(plan) = &mut self.lex.plan {
                        plan.keep_inferred_name(mark);
                    }
                    self.lex.advance()?;
                    self.scope(true, shape.binds(), |p| {
                        if let Some(plan) = &mut p.lex.plan {
                            plan.parameters(mark);
                        }
                        if p.lex.token == "{" {
                            p.block()
                        } else {
                            p.expression(1).map(|_| ())
                        }
                    })?;
                    if min > 0 {
                        return Ok(Other);
                    }
                }
                "?" if min <= 2 => {
                    self.lex.advance()?;
                    self.expression(1)?;
                    self.lex.expect(":")?;
                    self.expression(1)?;
                }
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
                    self.lex.advance()?;
                    let init = self.lex.mark();
                    self.expression(if prec == 1 || prec == 13 {
                        prec
                    } else {
                        prec + 1
                    })?;
                    if op == "="
                        && let Some(plan) = &mut self.lex.plan
                    {
                        plan.initializer(init);
                    }
                    if op == "=" && shape.binds() {
                        return Ok(PatternWithRequire);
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
