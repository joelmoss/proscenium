// ECMAScript Pattern and Annex B.1.2. Validate the spelling, never compile or run it.
// Groups use an explicit stack: input nesting must not consume the Rails worker's stack.
mod classes;
mod properties;

use crate::lexer::escaped_code;
use std::collections::HashSet;

enum Atom {
    Char(u32),
    Set(bool), // Can contain strings as well as code points.
    Assertion,
}

struct Parser<'a> {
    rest: &'a str,
    unicode: bool,
    sets: bool,
    named: bool,
    captures: usize,
    highest_reference: usize,
    references: Vec<String>,
    names: HashSet<String>,
}

#[derive(Default)]
struct Group {
    quantifiable: bool,
    // Names in other alternatives of this disjunction may be reused. On closing the
    // group they all become visible to the remainder of the enclosing alternative.
    start: usize,
    alternatives: Vec<String>,
}

pub(super) fn validate(body: &str, unicode: bool, sets: bool) -> Result<(), &'static str> {
    let mut parser = Parser {
        rest: body,
        unicode,
        sets,
        named: unicode,
        captures: 0,
        highest_reference: 0,
        references: Vec::new(),
        names: HashSet::new(),
    };
    parser.pattern()?;
    // Legacy \k is an identity escape unless a named capture occurs anywhere, even
    // after the reference. Only that combination needs a second pass.
    if !unicode && !parser.names.is_empty() && body.contains("\\k") {
        parser.rest = body;
        parser.named = true;
        parser.names.clear();
        parser.captures = 0;
        parser.pattern()?;
    }
    Ok(())
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<char> {
        self.rest.chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.rest = &self.rest[c.len_utf8()..];
        Some(c)
    }

    fn eat(&mut self, prefix: &str) -> bool {
        if let Some(rest) = self.rest.strip_prefix(prefix) {
            self.rest = rest;
            true
        } else {
            false
        }
    }

    fn digits(&mut self) -> &'a str {
        let before = self.rest;
        self.rest = before.trim_start_matches(|c: char| c.is_ascii_digit());
        &before[..before.len() - self.rest.len()]
    }

    fn bounds(&mut self) -> Result<bool, &'static str> {
        let start = self.rest;
        let min = self.digits();
        let max = if self.eat(",") { self.digits() } else { min };
        if min.is_empty() || !self.eat("}") {
            self.rest = start;
            return Ok(false);
        }
        if !max.is_empty() {
            let min = min.trim_start_matches('0');
            let max = max.trim_start_matches('0');
            if (min.len(), min) > (max.len(), max) {
                return Err("reversed quantifier bounds");
            }
        }
        Ok(true)
    }

    fn pattern(&mut self) -> Result<(), &'static str> {
        let mut stack = Vec::new();
        let mut group = Group::default();
        let mut active = Vec::<String>::new();
        let mut repeat = false;
        while let Some(c) = self.bump() {
            repeat = match c {
                '^' | '$' => false,
                '(' => {
                    let quantifiable = self.open(&mut active)?;
                    stack.push(group);
                    group = Group {
                        quantifiable,
                        start: active.len(),
                        alternatives: Vec::new(),
                    };
                    false
                }
                ')' => {
                    let quantifiable = group.quantifiable;
                    active.append(&mut group.alternatives);
                    group = stack.pop().ok_or("unmatched closing parenthesis")?;
                    quantifiable
                }
                '|' => {
                    group.alternatives.extend(active.drain(group.start..));
                    false
                }
                '[' => {
                    self.class()?;
                    true
                }
                '\\' => !matches!(self.escape(false)?, Atom::Assertion),
                '{' if !self.bounds()? => {
                    if self.unicode {
                        return Err("incomplete quantifier");
                    }
                    true
                }
                '*' | '+' | '?' | '{' => {
                    if !repeat {
                        return Err("nothing to repeat");
                    }
                    self.eat("?");
                    false
                }
                '}' | ']' if self.unicode => return Err("unmatched delimiter"),
                _ => true,
            };
        }
        if !stack.is_empty() {
            return Err("unclosed group");
        }
        if self.highest_reference > self.captures
            || self.references.iter().any(|n| !self.names.contains(n))
        {
            return Err("unknown capture reference");
        }
        Ok(())
    }

    fn open(&mut self, active: &mut Vec<String>) -> Result<bool, &'static str> {
        if self.eat("?") {
            if self.eat(":") {
                return Ok(true);
            }
            if self.eat("=") || self.eat("!") {
                return Ok(!self.unicode);
            }
            if !self.eat("<") {
                return self.modifiers();
            }
            if self.eat("=") || self.eat("!") {
                return Ok(false);
            }
            let name = self.name()?;
            if !self.names.insert(name.clone()) && active.contains(&name) {
                return Err("duplicate capture name");
            }
            active.push(name);
        }
        self.captures += 1;
        Ok(true)
    }

    fn modifiers(&mut self) -> Result<bool, &'static str> {
        let mut seen = 0;
        let mut minus = false;
        while let Some(c) = self.bump() {
            match c {
                'i' | 'm' | 's' => {
                    let bit = 1 << (c as u8 - b'a');
                    if seen & bit != 0 {
                        return Err("duplicate modifier");
                    }
                    seen |= bit;
                }
                '-' if !minus => minus = true,
                ':' if seen != 0 => return Ok(true),
                _ => break,
            }
        }
        Err("invalid group")
    }

    fn name(&mut self) -> Result<String, &'static str> {
        let mut name = String::new();
        while let Some(mut c) = self.bump() {
            if c == '>' && !name.is_empty() {
                return Ok(name);
            }
            if c == '\\' && self.eat("u") {
                c = char::from_u32(self.code_point()?).ok_or("invalid group name")?;
            }
            let valid = if name.is_empty() {
                unicode_id_start::is_id_start(c)
            } else {
                unicode_id_start::is_id_continue(c) || matches!(c, '\u{200c}' | '\u{200d}')
            };
            if !valid && !matches!(c, '$' | '_') {
                return Err("invalid group name");
            }
            name.push(c);
        }
        Err("unclosed group name")
    }

    fn code_point(&mut self) -> Result<u32, &'static str> {
        let braced = self.rest.starts_with('{');
        let high = escaped_code(&mut self.rest, true)?;
        if !braced
            && (0xd800..=0xdbff).contains(&high)
            && let Some(mut rest) = self.rest.strip_prefix("\\u")
            && !rest.starts_with('{')
            && let Ok(low @ 0xdc00..=0xdfff) = escaped_code(&mut rest, true)
        {
            self.rest = rest;
            return Ok(0x10000 + (high - 0xd800) * 1024 + low - 0xdc00);
        }
        Ok(high)
    }

    fn escape(&mut self, in_class: bool) -> Result<Atom, &'static str> {
        let c = self.bump().ok_or("trailing escape")?;
        let value = match c {
            'b' | 'B' if !in_class => return Ok(Atom::Assertion),
            'd' | 'D' | 's' | 'S' | 'w' | 'W' => return Ok(Atom::Set(false)),
            'p' | 'P' if self.unicode => {
                let (key, rest) = self
                    .rest
                    .strip_prefix('{')
                    .and_then(|r| r.split_once('}'))
                    .ok_or("bad property escape")?;
                let strings =
                    properties::valid(key, self.sets).ok_or("unknown Unicode property")?;
                if strings && c == 'P' {
                    return Err("negated string property");
                }
                self.rest = rest;
                return Ok(Atom::Set(strings));
            }
            'k' if self.named && !in_class => {
                if !self.eat("<") {
                    return Err("missing reference name");
                }
                let name = self.name()?;
                self.references.push(name);
                return Ok(Atom::Set(false));
            }
            'k' if self.named => return Err("invalid class escape"),
            '1'..='9' if !in_class => {
                let mut number = c as usize - '0' as usize;
                for digit in self.digits().bytes() {
                    number = number
                        .saturating_mul(10)
                        .saturating_add((digit - b'0') as usize);
                }
                if self.unicode {
                    self.highest_reference = self.highest_reference.max(number);
                }
                return Ok(Atom::Set(false));
            }
            '0' if !self.peek().is_some_and(|c| c.is_ascii_digit()) => 0,
            '0'..='7' if !self.unicode => {
                let mut n = c as u32 - '0' as u32;
                for _ in 0..if n < 4 { 2 } else { 1 } {
                    let Some(digit) = self.peek().and_then(|d| d.to_digit(8)) else {
                        break;
                    };
                    self.bump();
                    n = n * 8 + digit;
                }
                n
            }
            'c' if self.peek().is_some_and(|ch| {
                ch.is_ascii_alphabetic()
                    || (in_class && !self.unicode && (ch == '_' || ch.is_ascii_digit()))
            }) =>
            {
                self.bump().unwrap() as u32 % 32
            }
            'x' | 'u' => {
                let start = self.rest;
                let result = if self.unicode && c == 'u' {
                    self.code_point()
                } else if c == 'u' && start.starts_with('{') {
                    Err("legacy unicode escape")
                } else {
                    escaped_code(&mut self.rest, c == 'u')
                };
                match result {
                    Ok(value) => value,
                    Err(e) if self.unicode => return Err(e),
                    Err(_) => {
                        self.rest = start;
                        c as u32
                    }
                }
            }
            'n' => 10,
            't' => 9,
            'v' => 11,
            'r' => 13,
            'f' => 12,
            'b' => 8,
            _ if !self.unicode
                || "^$\\.*+?()[]{}|/".contains(c)
                || (in_class && (c == '-' || self.sets && "&-!#%,:;<=>@`~".contains(c))) =>
            {
                c as u32
            }
            _ => return Err("invalid escape"),
        };
        Ok(Atom::Char(value))
    }
}
