use super::Parser;
use crate::emit::{Helper, Role, Text};
use crate::lexer::{LINE_ENDS, Result, identifier_len};
use std::borrow::Cow;

mod entities;

// JSX whitespace differs from both HTML and JS strings. Only trim the edges adjacent to
// line breaks. A single space between an expression and another element is significant.
fn child_text(raw: &str) -> Cow<'_, str> {
    if !raw.contains(LINE_ENDS) {
        return Cow::Borrowed(raw);
    }
    let mut text = String::new();
    let mut lines = raw.split(LINE_ENDS).enumerate().peekable();
    while let Some((i, mut line)) = lines.next() {
        if i > 0 {
            line = line.trim_start_matches([' ', '\t']);
        }
        if lines.peek().is_some() {
            line = line.trim_end_matches([' ', '\t']);
        }
        if line.is_empty() {
            continue;
        }
        if !text.is_empty() {
            text.push(' ');
        }
        text.push_str(line);
    }
    Cow::Owned(text)
}

// Unrecognised references are literal text. Scan only the candidate after each '&' so
// many ampersands without a semicolon still take linear time. Never decode a result twice.
fn decode(value: Cow<'_, str>) -> Result<Cow<'_, str>> {
    let mut text = String::new();
    let mut copied = 0;
    for (at, _) in value.match_indices('&') {
        let after = &value[at + 1..];
        let len = after
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'#')
            .count();
        if after.as_bytes().get(len) != Some(&b';') {
            continue;
        }
        let name = &after[..len];
        let c = if let Some(number) = name.strip_prefix('#') {
            let (digits, base) = number.strip_prefix('x').map_or((number, 10), |s| (s, 16));
            let Ok(code) = u32::from_str_radix(digits, base) else {
                continue;
            };
            if code > 0x10ffff {
                continue;
            }
            char::from_u32(code).ok_or_else(|| format!("unsupported JSX surrogate &{name};"))?
        } else {
            let Some(c) = entities::named(name) else {
                continue;
            };
            c
        };
        if copied == 0 {
            text.reserve(value.len());
        }
        text.push_str(&value[copied..at]);
        text.push(c);
        copied = at + len + 2;
    }
    if copied == 0 {
        return Ok(value);
    }
    text.push_str(&value[copied..]);
    Ok(Cow::Owned(text))
}

impl<'a> Parser<'a> {
    fn jsx_identifier(&mut self) -> Result<()> {
        let len = identifier_len(self.lex.rest, true);
        if len == 0 {
            return Err(self.lex.error("JSX identifier"));
        }
        self.lex.rest = &self.lex.rest[len..];
        Ok(())
    }

