//! The parser supplies complete statements and expressions. Keep token positions stable
//! for local pruning, JSX key moves and source maps, even when punctuation disappears.
use super::{Bindings, CHECK_GAP, DECLARATION, JOIN, OMIT, Plan, Role, SEMICOLON, Text, Token};
use std::ops::Range;

impl Token<'_> {
    fn visible(&self) -> bool {
        self.flags & OMIT == 0 && !matches!(self.text, Text::Layout(_))
    }
}

impl<'a> Plan<'a> {
    // Keep the value token, including its original location. The normal shorthand printer
    // restores the property key if the local is renamed or patched by the linker.
    pub(crate) fn jsx_shorthand(&mut self, key: &str, start: usize, value: usize) {
        if self.len() == value + 1
            && self.tokens[value].role == Role::Reference
            && matches!(self.tokens[value].text, Text::Source(name) if name == key)
        {
            for token in &mut self.tokens[start..value] {
                token.flags |= OMIT;
            }
            self.shorthand();
        }
    }

    // From the question mark up to (but not including) the repeated identifier. Delay
    // until resolution: two reads of a global can call its getter twice.
    pub(crate) fn repeated_arm(&mut self, question: usize, duplicate: usize) {
        self.repeats.push(question..duplicate);
    }

    pub(super) fn fold_repeats(&mut self, names: &mut Bindings<'a>) {
        for i in 0..self.repeats.len() {
            let Range {
                start: question,
                end: duplicate,
            } = self.repeats[i];
            let read = &self.tokens[duplicate];
            if read.scope == 0 || !read.visible() {
                continue;
            }
            names.discard(read);
            let yes = duplicate == question + 1;
            let first = if yes { duplicate } else { duplicate - 1 };
            if !yes && read.flags & SEMICOLON != 0 {
                self.terminate_before(first);
            }
            self.tokens[question].text =
                Text::Rewrite(if yes { &["?", "||"] } else { &["?", "&&"] });
            self.tokens[first].flags |= OMIT;
            self.tokens[first + 1].flags |= OMIT;
        }
    }

    pub fn returned_identifier(&mut self, start: usize) {
        if self.passes.returns
            && self.tokens.len() == start + 1
            && matches!(self.tokens[start].text, Text::Source("undefined"))
        {
            self.tokens[start].flags |= super::RETURN_UNDEFINED;
        }
    }

