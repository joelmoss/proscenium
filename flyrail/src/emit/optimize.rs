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
    pub chains: bool,
    pub braces: bool,
    pub parentheses: bool,
    pub booleans: bool,
    pub returns: bool,
}

impl Passes {
    pub(super) fn standalone() -> Self {
        Self {
            declarations: true,
            chains: true,
            ..Self::default()
        }
    }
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
        // Isolated pairs saved raw bytes but increased both compressed library bundles.
        conditional: only == "conditional",
        chains: enabled("conditional"),
        braces: enabled("braces"),
        parentheses: enabled("parentheses"),
        booleans: enabled("booleans"),
        returns: enabled("returns"),
    }
});

pub(super) struct Local {
    pub(super) range: Range<usize>,
    binding: usize,
    constant: bool,
}

pub(super) struct Guard {
    range: Range<usize>,
    // Relative to the `if`, so moving a JSX key only moves the range.
    body: usize,
    alternative: usize,
}

#[derive(PartialEq)]
enum Scalar<'a> {
    Bool(bool),
    Number(u32),
    String(&'a str),
    Null,
    Undefined,
}

impl Scalar<'_> {
    fn truthy(&self) -> bool {
        match self {
            Self::Bool(b) => *b,
            Self::Number(n) => *n != 0,
            Self::String(s) => !s.is_empty(),
            Self::Null | Self::Undefined => false,
        }
    }
}

impl Token<'_> {
    fn scalar(&self) -> Option<Scalar<'_>> {
        Some(match &self.text {
            Text::Boolean(b) => Scalar::Bool(*b),
            Text::Generated("true") | Text::Source("true") => Scalar::Bool(true),
            Text::Generated("false") | Text::Source("false") => Scalar::Bool(false),
            Text::Source("null") => Scalar::Null,
            Text::Generated("(void 0)") => Scalar::Undefined,
            Text::Quoted(value) => Scalar::String(value),
            Text::Source(s) if s.starts_with(['"', '\'']) && !s.contains('\\') => {
                Scalar::String(&s[1..s.len() - 1])
            }
            _ => Scalar::Number(self.integer()?),
        })
    }

    fn integer(&self) -> Option<u32> {
        match self.text {
            Text::Integer(n) => Some(n),
            Text::Source(s) if s.as_bytes().first()?.is_ascii_digit() => s.parse().ok(),
            _ => None,
        }
    }
}