    fn jsx_name(&mut self, tag: bool) -> Result<&'a str> {
        let s = self.lex.rest;
        if tag && s.starts_with('>') {
            return Ok(""); // fragment
        }
        self.jsx_identifier()?;
        if let Some(rest) = self.lex.rest.strip_prefix(':') {
            self.lex.rest = rest;
            self.jsx_identifier()?;
        } else if tag {
            while let Some(rest) = self.lex.rest.strip_prefix('.') {
                self.lex.rest = rest;
                self.jsx_identifier()?;
            }
        }
        let name = &s[..s.len() - self.lex.rest.len()];
        if name.contains('.') && name.contains('-') {
            return Err(self.lex.error("JSX member name"));
        }
        Ok(name)
    }

    fn tag_end(&mut self) -> Result<()> {
        self.lex.skip_trivia()?;
        self.lex.rest = self
            .lex
            .rest
            .strip_prefix('>')
            .ok_or_else(|| self.lex.error(">"))?;
        Ok(())
    }

    fn emit(&mut self, s: &'static str, offset: usize) {
        if let Some(plan) = &mut self.lex.plan {
            plan.generated(s, offset);
        }
    }

    // Enter after '{'. Leave just past '}' without lexing the following JSX text as JS.
    fn container(&mut self, spread: bool) -> Result<()> {
        if spread {
            self.lex.expect("...")?;
        }
        // Each container becomes one property, argument or array element. Don't let an
        // unparenthesised sequence become multiple children or arguments.
        self.expression(1)?;
        if self.lex.token != "}" {
            return Err(self.lex.error("}"));
        }
        self.lex.token = "";
        Ok(())
    }

    // The line and column of `offset`, from one, in UTF-16 units. Elements start in source order,
    // so each call continues from the last one.
    fn position(&mut self, offset: usize) -> (u32, u32) {
        let (from, mut line, mut column) = self.position;
        let mut chars = self.lex.source[from..offset].chars().peekable();
        while let Some(c) = chars.next() {
            if c == '\r' && chars.peek() == Some(&'\n') {
                continue;
            }
            if LINE_ENDS.contains(&c) {
                line += 1;
                column = 1;
            } else {
                column += c.len_utf16() as u32;
            }
        }
        self.position = (offset, line, column);
        (line, column)
    }

    pub(super) fn element(&mut self, offset: usize, gap: &'a str) -> Result<()> {
        let dev = self.jsx.filter(|jsx| jsx.dev);
        let position = dev.map(|jsx| (jsx, self.position(offset)));
        self.lex.token = "";
        self.lex.skip_trivia()?;
        let name_at = self.lex.size - self.lex.rest.len();
        let name = self.jsx_name(true)?;
        let call = self.lex.mark();
        if let Some(plan) = &mut self.lex.plan {
            let helper = if dev.is_some() {
                Helper::JsxDev
            } else {
                Helper::Jsx
            };
            plan.push(Text::Runtime(helper), gap, offset);
            plan.generated("(", offset);
            if name.is_empty() {
                plan.push(Text::Runtime(Helper::Fragment), "", offset);
            } else if !name.contains('.')
                && (name.as_bytes()[0].is_ascii_lowercase() || name.contains(['-', ':']))
            {
                plan.push(Text::Quoted(Cow::Borrowed(name)), "", name_at);
            } else {
                let root = name.split('.').next().unwrap();
                plan.push(Text::Source(root), "", name_at);
                plan.role(Role::Reference);
                let mut at = name_at + root.len();
                for part in name.split('.').skip(1) {
                    plan.push(Text::Source("."), "", at);
                    plan.push(Text::Source(part), "", at + 1);
                    at += 1 + part.len();
                }
            }
            plan.generated(", {", offset);
        }
        let mut props = false;
        let mut key = None;
        let mut spread = false;
        let mut create = false;
        let closed = loop {
            self.lex.skip_trivia()?;
            let at = self.lex.size - self.lex.rest.len();
            if let Some(rest) = self.lex.rest.strip_prefix('/') {
                self.lex.rest = rest;
                self.tag_end()?;
                break true;
            }
            if let Some(rest) = self.lex.rest.strip_prefix('>') {
                self.lex.rest = rest;
                break false;
            }
            if let Some(rest) = self.lex.rest.strip_prefix('{') {
                self.lex.rest = rest;
                self.lex.advance()?;
                if props {
                    self.emit(", ", at);
                }
                self.container(true)?;
                props = true;
                spread = true;
                continue;
            }
            let attr = self.jsx_name(false)?;
            // In React 18 the config key takes precedence over the separate key argument.
            // Keep a key following a spread in the config so the last written value wins.
            let separate = attr == "key" && !spread;
            // jsxDEV warns about any key in the config, as if it came from the spread. Like other
            // compilers, call createElement instead, unless there is a separate key as well.
            if attr == "key" && spread && dev.is_some() && key.is_none() {
                create = true;
            }
            let start = self.lex.mark();
            if separate {
                if key.is_some() {
                    return Err("duplicate JSX key".into());
                }
                self.emit(", ", at);
            } else {
                if props {
                    self.emit(", ", at);
                }
                if let Some(plan) = &mut self.lex.plan {
                    if attr == "__proto__" {
                        plan.generated("[\"__proto__\"]", at);
                    } else if attr.contains(['-', ':']) {
                        plan.push(Text::Quoted(Cow::Borrowed(attr)), "", at);
                    } else {
                        plan.generated(attr, at);
                    }
                }
                self.emit(": ", at);
                props = true;
            }
            self.lex.skip_trivia()?;
            if let Some(rest) = self.lex.rest.strip_prefix('=') {
                self.lex.rest = rest;
                self.lex.skip_trivia()?;
                let value = self.lex.rest;
                let origin = self.lex.size - value.len();
                if let Some(rest) = value.strip_prefix('<') {
                    self.lex.rest = rest;
                    self.element(origin, "")?;
                } else if let Some(rest) = value.strip_prefix('{') {
                    self.lex.rest = rest;
                    self.lex.advance()?;
                    let first = self.lex.mark();
                    self.container(false)?;
                    if !separate
                        && attr != "__proto__"
                        && let Some(plan) = &mut self.lex.plan
                    {
                        plan.jsx_shorthand(attr, first - 2, first);
                    }
                } else if value.starts_with(['\'', '"']) {
                    let (text, rest) = value[1..]
                        .split_once(value.as_bytes()[0] as char)
                        .ok_or("unclosed attribute")?;
                    self.lex.rest = rest;
                    if let Some(plan) = &mut self.lex.plan {
                        plan.push(Text::Quoted(decode(Cow::Borrowed(text))?), "", origin);
                    }
                } else {
                    return Err("invalid JSX value".into());
                }
            } else if let Some(plan) = &mut self.lex.plan {
                plan.push(Text::Boolean(true), "", at);
            }
            if separate {
                key = Some(start..self.lex.mark());
            }
        };
        let mut children = 0;
        let mut prefix = 0;
        let mut indent = None;
        while !closed {
            let raw = self.lex.rest;
            let at = self.lex.size - raw.len();
            if let Some(rest) = raw.strip_prefix("</") {
                self.lex.rest = rest;
                self.lex.skip_trivia()?;
                if self.jsx_name(true)? != name {
                    return Err(format!("mismatched closing tag for {name} at byte {at}"));
                }
                self.tag_end()?;
                break;
            }
            let pos = raw.find(['<', '{']).ok_or("unclosed JSX element")?;
            let text = if pos > 0 {
                self.lex.rest = &raw[pos..];
                if self.lex.plan.is_none() {
                    continue;
                }
                let text = child_text(&raw[..pos]);
                if text.is_empty() {
                    indent = raw[..pos].rsplit_once(LINE_ENDS).map(|(_, tail)| tail);
                    continue;
                }
                Some(text)
            } else {
                self.lex.rest = &raw[1..];
                if raw.starts_with('{') {
                    self.lex.advance()?;
                    if self.lex.token == "}" {
                        self.lex.token = "";
                        continue;
                    }
                }
                None
            };
            if create {
                if children == 0 {
                    self.emit("}", at);
                }
                self.emit(", ", at);
            } else if children == 0 {
                if props {
                    self.emit(", ", at);
                }
                prefix = self.lex.mark();
                self.emit("children: ", at);
            } else {
                if children == 1
                    && let Some(plan) = &mut self.lex.plan
                {
                    if dev.is_none() {
                        plan.replace(call, Text::Runtime(Helper::Jsxs));
                    }
                    plan.replace(prefix, Text::Generated("children: ["));
                }
                self.emit(", ", at);
            }
            children += 1;
            if let Some(spaces) = indent.take()
                && let Some(plan) = &mut self.lex.plan
            {
                plan.push(Text::Layout(spaces), "", at);
            }
            if let Some(text) = text {
                if let Some(plan) = &mut self.lex.plan {
                    plan.push(Text::Quoted(decode(text)?), "", at);
                }
            } else if raw.starts_with('<') {
                self.element(at, "")?;
            } else {
                self.container(false)?;
            }
        }
        if let Some(plan) = &mut self.lex.plan {
            if !create && children == 1 {
                plan.jsx_shorthand("children", prefix, prefix + 1);
            }
        } else {
            self.jsx_imports[usize::from(create)] = true;
        }
        let end = self.lex.size - self.lex.rest.len() - 1;
        if children > 0
            && let Some(spaces) = indent
            && let Some(plan) = &mut self.lex.plan
        {
            plan.push(Text::Layout(spaces), "", end);
        }
        if !create && children > 1 {
            self.emit("]", end);
        }
        if !create || children == 0 {
            self.emit("}", end);
        }
        if let Some(plan) = &mut self.lex.plan {
            let keyed = key.is_some();
            if let Some(range) = key {
                plan.move_key(range);
            }
            if create {
                plan.replace(call, Text::Runtime(Helper::CreateElement));
            } else if let Some((jsx, (line, column))) = position {
                plan.generated(if keyed { "," } else { ",void 0," }, end);
                plan.push(Text::Boolean(children > 1), "", end);
                plan.generated(",{fileName:", end);
                plan.push(Text::Quoted(Cow::Borrowed(jsx.file.as_str())), "", end);
                plan.generated(",lineNumber:", end);
                plan.push(Text::Integer(line), "", end);
                plan.generated(",columnNumber:", end);
                plan.push(Text::Integer(column), "", end);
                plan.generated("}", end);
            }
        }
        self.emit(")", end);
        Ok(())
    }
}
