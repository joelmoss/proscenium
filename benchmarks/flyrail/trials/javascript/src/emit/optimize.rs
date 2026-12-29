// Trial only. Run each pass alone on exactly the same graph as the combined build.
use super::{Bindings, CHECK_GAP, OMIT, Plan, Role, SEMICOLON, Text, Token};
use std::ops::Range;
use std::sync::LazyLock;

#[derive(Clone, Copy, Default)]
pub(super) struct Passes {
    annotations: bool,
    locals: bool,
    pub fold: bool,
    pub declarations: bool,
    pub conditional: bool,
    pub braces: bool,
    pub parentheses: bool,
    pub booleans: bool,
    pub returns: bool,
}

static PASSES: LazyLock<Passes> = LazyLock::new(|| {
    let only = std::env::var("FLYRAIL_ONLY").unwrap_or_default();
    assert!(
        matches!(
            only.as_str(),
            "" | "none"
                | "annotations"
                | "locals"
                | "fold"
                | "declarations"
                | "conditional"
                | "braces"
                | "parentheses"
                | "booleans"
                | "returns"
        ),
        "unknown FLYRAIL_ONLY pass"
    );
    let enabled = |name: &str| only.is_empty() || only == name;
    Passes {
        annotations: enabled("annotations"),
        locals: enabled("locals"),
        fold: enabled("fold"),
        declarations: enabled("declarations"),
        // This saved raw bytes but increased both compressed library bundles.
        conditional: only == "conditional",
        braces: enabled("braces"),
        parentheses: enabled("parentheses"),
        booleans: enabled("booleans"),
        returns: enabled("returns"),
    }
});

pub(super) struct Local {
    pub(super) range: Range<usize>,
    binding: usize,
}

impl Token<'_> {
    fn integer(&self) -> Option<u32> {
        match self.text {
            Text::Integer(n) => Some(n),
            Text::Source(s) if s.as_bytes().first()?.is_ascii_digit() => s.parse().ok(),
            _ => None,
        }
    }
}

impl<'a> Plan<'a> {
    pub fn enable_optimizations(&mut self) {
        self.passes = *PASSES;
    }

    pub fn annotated(&self, mark: usize) -> bool {
        if !self.passes.annotations {
            return false;
        }
        let token = &self.tokens[mark];
        if token.gap_len < 13 {
            return false;
        }
        let end = token.offset as usize;
        let gap = self.source[end - token.gap_len as usize..end].trim();
        gap.strip_prefix("/*")
            .and_then(|s| s.strip_suffix("*/"))
            .is_some_and(|s| matches!(s.trim(), "@__PURE__" | "#__PURE__"))
    }

    // Only fold complete operands. Never coerce strings or BigInts, introduce a negative
    // zero or emit a rounded product. Keep parsing and resolving the skipped branch.
    pub fn fold(&mut self, start: usize, op: &str, right: usize, rhs_pure: bool) -> bool {
        if !self.passes.fold || self.tokens[start].flags & OMIT != 0 {
            return false;
        }
        let left = &self.tokens[start];
        if matches!(
            (&left.text, op),
            (Text::Boolean(false), "&&") | (Text::Boolean(true), "||")
        ) {
            self.erase_from(right - 1);
            return true;
        }
        if !rhs_pure {
            return false;
        }
        let (Some(a), Some(b)) = (left.integer(), self.tokens[right].integer()) else {
            return false;
        };
        let result = match op {
            "+" => a.checked_add(b),
            "-" => a.checked_sub(b),
            "*" => a.checked_mul(b),
            "/" if b != 0 && a.is_multiple_of(b) => Some(a / b),
            "%" => a.checked_rem(b),
            _ => None,
        };
        let Some(n) = result else {
            return false;
        };
        self.tokens[start].text = Text::Integer(n);
        // Earlier folds have already erased the rest of the left operand.
        self.erase_from(right - 1);
        true
    }

    pub fn local_function(&mut self, after_keyword: usize, asynchronous: bool) {
        if self.passes.locals {
            let generator = matches!(self.tokens[after_keyword].text, Text::Source("*"));
            self.local(
                after_keyword - 1 - usize::from(asynchronous),
                after_keyword + usize::from(generator),
            );
        }
    }