// Only a whole, effect-free test counts. In particular, don't evaluate a comparison by
// coercing an object, or assume that an identifier called `undefined` is the global.
fn guard_value(test: &[Token<'_>]) -> Option<bool> {
    let mut tokens = test.iter().filter(|t| t.flags & OMIT == 0);
    let first = tokens.next()?;
    let left = if matches!(first.text, Text::Source("!")) {
        Scalar::Bool(!tokens.next()?.scalar()?.truthy())
    } else {
        first.scalar()?
    };
    let Some(operator) = tokens.next() else {
        return Some(left.truthy());
    };
    let equal = match operator.text {
        Text::Source("===") => true,
        Text::Source("!==") => false,
        Text::Equality { equal, .. } => equal,
        _ => return None,
    };
    let right = tokens.next()?.scalar()?;
    tokens.next().is_none().then_some((left == right) == equal)
}

impl<'a> Plan<'a> {
    pub(crate) fn guard(&mut self, start: usize, close: usize, after_first: usize) {
        if !(self.native || self.passes.fold)
            || !matches!(self.tokens[close + 1].text, Text::Source("{"))
            || (after_first < self.len()
                && !matches!(self.tokens[after_first + 1].text, Text::Source("{")))
        {
            return;
        }
        self.guards.push(Guard {
            range: start..self.len(),
            body: close + 1 - start,
            alternative: after_first - start,
        });
    }

    // Run after binding resolution, local propagation and Rails environment substitution.
    // Both arms must be blocks in a statement list. Restore the live braces even if a
    // previous pass unwrapped them: they protect lexical scope and directive boundaries.
    pub(super) fn fold_guards(&mut self) {
        for guard in &self.guards {
            let tokens = &mut self.tokens[guard.range.clone()];
            if tokens[0].flags & OMIT != 0 || !matches!(tokens[0].text, Text::Source("if")) {
                continue;
            }
            let Some(take_first) = guard_value(&tokens[2..guard.body - 1]) else {
                continue;
            };
            let first = guard.body..guard.alternative;
            let second = (guard.alternative + 1).min(tokens.len())..tokens.len();
            let (live, dead) = if take_first {
                (first, second)
            } else {
                (second, first)
            };
            let body = &tokens[dead.clone()];
            let hoist = body.iter().any(|t| t.role == Role::Var);
            // A nested function or catch can own a different var. An unevaluated top-level
            // await still makes a native module asynchronous.
            if (hoist
                && body[1..]
                    .iter()
                    .any(|t| matches!(t.text, Text::Source("{"))))
                || (self.native && body.iter().any(|t| matches!(t.text, Text::Source("await"))))
            {
                continue;
            }
            for token in &mut tokens[..guard.body] {
                token.flags |= OMIT;
            }
            if guard.alternative < tokens.len() {
                tokens[guard.alternative].flags |= OMIT;
            }
            if live.is_empty() {
                tokens[0].text = Text::Generated(";");
                tokens[0].flags = 0;
            } else {
                tokens[live.start].flags &= !OMIT;
                tokens[live.end - 1].flags &= !OMIT;
            }
            for i in dead {
                tokens[i].flags |= OMIT;
                if hoist && tokens[i].role == Role::Var {
                    // Keep the original binding (including its link slot), not the initializer.
                    let prefix = &mut tokens[i - 1];
                    prefix.flags = 0;
                    prefix.role = Role::Plain;
                    prefix.text = Text::Generated("var ");
                    tokens[i].flags = tokens[i].flags & super::MODULE | SEMICOLON;
                }
            }
        }
    }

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
                false,
            );
        }
    }

    pub fn local(&mut self, start: usize, binding: usize, constant: bool) {
        if self.passes.locals {
            self.locals.push(Local {
                range: start..self.tokens.len(),
                binding,
                constant,
            });
        }
    }

    // Substitute only a complete primitive initializer. Leave the old declaration for the
    // normal reachability pass, which also handles comma lists, ASI and directive boundaries.
    fn inline_constant(&mut self, local: &Local, names: &mut Bindings<'a>, read: usize) {
        if read < local.range.end || self.tokens[read].flags & OMIT != 0 {
            return;
        }
        let mut values = self.tokens[local.binding + 2..local.range.end]
            .iter()
            .filter(|t| t.flags & OMIT == 0);
        let Some(value) = values.next() else { return };
        if values.next().is_some() {
            return;
        }
        let replacement = match value.text {
            // Unlike !0 and !1, the keywords can be exponentiation bases and callees.
            Text::Boolean(true) => Text::Generated("true"),
            Text::Boolean(false) => Text::Generated("false"),
            _ => {
                let Some(n) = value.integer() else { return };
                // `1.toString()` is an invalid numeric literal.
                if matches!(
                    self.tokens.get(read + 1).map(|t| &t.text),
                    Some(Text::Source("."))
                ) {
                    return;
                }
                Text::Integer(n)
            }
        };
        let token = &mut self.tokens[read];
        names.discard(token);
        token.text = replacement;
        token.role = Role::Plain;
        token.flags |= CHECK_GAP;
    }

    // JSX moves the key behind the children. Each completed declaration in the rotated
    // suffix is wholly inside the key or wholly outside it. Enclosing declarations finish later.
    pub(super) fn move_locals(&mut self, key: &Range<usize>) {
        let end = self.tokens.len();
        let shift = |range: &mut Range<usize>| {
            let len = range.len();
            let start = if range.start < key.end {
                range.start + (end - key.end)
            } else {
                range.start - key.len()
            };
            *range = start..start + len;
        };
        for guard in self
            .guards
            .iter_mut()
            .rev()
            .take_while(|g| g.range.start >= key.start)
        {
            shift(&mut guard.range);
        }
        for range in self
            .repeats
            .iter_mut()
            .rev()
            .take_while(|r| r.start >= key.start)
        {
            shift(range);
        }
        for local in self
            .locals
            .iter_mut()
            .rev()
            .take_while(|l| l.range.start >= key.start)
        {
            let offset = local.binding - local.range.start;
            shift(&mut local.range);
            local.binding = local.range.start + offset;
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
            if local.constant
                && let Some(read) = names.only_read(slot)
            {
                self.inline_constant(local, names, read);
            }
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
