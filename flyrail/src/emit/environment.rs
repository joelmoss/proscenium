//! Replace `process.env.NODE_ENV` and `proscenium.env.*` with constants. The parser marks what is
//! written, but only resolution can tell whether the root is the global or a local binding.
use super::{CHECK_GAP, ENV_TARGET, GROUP, INITIALIZER, OMIT, Plan, Role, SEMICOLON, Text, Token};
use crate::lexer::{Result, cook, identifier};
use std::borrow::Cow;
use std::collections::BTreeMap;

#[derive(Clone, Copy)]
pub(crate) struct Environment<'a> {
    pub name: &'a str,
    pub vars: &'a BTreeMap<String, String>,
    pub precompiled: bool,
}

impl Environment<'_> {
    // A custom variable cannot replace a built-in one. `true` and `(void 0)` keep their meaning
    // before a member access, a call or an exponent.
    fn value<'t>(&self, key: Option<&str>) -> Text<'t> {
        let value = match key {
            Some("RAILS_ENV" | "NODE_ENV") => Some(self.name),
            Some("PRECOMPILED") => {
                return Text::Generated(if self.precompiled { "true" } else { "false" });
            }
            Some(key) => self.vars.get(key).map(String::as_str),
            None => None,
        };
        value.map_or(Text::Generated("(void 0)"), |value| {
            Text::Quoted(Cow::Owned(value.to_owned()))
        })
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Frame {
    Read,
    List,
    Object,
}

impl Token<'_> {
    pub(super) fn environment_root(&self) -> bool {
        matches!(self.text, Text::Source("process" | "proscenium"))
    }

    fn is(&self, text: &str) -> bool {
        matches!(self.text, Text::Source(s) if s == text)
    }
}

impl<'a> Plan<'a> {
    // Remember a group that a property access follows, as in `(proscenium.env).RAILS_ENV`.
    // Its tokens alone look like the arguments of a call.
    pub fn accessed_group(&mut self, open: usize) {
        self.tokens[open].flags |= GROUP;
    }

    /// Marks the last token of each written expression from `start` to the end.
    pub fn environment_target(&mut self, start: usize, pattern: bool) {
        let tokens = &mut self.tokens[start..];
        if !tokens.iter().any(Token::environment_root) {
            return;
        }
        if pattern {
            return mark_pattern(tokens);
        }
        let operator = usize::from(["delete", "++", "--"].iter().any(|op| tokens[0].is(op)));
        let opens = tokens[operator..].iter().take_while(|t| t.is("(")).count();
        let closes = tokens.iter().rev().take_while(|t| t.is(")")).count();
        // More closing parentheses than opening ones belong to a call: `delete f(process.env.X)`.
        if closes <= opens && tokens[operator + opens].environment_root() {
            let last = tokens.len() - closes - 1;
            tokens[last].flags |= ENV_TARGET;
        }
    }

    // Token positions stay the same for import patches and source maps.
    pub(crate) fn define_environment(&mut self, environment: Environment<'_>) -> Result<()> {
        if !self.source.contains("proscenium") && !self.source.contains("NODE_ENV") {
            return Ok(());
        }
        for root in 0..self.tokens.len() {
            let token = &self.tokens[root];
            if token.scope != 0 || token.role != Role::Reference || !token.environment_root() {
                continue;
            }
            let custom = token.is("proscenium");
            let (mut open, mut end) = (root, root + 1);
            let Some((name, next)) = self.access(&mut open, &mut end)? else {
                continue;
            };
            if name != "env" {
                continue;
            }
            end = next;
            let key = self.access(&mut open, &mut end)?;
            if !custom && !matches!(&key, Some((key, _)) if key == "NODE_ENV") {
                continue;
            }
            let written = match &key {
                Some((_, next)) => {
                    end = *next;
                    false
                }
                None => self.computed_target(end),
            };
            let key = key.as_ref().map(|(key, _)| &**key);
            let chain = &self.tokens[open..end];
            if written || chain.iter().any(|t| t.flags & ENV_TARGET != 0) {
                let root = if custom { "proscenium" } else { "process" };
                let dot = if key.is_some() { "." } else { "" };
                return Err(format!(
                    "cannot write {root}.env{dot}{} at byte {}",
                    key.unwrap_or_default(),
                    token.offset
                ));
            }
            let value = environment.value(key);
            let semicolon = chain.iter().fold(0, |flags, t| flags | t.flags) & SEMICOLON;
            // Folding or unused-local removal may already have erased this expression.
            let flags = self.tokens[root].flags;
            for token in &mut self.tokens[open..end] {
                token.flags |= OMIT;
            }
            let token = &mut self.tokens[root];
            token.text = value;
            token.flags = flags | CHECK_GAP | semicolon;
            if let Some(next) = self.tokens.get_mut(end) {
                next.flags |= CHECK_GAP;
            }
        }
        self.fold_environment_guards();
        Ok(())
    }

