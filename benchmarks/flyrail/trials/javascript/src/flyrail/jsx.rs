use super::Parser;
use crate::emit::{Helper, Role, Text};
use crate::lexer::Result;
use std::borrow::Cow;

// JSX whitespace differs from both HTML and JS strings. Only trim the edges adjacent to
// line breaks. A single space between an expression and another element is significant.
fn child_text(raw: &str) -> Cow<'_, str> {
    if !raw.contains(['\n', '\r', '\t']) {
        return Cow::Borrowed(raw);
    }
    let mut text = String::new();
    let mut lines = raw.split(['\r', '\n']).enumerate().peekable();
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
        for c in line.chars() {
            text.push(if c == '\t' { ' ' } else { c });
        }
    }
    Cow::Owned(text)
}

fn decode(value: Cow<'_, str>) -> Result<Cow<'_, str>> {
    if !value.contains('&') {
        return Ok(value);
    }
    let mut text = String::new();
    let mut tail = value.as_ref();
    while let Some((before, after)) = tail.split_once('&') {
        text.push_str(before);
        if let Some((name, rest)) = after.split_once(';')
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'#')
        {
            let c = match name {
                "amp" => '&',
                "gt" => '>',
                "lt" => '<',
                "quot" => '"',
                "apos" => '\'',
                "nbsp" => '\u{a0}',
                _ => {
                    let code = if let Some(hex) = name.strip_prefix("#x") {
                        u32::from_str_radix(hex, 16).ok()
                    } else {
                        name.strip_prefix('#').and_then(|s| s.parse().ok())
                    };
                    code.and_then(char::from_u32)
                        .ok_or_else(|| format!("unsupported JSX entity &{name};"))?
                }
            };
            text.push(c);
            tail = rest;
        } else {
            text.push('&');
            tail = after;
        }
    }
    text.push_str(tail);
    Ok(Cow::Owned(text))
}

impl<'a> Parser<'a> {
    fn jsx_name(&mut self) -> &'a str {
        let s = self.lex.rest;
        let len = s
            .bytes()
            .take_while(|c| c.is_ascii_alphanumeric() || b"_$.:-".contains(c))
            .count();
        self.lex.rest = &s[len..];
        &s[..len]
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

    pub(super) fn element(&mut self, offset: usize, gap: &'a str) -> Result<()> {
        self.lex.token = "";
        let name = self.jsx_name();
        let call = self.lex.mark();
        if let Some(plan) = &mut self.lex.plan {
            plan.push(Text::Runtime(Helper::Jsx), gap, offset);
            plan.generated("(", offset);
            if name.is_empty() {
                plan.push(Text::Runtime(Helper::Fragment), "", offset);
            } else if !name.contains('.')
                && (name.as_bytes()[0].is_ascii_lowercase() || name.contains(['-', ':']))
            {
                plan.push(Text::Quoted(Cow::Borrowed(name)), "", offset + 1);
            } else {
                let root = name.split('.').next().unwrap();
                plan.push(Text::Source(root), "", offset + 1);
                plan.role(Role::Reference);
                if name != root {
                    plan.generated(&name[root.len()..], offset + 1 + root.len());
                }
            }
            plan.generated(", {", offset);
        }
        let mut props = false;
        let mut key = None;
        let mut spread = false;
        let closed = loop {
            self.lex.rest = self.lex.rest.trim_start();
            let at = self.lex.size - self.lex.rest.len();
            if let Some(rest) = self.lex.rest.strip_prefix("/>") {
                self.lex.rest = rest;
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
            let attr = self.jsx_name();
            if attr.is_empty() {
                return Err("expected JSX attribute".into());
            }
            // In React 18 the config key takes precedence over the separate key argument.
            // Keep a key following a spread in the config so the last written value wins.
            let separate = attr == "key" && !spread;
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
            if let Some(value) = self.lex.rest.trim_start().strip_prefix('=') {
                let value = value.trim_start();
                let origin = self.lex.size - value.len();
                if let Some(rest) = value.strip_prefix('{') {
                    self.lex.rest = rest;
                    self.lex.advance()?;
                    self.container(false)?;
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
            } else {
                self.emit("true", at);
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
                if self.jsx_name() != name {
                    return Err(format!("mismatched closing tag for {name} at byte {at}"));
                }
                self.lex.rest = self
                    .lex
                    .rest
                    .trim_start()
                    .strip_prefix('>')
                    .ok_or("expected >")?;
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
                    indent = raw[..pos].rsplit_once(['\n', '\r']).map(|(_, tail)| tail);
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
            if children == 0 {
                if props {
                    self.emit(", ", at);
                }
                prefix = self.lex.mark();
                self.emit("children: ", at);
            } else {
                if children == 1
                    && let Some(plan) = &mut self.lex.plan
                {
                    plan.replace(call, Text::Runtime(Helper::Jsxs));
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
        let end = self.lex.size - self.lex.rest.len() - 1;
        if children > 0
            && let Some(spaces) = indent
            && let Some(plan) = &mut self.lex.plan
        {
            plan.push(Text::Layout(spaces), "", end);
        }
        if children > 1 {
            self.emit("]", end);
        }
        self.emit("}", end);
        if let Some(range) = key
            && let Some(plan) = &mut self.lex.plan
        {
            plan.move_key(range);
        }
        self.emit(")", end);
        Ok(())
    }
}
