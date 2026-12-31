// One pass through the cover grammar. `[x]` may still become a value, a binding or an
// assignment pattern. Keep the most restrictive element until the following token decides.
use super::{Parser, reserved};
use crate::lexer::Result;
use Shape::*;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Target {
    Binding,
    Assignment,
    Invalid,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Pattern {
    target: Target,
    pub binds_require: bool,
    // Shorthand defaults and repeated __proto__ keys require a pattern, not a value.
    pub pattern_only: bool,
    pub effect: bool,
}

impl Pattern {
    const EMPTY: Self = Self {
        target: Target::Binding,
        binds_require: false,
        pattern_only: false,
        effect: false,
    };
    pub const INVALID: Self = Self {
        target: Target::Invalid,
        ..Self::EMPTY
    };

    fn include(&mut self, item: Self) {
        self.target = self.target.max(item.target);
        self.binds_require |= item.binds_require;
        self.pattern_only |= item.pattern_only;
        self.effect |= item.effect;
    }

    pub fn binding(self) -> bool {
        self.target == Target::Binding
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Shape<'a> {
    Literal(&'a str),
    // These describe the result, not purity: either operand can still throw or have effects.
    Typeof,
    Comparison(usize),
    Pure,
    Jsx,
    Name(&'a str),
    // Grouping preserves an identifier reference for delete and require, but not a binding.
    GroupedName(&'a str),
    Member,
    PrivateAccess {
        optional: bool,
    },
    Destructure(Pattern),
    Default(Pattern),
    Parameters {
        asynchronous: bool,
        simple: bool,
        binds: bool,
    },
    Other,
}

impl Shape<'_> {
    // Only creation is considered. Calling a function, reading a variable
    // (possibly still in its TDZ) or evaluating a computed key can throw.
    pub fn pure(self) -> bool {
        matches!(self, Literal(_) | Pure) || matches!(self, Destructure(p) if !p.effect)
    }

    pub fn simple(self) -> bool {
        match self {
            Name(name) | GroupedName(name) => !reserved(name),
            Member | PrivateAccess { optional: false } => true,
            _ => false,
        }
    }

    pub fn assignable(self) -> bool {
        self.simple() || matches!(self, Destructure(p) if p.target != Target::Invalid)
    }

    pub fn value(self) -> bool {
        !matches!(self, Destructure(p) if p.pattern_only)
    }

    pub fn item(self) -> Pattern {
        match self {
            Destructure(p) | Default(p) => p,
            Name(name) if !reserved(name) => Pattern {
                binds_require: name == "require",
                ..Pattern::EMPTY
            },
            _ if self.simple() => Pattern {
                target: Target::Assignment,
                ..Pattern::EMPTY
            },
            _ => Pattern::INVALID,
        }
    }

    pub fn with_default(self) -> Self {
        // Assignment resolves any pattern-only syntax on the left. The result can
        // stand alone as an expression or default an enclosing pattern.
        Default(Pattern {
            pattern_only: false,
            ..self.item()
        })
    }

    fn rest(self, object: bool, last: bool) -> Pattern {
        let mut p = self.item();
        if !last || matches!(self, Default(_)) || (object && !self.simple()) {
            p.target = Target::Invalid;
        }
        p
    }

    fn grouped(self) -> Self {
        match self {
            Name(name) => GroupedName(name),
            GroupedName(_)
            | Literal(_)
            | Typeof
            | Comparison(_)
            | Pure
            | Member
            | PrivateAccess { .. } => self,
            Destructure(p) if !p.effect => Pure,
            _ => Other,
        }
    }
}

impl<'a> Parser<'a> {
    // Only after a complete item. A comma in an empty array slot is an elision and
    // affects both length and iterator advancement in a binding pattern.
    pub(super) fn separator(&mut self, close: &str) -> Result<bool> {
        if !self.lex.eat(",")? {
            return Ok(false);
        }
        if self.lex.token == close
            && let Some(plan) = &mut self.lex.plan
        {
            plan.erase_from(plan.len() - 1);
        }
        Ok(true)
    }

    pub(super) fn aggregate(&mut self) -> Result<Pattern> {
        let object = self.lex.advance()? == "{";
        let close = if object { "}" } else { "]" };
        let mut pattern = Pattern::EMPTY;
        let mut seen_proto = false;
        while !self.lex.eat(close)? {
            if !object && self.lex.eat(",")? {
                continue;
            }
            let item = if self.lex.eat("...")? {
                pattern.effect = true;
                let shape = self.cover(1, true)?;
                shape.rest(object, self.lex.token == close)
            } else if object {
                self.object_member(&mut seen_proto)?
            } else {
                let element = self.cover(1, true)?;
                pattern.effect |= !element.pure();
                element.item()
            };
            pattern.include(item);
            if !self.separator(close)? {
                self.lex.expect(close)?;
                break;
            }
        }
        Ok(pattern)
    }

    pub(super) fn arguments(&mut self) -> Result<bool> {
        self.lex.expect("(")?;
        let mut pure = true;
        while !self.lex.eat(")")? {
            pure &= !self.lex.eat("...")?;
            pure &= self.expression(1)?.pure();
            if !self.separator(")")? {
                self.lex.expect(")")?;
                break;
            }
        }
        Ok(pure)
    }

    // Only `=>` distinguishes parameters from grouping or a call to an identifier named async.
    pub(super) fn parentheses(&mut self, asynchronous: bool) -> Result<Shape<'a>> {
        let start = self.edges.len();
        let open = self.lex.offset();
        let mark = self.lex.mark();
        self.lex.expect("(")?;
        let mut params = Pattern::EMPTY;
        let mut simple = true;
        let mut single = Other;
        let mut count = 0;
        let mut grouping = true;
        while !self.lex.eat(")")? {
            let rest = self.lex.eat("...")?;
            let item = self.cover(1, true)?;
            simple &= !rest && matches!(item, Name(_));
            params.include(if rest {
                item.rest(false, self.lex.token == ")")
            } else {
                item.item()
            });
            count += 1;
            single = item;
            grouping &= !rest;
            if !self.separator(")")? {
                self.lex.expect(")")?;
                break;
            }
            grouping &= self.lex.token != ")";
        }
        if self.lex.token == "=>" {
            if self.context.last_suspend > open {
                return Err(format!(
                    "yield or await in arrow parameters at byte {}",
                    self.context.last_suspend
                ));
            }
            if !params.binding() {
                return Err(self.lex.error("arrow parameters"));
            }
            if params.binds_require {
                self.remove_shadowed(start);
            }
            if simple
                && count == 1
                && grouping
                && let Some(plan) = &mut self.lex.plan
            {
                plan.omit_parentheses(mark);
            }
            return Ok(Parameters {
                asynchronous,
                simple,
                binds: params.binds_require,
            });
        }
        if params.pattern_only || (!asynchronous && (!grouping || count == 0)) {
            return Err(self.lex.error("parenthesized expression"));
        }
        // A following operator could change precedence or extend an optional chain.
        if !asynchronous
            && matches!(self.lex.token, "" | ";" | "}" | ")" | "]" | "," | ":")
            && let Some(plan) = &mut self.lex.plan
        {
            plan.finish_group(mark, count == 1 && single == Jsx, count == 1);
        }
        if !asynchronous
            && matches!(self.lex.token, "." | "?." | "[" | ")")
            && let Some(plan) = &mut self.lex.plan
        {
            plan.accessed_group(mark);
        }
        Ok(if count == 1 && !asynchronous {
            single.grouped()
        } else {
            Other
        })
    }
}