    pub fn local(&mut self, start: usize, binding: usize) {
        if self.passes.locals {
            self.locals.push(Local {
                range: start..self.tokens.len(),
                binding,
            });
        }
    }

    // JSX moves the key behind the children. Each completed declaration in the rotated
    // suffix is wholly inside the key or wholly outside it. Enclosing declarations finish later.
    pub(super) fn move_locals(&mut self, key: &Range<usize>) {
        for local in self.locals.iter_mut().rev() {
            if local.range.start < key.start {
                break;
            }
            let len = local.range.len();
            let offset = local.binding - local.range.start;
            let start = if local.range.start < key.end {
                local.range.start + (self.tokens.len() - key.end)
            } else {
                local.range.start - key.len()
            };
            local.range = start..start + len;
            local.binding = start + offset;
        }
    }

    // Each read belongs to the innermost removable declaration around it. All other reads
    // are roots. A closure can keep siblings and outer bindings alive across scope boundaries.
    pub(super) fn prune_locals(&mut self, names: &mut Bindings<'a>) {
        let mut locals = std::mem::take(&mut self.locals);
        locals.sort_unstable_by_key(|l| l.range.start);
        let mut by_slot = vec![usize::MAX; self.bindings + 1];
        for (index, local) in locals.iter().enumerate() {
            let slot = self.tokens[local.binding].slot();
            debug_assert_ne!(slot, 0);
            by_slot[slot] = index;
        }
        let mut stack: Vec<usize> = Vec::new();
        let mut edges = vec![Vec::new(); locals.len()];
        let mut pending = Vec::new();
        let mut next = 0;
        for (i, t) in self.tokens.iter().enumerate() {
            while stack.last().is_some_and(|&n| locals[n].range.end <= i) {
                stack.pop();
            }
            if next < locals.len() && locals[next].range.start == i {
                stack.push(next);
                next += 1;
            }
            if t.flags & OMIT != 0 || !matches!(t.role, Role::Reference | Role::Var) {
                continue;
            }
            let index = by_slot[t.slot()];
            if index != usize::MAX {
                if let Some(&owner) = stack.last() {
                    edges[owner].push(index);
                } else {
                    pending.push(index);
                }
            }
        }
        let mut live = vec![false; locals.len()];
        while let Some(index) = pending.pop() {
            if !live[index] {
                live[index] = true;
                pending.extend_from_slice(&edges[index]);
            }
        }
        for (local, keep) in locals.into_iter().zip(live) {
            let Range { start, end } = local.range;
            if keep || self.tokens[start].flags & OMIT != 0 {
                continue;
            }
            // A discarded first declarator leaves the keyword to its next sibling. For a
            // discarded tail, move an implicit terminator back to the last surviving value.
            if let Text::Source(keyword @ ("const" | "let")) = self.tokens[start].text
                && matches!(
                    self.tokens.get(end).map(|t| &t.text),
                    Some(Text::Source(","))
                )
            {
                self.tokens[end].text = Text::Source(keyword);
                self.tokens[end + 1].flags |= CHECK_GAP;
            } else if matches!(self.tokens[start].text, Text::Source(","))
                && self.tokens[start..end]
                    .iter()
                    .rev()
                    .find(|t| t.flags & OMIT == 0)
                    .is_some_and(|t| t.flags & SEMICOLON != 0)
            {
                self.terminate_before(start);
            }
            for t in &mut self.tokens[start..end] {
                if t.flags & OMIT == 0 {
                    names.discard(t);
                    t.flags |= OMIT;
                }
            }
            // Removing the first non-directive can turn an ordinary string into "use strict".
            // An explicit terminator already survives, but functions and ASI leave none.
            if matches!(self.tokens.get(end).map(|t| &t.text), Some(Text::Source(s)) if s.starts_with(['\'', '"']))
            {
                self.tokens[start].text = Text::Generated(";");
                self.tokens[start].flags = 0;
            }
        }
    }
}
