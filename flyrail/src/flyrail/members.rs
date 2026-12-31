// Keep native class elements in source order. Computed names run in the enclosing context,
// methods introduce functions, and each static block has a separate var environment.
use super::targets::{Pattern, Shape};
use super::{Declaration, Parser, identifier, quoted, reserved};
use crate::emit::Role;
use crate::lexer::{Result, matches_key};
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Kind {
    Plain,
    Get,
    Set,
    Async,
    Generator,
    AsyncGenerator,
}

impl Kind {
    pub(super) fn method(asynchronous: bool, generator: bool) -> Self {
        match (asynchronous, generator) {
            (false, false) => Self::Plain,
            (true, false) => Self::Async,
            (false, true) => Self::Generator,
            (true, true) => Self::AsyncGenerator,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Owner {
    Module,
    Function,
    Method,
    DerivedConstructor,
    Initializer,
}

// Arrows inherit super, arguments and new.target, but not return, yield or await.
#[derive(Clone, Copy)]
pub(super) struct Context {
    pub owner: Owner,
    pub kind: Kind,
    pub returning: bool,
    // A parenthesized expression may turn out to be an arrow parameter list.
    // Restoring the enclosing context also hides suspensions in nested functions.
    pub last_suspend: usize,
}

impl Context {
    pub const MODULE: Self = Self {
        owner: Owner::Module,
        kind: Kind::Async,
        returning: false,
        last_suspend: 0,
    };
    const INITIALIZER: Self = Self {
        owner: Owner::Initializer,
        kind: Kind::Plain,
        returning: false,
        last_suspend: 0,
    };

    pub fn asynchronous(self) -> bool {
        matches!(self.kind, Kind::Async | Kind::AsyncGenerator)
    }
}

#[derive(Default)]
pub(super) struct PrivateScope<'a> {
    names: HashMap<&'a str, (bool, Kind)>,
    uses: Vec<(&'a str, usize)>,
}

impl<'a> PrivateScope<'a> {
    fn declare(&mut self, name: &'a str, is_static: bool, kind: Kind) -> Result<()> {
        if name == "constructor" {
            return Err("invalid private name #constructor".into());
        }
        if let Some((old_static, old)) = self.names.insert(name, (is_static, kind)) {
            if is_static != old_static
                || !matches!((old, kind), (Kind::Get, Kind::Set) | (Kind::Set, Kind::Get))
            {
                return Err(format!("duplicate private name #{name}"));
            }
            // Both halves are now present. No third declaration is legal.
            self.names.insert(name, (is_static, Kind::Plain));
        }
        Ok(())
    }
}

fn key_is(name: &str, expected: &str) -> Result<bool> {
    let raw = if quoted(name) {
        &name[1..name.len() - 1]
    } else {
        name
    };
    matches_key(raw, expected)
}

struct Member<'a> {
    name: &'a str,
    kind: Kind,
    private: bool,
}

impl<'a> Parser<'a> {
    fn private_name(&mut self) -> Result<&'a str> {
        self.lex.expect("#")?;
        if !self.lex.gap.is_empty() {
            return Err(self.lex.error("adjacent private name"));
        }
        let name = self.lex.name()?;
        Ok(self.lex.canonical(name))
    }

    pub(super) fn private_use(&mut self) -> Result<()> {
        let at = self.lex.offset();
        let name = self.private_name()?;
        let scope = self
            .private
            .last_mut()
            .ok_or_else(|| format!("private name outside class at byte {at}"))?;
        if !scope.names.contains_key(name) {
            scope.uses.push((name, at));
        }
        Ok(())
    }

    pub(super) fn class(&mut self, decl: Declaration) -> Result<()> {
        let declaration = decl != Declaration::Expression;
        let start = self.lex.mark();
        let mut pure = true;
        let mut base = None;
        let mut body = 0..0;
        let named = !matches!(self.lex.token, "extends" | "{");
        if !declaration
            && !named
            && let Some(plan) = &mut self.lex.plan
        {
            plan.keep_inferred_name(start - 1);
        }
        if !named && declaration && decl != Declaration::Default {
            return Err(self.lex.error("class name"));
        }
        let mut binds = false;
        let mut outer = None;
        if declaration && named {
            let at = self.lex.offset();
            let name = self.lex.binding_name()?;
            binds = name == "require";
            self.declare(name, decl, Role::Class, at)?;
            if let Some(plan) = &mut self.lex.plan {
                plan.role(Role::Class);
                if plan.link.is_some() && decl != Declaration::Nested {
                    outer = Some((name, at));
                }
            }
            self.shadowed |= binds;
        }
        self.scope(false, binds, |p| {
            if let Some((name, at)) = outer {
                p.lex.plan.as_mut().unwrap().class_expression(name, at);
            }
            if !declaration && named {
                p.shadowed = p.lex.binding_name()? == "require";
                if let Some(plan) = &mut p.lex.plan {
                    plan.role(Role::Class);
                }
            }
            let derived = p.lex.eat("extends")?;
            if derived {
                if matches!(
                    p.lex.token,
                    "!" | "~"
                        | "+"
                        | "-"
                        | "++"
                        | "--"
                        | "typeof"
                        | "void"
                        | "delete"
                        | "await"
                        | "yield"
                ) {
                    return Err(p.lex.error("class heritage"));
                }
                // Only a bare name can be resolved without running user code. A complex
                // expression can even leak a closure over the class's inner binding.
                match p.expression(15)? {
                    Shape::Name(name) => base = Some(name),
                    _ => pure = false,
                }
            }
            p.lex.expect("{")?;
            body.start = p.lex.mark();
            p.private.push(PrivateScope::default());
            let mut constructor = false;
            while !p.lex.eat("}")? {
                if !p.lex.eat(";")? {
                    p.class_element(derived, &mut constructor, &mut pure)?;
                }
            }
            if outer.is_some() {
                body.end = p.lex.mark() - 1;
            }
            // Private declarations can follow a use, including a use in a nested class.
            let scope = p.private.pop().unwrap();
            for (name, at) in scope.uses {
                if scope.names.contains_key(name) {
                    continue;
                }
                if let Some(parent) = p.private.last_mut() {
                    parent.uses.push((name, at));
                } else {
                    return Err(format!("undeclared private name #{name} at byte {at}"));
                }
            }
            Ok(())
        })?;
        if let Some((name, at)) = outer {
            let plan = self.lex.plan.as_mut().unwrap();
            plan.generated(";", at);
            if pure {
                let records = plan.link.as_mut().unwrap();
                records.classes.push(crate::linker::Class {
                    name: name.to_owned(),
                    base: base.map(str::to_owned),
                    written: false,
                    part: records.removable.len(),
                    body,
                });
                plan.removable(start - 1);
            }
        }
        Ok(())
    }

    fn class_element(
        &mut self,
        derived: bool,
        constructor: &mut bool,
        pure: &mut bool,
    ) -> Result<()> {
        let mut is_static = false;
        let member = if self.lex.eat("static")? {
            if self.lex.token == "{" {
                *pure = false;
                let previous = self.context;
                self.context = Context::INITIALIZER;
                self.scope(true, false, Self::block_contents)?;
                self.context = previous;
                return Ok(());
            }
            if self.key_start() || self.lex.token == "*" {
                is_static = true;
                self.member(true)?
            } else {
                Member {
                    name: "static",
                    kind: Kind::Plain,
                    private: false,
                }
            }
        } else {
            self.member(true)?
        };
        let Member {
            name,
            kind,
            private,
        } = member;
        *pure &= !name.is_empty();
        if private {
            self.private
                .last_mut()
                .unwrap()
                .declare(name, is_static, kind)?;
        } else if is_static && key_is(name, "prototype")? {
            return Err("static prototype is forbidden".into());
        }
        if self.lex.token == "(" {
            let mut owner = Owner::Method;
            if !is_static && key_is(name, "constructor")? {
                if kind != Kind::Plain || *constructor {
                    return Err("invalid or duplicate constructor".into());
                }
                *constructor = true;
                if derived {
                    owner = Owner::DerivedConstructor;
                }
            }
            return self.callable(owner, kind, false);
        }
        if kind != Kind::Plain || key_is(name, "constructor")? {
            return Err(self.lex.error("method parameters"));
        }
        if self.lex.eat("=")? {
            *pure &= !is_static;
            let previous = self.context;
            self.context = Context::INITIALIZER;
            self.expression(1)?;
            self.context = previous;
        }
        self.end()
    }

    fn key_start(&self) -> bool {
        let token = self.lex.token;
        identifier(token)
            || quoted(token)
            || matches!(token, "[" | "#")
            || token.starts_with(|c: char| c.is_ascii_digit())
            || (token.starts_with('.') && token.len() > 1 && token != "...")
    }

    // Contextual modifiers are ordinary property names when followed by `(`, `=` or `:`.
    fn member(&mut self, class: bool) -> Result<Member<'a>> {
        let mut kind = Kind::Plain;
        if matches!(self.lex.token, "get" | "set" | "async") {
            let first = self.lex.advance()?;
            if first == "async" && self.lex.line_break
                || !(self.key_start() || first == "async" && self.lex.token == "*")
            {
                return Ok(Member {
                    name: first,
                    kind,
                    private: false,
                });
            }
            kind = match first {
                "get" => Kind::Get,
                "set" => Kind::Set,
                _ => Kind::method(true, self.lex.eat("*")?),
            };
        } else if self.lex.eat("*")? {
            kind = Kind::Generator;
        }
        if !self.key_start() {
            return Err(self.lex.error("property name"));
        }
        let private = self.lex.token == "#";
        let name = if private {
            if !class {
                return Err(self.lex.error("public property name"));
            }
            self.private_name()?
        } else if self.lex.eat("[")? {
            let mark = self.lex.mark();
            self.expression(1)?;
            if let Some(plan) = &mut self.lex.plan {
                plan.initializer(mark);
            }
            self.lex.expect("]")?;
            ""
        } else {
            self.lex.advance()?
        };
        Ok(Member {
            name,
            kind,
            private,
        })
    }