    // The constant property read after `open..end`, and the position after it. First grow the
    // range over any parentheses around the object.
    fn access(&self, open: &mut usize, end: &mut usize) -> Result<Option<(Cow<'a, str>, usize)>> {
        while *open > 0
            && self.tokens[*open - 1].flags & GROUP != 0
            && self.tokens.get(*end).is_some_and(|t| t.is(")"))
        {
            *open -= 1;
            *end += 1;
        }
        let source = |at: usize| match self.tokens.get(at).map(|t| &t.text) {
            Some(Text::Source(s)) => *s,
            _ => "",
        };
        let mut at = *end;
        let dot = matches!(source(at), "." | "?.");
        if dot && identifier(source(at + 1)) {
            return Ok(Some((cook(source(at + 1))?, at + 2)));
        }
        at += usize::from(source(at) == "?.");
        let literal = source(at + 1);
        if source(at) == "[" && source(at + 2) == "]" && literal.starts_with(['"', '\'', '`']) {
            return Ok(Some((cook(&literal[1..literal.len() - 1])?, at + 3)));
        }
        Ok(None)
    }

    // `proscenium.env[name] = value`, where the access starts at `at`.
    fn computed_target(&self, mut at: usize) -> bool {
        at += usize::from(self.tokens.get(at).is_some_and(|t| t.is("?.")));
        if !self.tokens.get(at).is_some_and(|t| t.is("[")) {
            return false;
        }
        let mut depth = 0;
        for token in &self.tokens[at..] {
            depth += usize::from(token.is("["));
            if token.is("]") {
                depth -= 1;
                if depth == 0 {
                    return token.flags & ENV_TARGET != 0;
                }
            }
        }
        false
    }
}

// A computed key, the index of a member target and a default value are all reads.
fn mark_pattern(tokens: &mut [Token<'_>]) {
    let mut frames = Vec::new();
    let mut previous = "";
    for i in 0..tokens.len() {
        if tokens[i].flags & INITIALIZER != 0 {
            continue;
        }
        let text = match tokens[i].text {
            Text::Source(s) => s,
            _ => "",
        };
        let frame = frames.last().copied().unwrap_or(Frame::Read);
        let element = i == 0
            || (frame != Frame::Read
                && matches!(previous, "[" | "{" | "(" | "," | ":" | "...")
                && !(frame == Frame::Object && matches!(previous, "{" | ",")));
        match text {
            "[" | "(" if element => frames.push(Frame::List),
            "{" if element => frames.push(Frame::Object),
            "[" | "(" | "{" => frames.push(Frame::Read),
            "]" | ")" | "}" => {
                frames.pop();
            }
            _ if text.starts_with('`') && text.ends_with("${") => frames.push(Frame::Read),
            _ if text.starts_with('}') && text.ends_with('`') => {
                frames.pop();
            }
            _ => {}
        }
        previous = text;
        if frames.last().is_some_and(|&frame| frame != Frame::Read)
            && tokens[i + 1..]
                .iter()
                .find(|t| !t.is(")"))
                .is_some_and(|t| matches!(t.text, Text::Source("," | "}" | "]" | "=")))
        {
            tokens[i].flags |= ENV_TARGET;
        }
    }
}

#[cfg(all(test, feature = "rails"))]
mod tests;
