//! Only a statement list owns the following statement. Never consume a return or a
//! declaration across a label, a control-flow body, a switch clause or a scope boundary.
use super::{Parser, Result, identifier, reserved};
use std::ops::Range;

impl<'a> Parser<'a> {
    pub(super) fn list_item(&mut self, module: bool, previous: &mut Option<&'a str>) -> Result<()> {
        let start = self.lex.mark();
        let token = self.lex.token;
        self.statement(module, true)?;
        if let Some(plan) = &mut self.lex.plan {
            *previous = match token {
                "const" | "let" | "var" => plan.declaration(start, module, *previous),
                "export" if module && plan.link.is_some() => {
                    plan.declaration(start + 1, true, *previous)
                }
                _ => None,
            };
        }
        Ok(())
    }

    pub(super) fn branch(&mut self, mut start: usize, list: bool) -> Result<()> {
        // A run of guards is a flat statement list, not recursively nested branches.
        // Leave the tokens alone until a final return covers the fall-through path.
        let mut guards = Vec::new();
        loop {
            let close = self.lex.mark().saturating_sub(1);
            let first = self.controlled()?;
            let after_first = self.lex.mark();
            let alternative = self.lex.eat("else")?;
            if list
                && !alternative
                && let Some(plan) = &mut self.lex.plan
            {
                plan.guard(start, close, after_first);
            }
            if list
                && !alternative
                && self.lex.token == "if"
                && let Some(yes) = first.as_ref()
                && self
                    .lex
                    .plan
                    .as_ref()
                    .is_some_and(|plan| plan.combine_guards())
            {
                guards.push((start, close, yes.clone()));
                start = self.lex.mark();
                self.lex.advance()?;
                self.condition()?;
                continue;
            }
            if !alternative && !(list && first.is_some() && self.lex.token == "return") {
                return Ok(());
            }
            let second = self.controlled()?;
            if list
                && alternative
                && let Some(plan) = &mut self.lex.plan
            {
                plan.guard(start, close, after_first);
            }
            if let (Some(yes), Some(no), Some(plan)) = (first, second, &mut self.lex.plan) {
                let terminal = matches!(self.lex.token, "}" | "");
                if guards.is_empty() {
                    plan.conditional_return(start, close, yes, no, terminal);
                } else {
                    guards.push((start, close, yes));
                    plan.guard_returns(&guards, no, terminal);
                }
            }
            return Ok(());
        }
    }

    // Only unwrap a single simple statement. In particular, an if without an else
    // might otherwise take an else that belongs to an enclosing branch.
    pub(super) fn controlled(&mut self) -> Result<Option<Range<usize>>> {
        let start = self.lex.mark();
        let braced = self.lex.token == "{";
        let mut single = true;
        let mut simple = false;
        if braced
            && self
                .lex
                .plan
                .as_ref()
                .is_some_and(|plan| plan.optimize_branches())
        {
            self.block_scope(|p| {
                p.lex.expect("{")?;
                let mut previous = None;
                let mut count = 0;
                while !p.lex.eat("}")? {
                    if count == 0 {
                        let word = p.lex.token;
                        simple = matches!(
                            word,
                            "return"
                                | "throw"
                                | "break"
                                | "continue"
                                | "debugger"
                                | "this"
                                | "++"
                                | "--"
                        ) || (identifier(word)
                            && !reserved(word)
                            && !matches!(word, "async" | "using" | "let" | "await")
                            && !p.lex.rest.trim_start().starts_with(':'));
                    }
                    p.list_item(false, &mut previous)?;
                    count += 1;
                }
                single = count == 1;
                Ok(())
            })?;
        } else {
            self.single_statement()?;
        }
        let Some(plan) = &mut self.lex.plan else {
            return Ok(None);
        };
        if !single || !plan.optimize_branches() {
            return Ok(None);
        }
        let end = plan.len() - usize::from(braced);
        let result = plan.return_value(start + usize::from(braced), end);
        if simple {
            plan.unwrap_body(start, end, matches!(self.lex.token, "}" | ""));
        }
        Ok(result)
    }
}
