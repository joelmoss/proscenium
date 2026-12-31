// File-local ESM checks. Resolving star exports and checking the exports of a dependency
// require a linked graph, not a second pass over the source.
use super::{Parser, identifier, quoted, reserved};
use crate::Edge;
use crate::emit::Role;
use crate::lexer::{Result, cook};
use crate::linker::{Binding, Records};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Declaration {
    Nested,
    Local,
    Exported,
    Default,
    Expression,
}

// A lexical name belongs to one block. A var must not conflict with a lexical
// declaration in any block it crosses on the way to its function, in either order.
// Keep the maps for sibling blocks, but don't allocate for empty scopes.
#[derive(Default)]
pub(super) struct Blocks<'a> {
    levels: Vec<HashMap<&'a str, Role>>,
    pub active: std::ops::Range<usize>,
}

impl<'a> Blocks<'a> {
    pub fn leave(&mut self) {
        self.active.end -= 1;
        if let Some(names) = self.levels.get_mut(self.active.end) {
            names.clear();
        }
    }

    fn declare(&mut self, name: &'a str, role: Role, at: usize) -> Result<()> {
        if self.active.is_empty() {
            return Ok(());
        }
        if self.levels.len() < self.active.end {
            self.levels.resize_with(self.active.end, HashMap::new);
        }
        if role == Role::Var {
            for names in &mut self.levels[self.active.clone()] {
                // Only a simple catch parameter permits a var with the same name.
                if !matches!(
                    *names.entry(name).or_insert(role),
                    Role::Var | Role::Binding
                ) {
                    return Err(format!("conflicting var {name} at byte {at}"));
                }
            }
        } else if self.levels[self.active.end - 1]
            .insert(name, role)
            .is_some()
        {
            return Err(format!("duplicate block binding {name} at byte {at}"));
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Module<'a> {
    // Only var declarations may repeat at module scope.
    locals: HashMap<&'a str, bool>,
    exports: HashSet<Cow<'a, str>>,
    default_export: bool,
    pending: Vec<(&'a str, usize)>,
}

impl<'a> Module<'a> {
    fn export(&mut self, name: Cow<'a, str>, at: usize) -> Result<()> {
        // A module with only a default export needs no export-name allocation.
        let duplicate = if name == "default" {
            std::mem::replace(&mut self.default_export, true)
        } else {
            !self.exports.insert(name)
        };
        if duplicate {
            return Err(format!("duplicate export at byte {at}"));
        }
        Ok(())
    }

    pub(super) fn declare(
        &mut self,
        name: &'a str,
        decl: Declaration,
        var: bool,
        at: usize,
    ) -> Result<()> {
        if matches!(decl, Declaration::Nested | Declaration::Expression) {
            return Ok(());
        }
        if let Some(previous_var) = self.locals.insert(name, var)
            && !(previous_var && var)
        {
            return Err(format!("duplicate module binding {name} at byte {at}"));
        }
        if decl == Declaration::Exported {
            // An exported string can spell the same name with different escapes.
            self.export(cook(name)?, at)?;
        }
        Ok(())
    }

    pub(super) fn finish(&self) -> Result<()> {
        for &(name, at) in &self.pending {
            if quoted(name) || !self.locals.contains_key(name) {
                return Err(format!("missing local export {name} at byte {at}"));
            }
        }
        Ok(())
    }
}

fn spelling(token: &str) -> Result<Cow<'_, str>> {
    cook(if quoted(token) {
        &token[1..token.len() - 1]
    } else {
        token
    })
}

impl<'a> Parser<'a> {
    pub(super) fn records(&mut self) -> Option<&mut Records> {
        self.lex.plan.as_mut()?.link.as_deref_mut()
    }

    pub(super) fn declare(
        &mut self,
        name: &'a str,
        decl: Declaration,
        role: Role,
        at: usize,
    ) -> Result<()> {
        self.blocks.declare(name, role, at)?;
        if decl == Declaration::Exported
            && matches!(role, Role::Var | Role::Lexical)
            && let Some(plan) = &mut self.lex.plan
        {
            // An earlier var may already have declared the same export.
            plan.preserve_export(name);
        }
        if matches!(decl, Declaration::Exported | Declaration::Default)
            && let Some(records) = self.records()
        {
            let key = if decl == Declaration::Default {
                "default".into()
            } else {
                spelling(name)?.into_owned()
            };
            records.exports.insert(key, Binding::Local(name.to_owned()));
        }
        self.module.declare(name, decl, role == Role::Var, at)
    }

    // ModuleExportName can be a keyword or a string. A local import must be a binding
    // identifier even when the external name is a string or a reserved word.
    fn external_name(&mut self) -> Result<&'a str> {
        if quoted(self.lex.token) {
            self.lex.advance()
        } else {
            self.lex.name()
        }
    }

    fn import_binding(&mut self, imported: Option<&str>) -> Result<()> {
        let at = self.lex.offset();
        let name = self.lex.name()?;
        self.bind_import(name, at, Role::Lexical, imported)
    }

    fn bind_import(
        &mut self,
        name: &'a str,
        at: usize,
        mut role: Role,
        imported: Option<&str>,
    ) -> Result<()> {
        let expected = || format!("expected import alias at byte {at}");
        if quoted(name) {
            return Err(expected());
        }
        let name = self.lex.canonical(name);
        if reserved(name) {
            return Err(expected());
        }
        self.module.declare(name, Declaration::Local, false, at)?;
        if let Some(records) = self.records() {
            let dep = records.requests.len();
            let binding = match imported {
                Some(key) => Binding::Named(dep, spelling(key)?.into_owned()),
                None => Binding::Namespace(dep),
            };
            records.imports.insert(name.to_owned(), binding);
            role = Role::Import;
        }
        self.shadowed |= name == "require";
        if let Some(plan) = &mut self.lex.plan {
            plan.role(role);
        }
        Ok(())
    }

    pub(super) fn import_declaration(&mut self) -> Result<()> {
        if quoted(self.lex.token) {
            return self.specifier();
        }
        if identifier(self.lex.token) {
            self.import_binding(Some("default"))?;
            if !self.lex.eat(",")? {
                self.lex.expect("from")?;
                return self.specifier();
            }
        }
        if self.lex.eat("*")? {
            self.lex.expect("as")?;
            self.import_binding(None)?;
        } else {
            self.lex.expect("{")?;
            while !self.lex.eat("}")? {
                let at = self.lex.offset();
                let name = self.external_name()?;
                if self.lex.eat("as")? {
                    spelling(name)?;
                    self.import_binding(Some(name))?;
                } else {
                    // Without an alias this token is also the external name.
                    self.bind_import(name, at, Role::Fixed, Some(name))?;
                }
                if !self.separator("}")? {
                    self.lex.expect("}")?;
                    break;
                }
            }
        }
        self.lex.expect("from")?;
        self.specifier()
    }

    fn export_list(&mut self) -> Result<()> {
        // Only the `from` after the closing brace tells us whether these are local reads.
        let start = self.module.pending.len();
        let mut keys = Vec::new();
        while !self.lex.eat("}")? {
            let at = self.lex.offset();
            let name = self.external_name()?;
            let local = if quoted(name) {
                name
            } else {
                self.lex.canonical(name)
            };
            self.module.pending.push((local, at));
            let public = if self.lex.eat("as")? {
                spelling(name)?;
                self.external_name()?
            } else {
                name
            };
            let key = spelling(public)?;
            if self.records().is_some() {
                keys.push(key.to_string());
            }
            self.module.export(key, at)?;
            if !self.separator("}")? {
                self.lex.expect("}")?;
                break;
            }
        }
        let forward = self.lex.eat("from")?;
        if let Some(records) = self.lex.plan.as_mut().and_then(|p| p.link.as_deref_mut()) {
            for (key, &(local, _)) in keys.into_iter().zip(&self.module.pending[start..]) {
                let binding = if forward {
                    Binding::Named(records.requests.len(), spelling(local)?.into_owned())
                } else {
                    Binding::Local(local.to_owned())
                };
                records.exports.insert(key, binding);
            }
        }
        if forward {
            self.module.pending.truncate(start);
            self.specifier()
        } else {
            if let Some(plan) = &mut self.lex.plan {
                for &(name, _) in &self.module.pending[start..] {
                    plan.preserve_export(name);
                }
            }
            self.end()
        }
    }

    pub(super) fn export_declaration(&mut self) -> Result<()> {
        let start = self.lex.mark();
        self.lex.expect("export")?;
        if matches!(self.lex.token, "*" | "{") {
            if self.lex.advance()? == "*" {
                if self.lex.eat("as")? {
                    let at = self.lex.offset();
                    let name = spelling(self.external_name()?)?;
                    if let Some(records) = self.records() {
                        records
                            .exports
                            .insert(name.to_string(), Binding::Namespace(records.requests.len()));
                    }
                    self.module.export(name, at)?;
                } else if let Some(records) = self.records() {
                    records.stars.push(records.requests.len());
                }
                self.lex.expect("from")?;
                self.specifier()?;
            } else {
                self.export_list()?;
            }
            if let Some(plan) = &mut self.lex.plan
                && plan.link.is_some()
            {
                plan.erase_from(start);
            }
            return Ok(());
        }
        let at = self.lex.offset();
        let default = self.lex.eat("default")?;
        if let Some(plan) = &mut self.lex.plan
            && plan.link.is_some()
        {
            plan.erase_from(start);
        }
        let decl = if default {
            self.module.export(Cow::Borrowed("default"), at)?;
            Declaration::Default
        } else {
            Declaration::Exported
        };
        match self.lex.token {
            "class" => {
                self.lex.advance()?;
                let anonymous = default && matches!(self.lex.token, "extends" | "{");
                if anonymous
                    && let Some(plan) = &mut self.lex.plan
                    && plan.link.is_some()
                {
                    plan.anonymous_class(at);
                }
                self.class(decl)?;
                if anonymous
                    && let Some(plan) = &mut self.lex.plan
                    && plan.link.is_some()
                {
                    plan.generated("}.default;", at);
                }
                Ok(())
            }
            "function" => {
                self.lex.advance()?;
                self.function(decl, false)
            }
            "async" if self.async_declaration()? => {
                self.lex.advance()?;
                self.lex.expect("function")?;
                self.function(decl, true)
            }
            "const" | "let" | "var" if !default => {
                self.declarations(false, decl)?;
                self.end()
            }
            _ if default => {
                if let Some(plan) = &mut self.lex.plan
                    && plan.link.is_some()
                {
                    plan.anonymous_default(at, false);
                }
                let pure = self.expression(1)?.pure();
                if let Some(plan) = &mut self.lex.plan
                    && plan.link.is_some()
                {
                    plan.generated("}.default", at);
                    if pure {
                        plan.removable(start);
                    }
                }
                self.end()
            }
            _ => Err(self.lex.error("export declaration")),
        }
    }

    fn specifier(&mut self) -> Result<()> {
        if !quoted(self.lex.token) {
            return Err(self.lex.error("module string"));
        }
        let token = self.lex.advance()?;
        if let Some(plan) = &mut self.lex.plan
            && plan.native
        {
            plan.specifier(&token[1..token.len() - 1]);
        } else {
            let path = spelling(token)?;
            if let Some(records) = self.records() {
                records.requests.push(path.to_string());
            }
            self.edges.push(Edge {
                kind: "static",
                path,
            });
        }
        if self.lex.eat("with")? {
            if self
                .lex
                .plan
                .as_ref()
                .is_some_and(|p| p.native || p.link.is_some())
            {
                return Err("import attributes need a loader".into());
            }
            self.lex.expect("{")?;
            let mut keys = HashSet::new();
            while !self.lex.eat("}")? {
                let at = self.lex.offset();
                if !keys.insert(spelling(self.external_name()?)?) {
                    return Err(format!("duplicate import attribute at byte {at}"));
                }
                self.lex.expect(":")?;
                if !quoted(self.lex.token) {
                    return Err(self.lex.error("import attribute string"));
                }
                spelling(self.lex.advance()?)?;
                if !self.separator("}")? {
                    self.lex.expect("}")?;
                    break;
                }
            }
        }
        self.end()
    }
}