    pub fn declaration(
        &mut self,
        start: usize,
        module: bool,
        previous: Option<&str>,
    ) -> Option<&'a str> {
        if !self.passes.declarations {
            return None;
        }
        let Text::Source(keyword @ ("const" | "let" | "var")) = self.tokens[start].text else {
            return None;
        };
        if module && self.link.is_some() {
            self.tokens[start].flags |= DECLARATION;
            if previous == Some(keyword) {
                self.tokens[start].flags |= JOIN;
            }
        } else if previous == Some(keyword) {
            // Make the next statement a normal comma declarator. The pruning pass already
            // knows how to promote it to the first declarator if the old head disappears.
            if matches!(self.tokens[start - 1].text, Text::Source(";")) {
                self.tokens[start - 1].flags |= OMIT;
                if let Some(local) = self
                    .locals
                    .iter_mut()
                    .rev()
                    .find(|l| l.range.end <= start - 1)
                    && local.range.end == start - 1
                {
                    local.range.end = start;
                }
            } else {
                let last = self.tokens[..start]
                    .iter_mut()
                    .rev()
                    .find(|t| t.visible())
                    .unwrap();
                last.flags &= !SEMICOLON;
            }
            // Linked output has only a compact form, and the pruner needs to see a comma.
            self.tokens[start].text = if self.link.is_some() {
                Text::Source(",")
            } else {
                Text::Rewrite(match keyword {
                    "const" => &["const", ","],
                    "let" => &["let", ","],
                    "var" => &["var", ","],
                    _ => unreachable!(),
                })
            };
        }
        Some(keyword)
    }

    pub fn optimize_branches(&self) -> bool {
        self.passes.braces || self.passes.chains || self.passes.booleans
    }

    pub(crate) fn combine_guards(&self) -> bool {
        self.passes.chains
    }

    pub fn unwrap_body(&mut self, open: usize, close: usize, terminal: bool) {
        if !self.passes.braces {
            return;
        }
        self.tokens[open].flags |= OMIT;
        self.tokens[open + 1].flags |= CHECK_GAP;
        self.tokens[close].flags |= OMIT;
        if !terminal {
            self.terminate_before(close);
        }
    }

    pub fn return_value(&self, start: usize, mut end: usize) -> Option<Range<usize>> {
        if start >= end || !matches!(self.tokens[start].text, Text::Source("return")) {
            return None;
        }
        if matches!(self.tokens[end - 1].text, Text::Source(";")) {
            end -= 1;
        }
        (end > start + 1).then_some(start + 1..end)
    }

    fn boolean(&self, range: Range<usize>) -> Option<bool> {
        let mut values = self.tokens[range].iter().filter(|t| t.visible());
        let Text::Boolean(value) = values.next()?.text else {
            return None;
        };
        values.next().is_none().then_some(value)
    }

    // A comparison already yields a boolean. Invert equality directly, but never turn
    // `<` into `>=`: both are false for NaN. Keep the original operator for readable output.
    pub(crate) fn comparison_arms(&mut self, operator: usize, question: usize, colon: usize) {
        let Some(yes) = self.boolean(question + 1..colon) else {
            return;
        };
        if self.boolean(colon + 1..self.tokens.len()) != Some(!yes) {
            return;
        }
        if !yes {
            let op = &mut self.tokens[operator].text;
            match op {
                Text::Equality { equal, .. } => *equal = !*equal,
                Text::Source(original @ ("==" | "!=" | "===" | "!==")) => {
                    *op = Text::Equality {
                        original,
                        strict: original.len() == 3,
                        equal: original.starts_with('!'),
                    };
                }
                _ => return,
            }
        }
        self.erase_from(question);
    }

    pub fn conditional_return(
        &mut self,
        start: usize,
        close: usize,
        yes: Range<usize>,
        no: Range<usize>,
        terminal: bool,
    ) {
        if self.passes.booleans
            && let (Some(a), Some(b)) = (self.boolean(yes.clone()), self.boolean(no.clone()))
            && a != b
        {
            self.tokens[start].text = Text::Generated(if a { "return!!" } else { "return!" });
            self.erase_from(close + 1);
            if !terminal {
                self.terminate_before(close + 1);
            }
            return;
        }
        if self.passes.conditional {
            self.guard_returns(&[(start, close, yes)], no, terminal);
        }
    }

    pub(crate) fn guard_returns(
        &mut self,
        guards: &[(usize, usize, Range<usize>)],
        no: Range<usize>,
        terminal: bool,
    ) {
        // A return accepts a sequence; a conditional arm only accepts an assignment
        // expression. Keep sequences intact, including ones exposed by group removal.
        if guards
            .iter()
            .map(|(_, _, yes)| yes)
            .chain([&no])
            .any(|range| {
                self.tokens[range.clone()]
                    .iter()
                    .any(|t| matches!(t.text, Text::Source(",")))
            })
        {
            return;
        }
        for (i, &(start, close, ref yes)) in guards.iter().enumerate() {
            self.tokens[start].text = Text::Rewrite(if i == 0 {
                &["if", "return"]
            } else {
                &["if", ":"]
            });
            for t in &mut self.tokens[close + 1..yes.start - 1] {
                t.flags |= OMIT;
            }
            self.tokens[yes.start - 1].text = Text::Rewrite(&["return", "?"]);
            self.tokens[yes.clone()]
                .iter_mut()
                .rev()
                .find(|t| t.visible())
                .unwrap()
                .flags &= !SEMICOLON;
            let end = guards.get(i + 1).map_or(no.start - 1, |next| next.0);
            for t in &mut self.tokens[yes.end..end] {
                t.flags |= OMIT;
            }
        }
        self.tokens[no.start - 1].text = Text::Rewrite(&["return", ":"]);
        self.erase_from(no.end);
        if !terminal {
            self.terminate_before(no.end);
        }
    }

    pub fn truth_test(&mut self, start: usize) {
        if !self.passes.booleans {
            return;
        }
        if let [first, second, value] = &mut self.tokens[start..]
            && matches!(first.text, Text::Source("!"))
            && matches!(second.text, Text::Source("!"))
            && value.visible()
        {
            first.flags |= OMIT;
            second.flags |= OMIT;
        }
    }

    pub fn negated_literal(&mut self, start: usize) {
        if self.passes.booleans
            && self.tokens.len() == start + 2
            && let Text::Source(value @ ("true" | "false")) = self.tokens[start + 1].text
        {
            self.tokens[start].text = Text::Boolean(value == "false");
            self.tokens[start + 1].flags |= OMIT;
        }
    }

    pub fn finish_returns(&mut self, start: usize, last: usize, plain: bool) {
        if !self.passes.returns || !plain {
            return;
        }
        let close = self.tokens.len() - 1;
        if last == close || !matches!(self.tokens[last].text, Text::Source("return")) {
            return;
        }
        let Some(value) = self.return_value(last, close) else {
            for t in &mut self.tokens[last..close] {
                t.flags |= OMIT;
            }
            return;
        };
        if last != start || start < 2 || !matches!(self.tokens[start - 2].text, Text::Source("=>"))
        {
            return;
        }
        // An object at the start would be a block. Keep sequences together, and protect
        // `in` from an enclosing for header when turning a block into an expression.
        let mut visible = self.tokens[value.clone()].iter().filter(|t| t.visible());
        let first = visible.next().unwrap();
        let group = matches!(first.text, Text::Source("{"))
            || visible.any(|t| matches!(t.text, Text::Source("," | "in")));
        self.tokens[start].flags |= OMIT;
        for t in &mut self.tokens[value.end..close] {
            t.flags |= OMIT;
        }
        if group {
            self.tokens[start - 1].text = Text::Source("(");
            self.tokens[close].text = Text::Source(")");
        } else {
            self.tokens[start - 1].flags |= OMIT;
            self.tokens[close].flags |= OMIT;
        }
    }
}