    // In a declaration we already know this is a binding pattern. Record the names as
    // we consume them, without collecting reads in computed keys or default expressions.
    pub(super) fn binding(&mut self, role: Role, decl: Declaration) -> Result<bool> {
        let object = self.lex.token == "{";
        if !object && self.lex.token != "[" {
            let at = self.lex.offset();
            let name = self.lex.name()?;
            return self.bind_name(name, role, decl, at);
        }
        self.lex.advance()?;
        let close = if object { "}" } else { "]" };
        let mut binds = false;
        while !self.lex.eat(close)? {
            if !object && self.lex.eat(",")? {
                continue;
            }
            if self.lex.eat("...")? {
                if object && !identifier(self.lex.token) {
                    return Err(self.lex.error("object rest binding"));
                }
                binds |= self.binding(role, decl)?;
                self.lex.expect(close)?;
                break;
            }
            if object {
                let at = self.lex.offset();
                let key = self.member(false)?;
                if key.kind != Kind::Plain {
                    return Err(self.lex.error("binding property"));
                }
                if self.lex.eat(":")? {
                    binds |= self.binding(role, decl)?;
                } else {
                    if let Some(plan) = &mut self.lex.plan {
                        plan.shorthand();
                    }
                    binds |= self.bind_name(key.name, role, decl, at)?;
                }
            } else {
                binds |= self.binding(role, decl)?;
            }
            if self.lex.eat("=")? {
                self.expression(1)?;
            }
            if !self.separator(close)? {
                self.lex.expect(close)?;
                break;
            }
        }
        Ok(binds)
    }

    fn bind_name(
        &mut self,
        name: &'a str,
        role: Role,
        decl: Declaration,
        at: usize,
    ) -> Result<bool> {
        let expected = || format!("expected binding identifier at byte {at}");
        if !identifier(name) {
            return Err(expected());
        }
        let name = self.lex.canonical(name);
        if reserved(name) {
            return Err(expected());
        }
        self.declare(name, decl, role, at)?;
        if let Some(plan) = &mut self.lex.plan {
            plan.role(role);
        }
        Ok(name == "require")
    }

    pub(super) fn object_member(&mut self, seen_proto: &mut bool) -> Result<Pattern> {
        let Member { name, kind, .. } = self.member(false)?;
        if kind != Kind::Plain || self.lex.token == "(" {
            self.callable(Owner::Method, kind, false)?;
            let mut item = Pattern::INVALID;
            item.effect = name.is_empty();
            return Ok(item);
        }
        if self.lex.eat(":")? {
            let value = self.cover(1, true)?;
            let mut item = value.item();
            item.effect |= name.is_empty() || !value.pure();
            if key_is(name, "__proto__")? {
                item.pattern_only |= *seen_proto;
                *seen_proto = true;
            }
            return Ok(item);
        }
        if !identifier(name) {
            return Err(self.lex.error("property value"));
        }
        let name = self.reference(name)?;
        if let Some(plan) = &mut self.lex.plan {
            plan.shorthand();
        }
        let mut item = Shape::Name(name).item();
        item.effect = true;
        if self.lex.eat("=")? {
            item.pattern_only = true;
            let mark = self.lex.mark();
            self.expression(1)?;
            if let Some(plan) = &mut self.lex.plan {
                plan.initializer(mark);
            }
        }
        Ok(item)
    }

    pub(super) fn callable(&mut self, owner: Owner, kind: Kind, binds: bool) -> Result<()> {
        let previous = self.context;
        self.context = Context {
            owner,
            kind: Kind::Plain,
            returning: true,
            last_suspend: 0,
        };
        self.scope(true, binds, |p| {
            p.lex.expect("(")?;
            let mut count = 0;
            let mut simple = true;
            while !p.lex.eat(")")? {
                let rest = p.lex.eat("...")?;
                simple &= !rest && identifier(p.lex.token);
                if rest && kind == Kind::Set {
                    return Err(p.lex.error("single setter parameter"));
                }
                p.shadowed |= p.binding(Role::Binding, Declaration::Nested)?;
                count += 1;
                if !rest && p.lex.eat("=")? {
                    simple = false;
                    p.expression(1)?;
                }
                if rest || !p.separator(")")? {
                    p.lex.expect(")")?;
                    break;
                }
            }
            if (kind == Kind::Get && count != 0) || (kind == Kind::Set && count != 1) {
                return Err(p.lex.error("accessor parameter count"));
            }
            p.context.kind = kind;
            p.function_body(simple)
        })?;
        self.context = previous;
        Ok(())
    }
}
