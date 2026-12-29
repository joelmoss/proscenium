// Throwaway parser trial. Tokens borrow the input. The grammar, not the previous token,
// decides when to switch to template, regexp or JSX text.
use crate::emit::{Plan, Text};
use oxc_allocator::Allocator;
use oxc_regular_expression::LiteralParser;
use std::borrow::Cow;

pub type Result<T, E = String> = std::result::Result<T, E>;

pub const LINE_ENDS: [char; 4] = ['\r', '\n', '\u{2028}', '\u{2029}'];

pub struct Lexer<'a> {
    pub source: &'a str,
    pub gap: &'a str,
    pub plan: Option<Box<Plan<'a>>>,
    pub token: &'a str,
    pub line_break: bool,
    pub rest: &'a str,
    pub size: usize,
    pattern_arena: Allocator,
}

pub fn identifier(s: &str) -> bool {
    match s.as_bytes().first() {
        Some(b'a'..=b'z' | b'A'..=b'Z' | b'_' | b'$') => true,
        Some(128..) => unicode_id_start::is_id_start_unicode(s.chars().next().unwrap()),
        _ => false,
    }
}

fn word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}

// Both lexical goals use IdentifierPart. Only JSX admits a hyphen after the first character.
pub fn identifier_len(s: &str, jsx: bool) -> usize {
    if !identifier(s) {
        return 0;
    }
    identifier_end(s, s.chars().next().unwrap().len_utf8(), jsx)
}

fn identifier_end(s: &str, mut i: usize, jsx: bool) -> usize {
    while let Some(&b) = s.as_bytes().get(i) {
        if word(b) || (jsx && b == b'-') {
            i += 1;
        } else if !b.is_ascii() {
            let c = s[i..].chars().next().unwrap();
            if !matches!(c, '\u{200c}' | '\u{200d}') && !unicode_id_start::is_id_continue_unicode(c)
            {
                break;
            }
            i += c.len_utf8();
        } else {
            break;
        }
    }
    i
}

// Every run, including the one after a separator, needs a digit of the same radix.
fn digits(bytes: &[u8], mut i: usize, radix: u32) -> Result<usize, &'static str> {
    loop {
        let start = i;
        while bytes.get(i).is_some_and(|&b| (b as char).is_digit(radix)) {
            i += 1;
        }
        if i == start {
            return Err("missing digits");
        }
        if bytes.get(i) != Some(&b'_') {
            return Ok(i);
        }
        i += 1;
    }
}

fn number(source: &str) -> Result<usize, &'static str> {
    let bytes = source.as_bytes();
    let radix = match bytes {
        [b'0', b'x' | b'X', ..] => 16,
        [b'0', b'b' | b'B', ..] => 2,
        [b'0', b'o' | b'O', ..] => 8,
        _ => 10,
    };
    let mut i = if radix != 10 {
        digits(bytes, 2, radix)?
    } else {
        match bytes[0] {
            b'0' => 1, // A leading zero is the entire integer part in module code.
            b'.' => 0, // The lexer already saw a digit after the dot.
            _ => digits(bytes, 0, 10)?,
        }
    };
    if bytes.get(i) == Some(&b'n') {
        i += 1;
    } else if radix == 10 {
        if bytes.get(i) == Some(&b'.') {
            i += 1;
            if bytes.get(i).is_some_and(u8::is_ascii_digit) {
                i = digits(bytes, i, 10)?;
            }
        }
        if matches!(bytes.get(i), Some(b'e' | b'E')) {
            i += 1;
            if matches!(bytes.get(i), Some(b'+' | b'-')) {
                i += 1;
            }
            i = digits(bytes, i, 10)?;
        }
    }
    // The same boundary applies to BigInts: `1n in obj` cannot lose the first space.
    if matches!(bytes.get(i), Some(b'0'..=b'9' | b'\\')) || identifier(&source[i..]) {
        return Err("invalid numeric suffix");
    }
    Ok(i)
}

fn operator(bytes: &[u8]) -> usize {
    match bytes {
        [b'>', b'>', b'>', b'=', ..] => 4,
        [b'.', b'.', b'.', ..] | [b'>', b'>', b'>', ..] => 3,
        [a, b, b'=', ..] if a == b && b"=<>*&|?".contains(a) => 3,
        [b'!', b'=', b'=', ..] => 3,
        [a, b'=', ..] if b"!%=<>+-*/&|^".contains(a) => 2,
        [a, b, ..] if a == b && b"<>+-*&|?".contains(a) => 2,
        [b'?', b'.', b'0'..=b'9', ..] => 1, // conditional followed by a decimal literal
        [b'=', b'>', ..] | [b'?', b'.', ..] => 2,
        _ => 1,
    }
}

impl<'a> Lexer<'a> {
    pub fn new(source: &'a str) -> Result<Self> {
        let mut lexer = Self {
            source,
            plan: None,
            gap: "",
            token: "",
            rest: source,
            size: source.len(),
            pattern_arena: Allocator::default(),
            line_break: false,
        };
        if source.starts_with("#!") {
            lexer.rest = source.split_once('\n').map_or("", |(_, rest)| rest);
        }
        lexer.advance()?;
        Ok(lexer)
    }

    pub fn error(&self, expected: &str) -> String {
        format!(
            "expected {expected} at byte {}, got {:?}",
            self.size - self.rest.len() - self.token.len(),
            self.token
        )
    }

    pub fn mark(&self) -> usize {
        self.plan.as_ref().map_or(0, |plan| plan.len())
    }

    pub fn offset(&self) -> usize {
        self.size - self.rest.len() - self.token.len()
    }

    // The lexer gets the first byte of a regexp or template as a token. Once the parser
    // establishes the lexical goal, keep the entire literal span intact for both printers.
    pub fn extend(&mut self, rest: &'a str) {
        self.token = &self.source[self.offset()..self.size - rest.len()];
        self.rest = rest;
    }

    pub fn advance(&mut self) -> Result<&'a str> {
        let old = self.token;
        let rest = self.rest;
        if let Some(plan) = &mut self.plan
            && !old.is_empty()
        {
            plan.push(
                Text::Source(old),
                self.gap,
                self.size - rest.len() - old.len(),
            );
        }
        self.skip_trivia()?;
        let s = self.rest;
        let bytes = s.as_bytes();
        let Some(&first) = bytes.first() else {
            self.token = "";
            return Ok(old);
        };
        let len = match first {
            b'a'..=b'z' | b'A'..=b'Z' | b'_' | b'$' | 128.. => {
                let n = identifier_len(s, false);
                if n == 0 {
                    return Err(format!(
                        "unsupported non-ASCII token at byte {}",
                        self.size - s.len()
                    ));
                }
                n
            }
            b'0'..=b'9' | b'.' if first != b'.' || bytes.get(1).is_some_and(u8::is_ascii_digit) => {
                number(s).map_err(|reason| format!("{reason} at byte {}", self.size - s.len()))?
            }
            b'\'' | b'"' => {
                let mut i = 1;
                loop {
                    match bytes.get(i) {
                        Some(c) if *c == first => break i + 1,
                        Some(b'\\') => i = self.escape_end(s, i)?,
                        Some(b'\n' | b'\r') | None => return Err("unclosed string".into()),
                        _ => i += 1,
                    }
                }
            }
            _ => operator(bytes),
        };
        self.gap = &rest[..rest.len() - s.len()];
        (self.token, self.rest) = s.split_at(len);
        Ok(old)
    }

    // Both scanners pass a suffix of the source. Validate without allocating a cooked string.
    pub fn escape_end(&self, text: &str, slash: usize) -> Result<usize> {
        let mut rest = &text[slash + 1..];
        escape(&mut rest).map_err(|reason| {
            let offset = self.size - text.len() + slash;
            format!("{reason} at byte {offset}")
        })?;
        Ok(text.len() - rest.len())
    }

    // In a JSX tag whitespace and comments separate tokens, but the next token may be a
    // quoted attribute, not a JavaScript string. Don't read past the trivia.
    pub fn skip_trivia(&mut self) -> Result<()> {
        self.line_break = false;
        while let Some(&first) = self.rest.as_bytes().first() {
            let s = self.rest;
            match first {
                b' ' | b'\t' | b'\n' | b'\r' | 11 | 12 => {
                    self.line_break |= matches!(first, b'\r' | b'\n');
                    self.rest = &s[1..];
                }
                128.. => {
                    let c = s.chars().next().unwrap();
                    if c != '\u{feff}' && (!c.is_whitespace() || c == '\u{85}') {
                        break;
                    }
                    self.line_break |= matches!(c, '\u{2028}' | '\u{2029}');
                    self.rest = &s[c.len_utf8()..];
                }
                b'/' if s.starts_with("//") => {
                    self.rest = &s[s.find(LINE_ENDS).unwrap_or(s.len())..];
                }
                b'/' if s.starts_with("/*") => {
                    let (comment, rest) = s[2..].split_once("*/").ok_or("unclosed comment")?;
                    self.line_break |= comment.contains(LINE_ENDS);
                    self.rest = rest;
                }
                _ => break,
            }
        }
        Ok(())
    }

    pub fn eat(&mut self, token: &str) -> Result<bool> {
        if self.token != token {
            return Ok(false);
        }
        self.advance()?;
        Ok(true)
    }

    pub fn expect(&mut self, token: &str) -> Result<()> {
        if self.eat(token)? {
            Ok(())
        } else {
            Err(self.error(token))
        }
    }

    pub fn name(&mut self) -> Result<&'a str> {
        if identifier(self.token) {
            self.advance()
        } else {
            Err(self.error("identifier"))
        }
    }

    // A property key is not a binding. Keep the spelling for printing, even when
    // Unicode escapes split the identifier across several ordinary lexer tokens.
    pub fn escaped_property(&mut self) -> Result<&'a str> {
        let source = &self.source[self.offset()..];
        let mut i = if self.token == "\\" {
            0
        } else {
            self.token.len()
        };
        while source[i..].starts_with('\\') {
            let mut rest = source[i..]
                .strip_prefix("\\u")
                .ok_or("expected Unicode escape")?;
            let code = escaped_code(&mut rest, true)?;
            let c = char::from_u32(code).ok_or("invalid property name")?;
            let valid = match c {
                '$' | '_' => true,
                _ if i == 0 => unicode_id_start::is_id_start(c),
                '\u{200c}' | '\u{200d}' => true,
                _ => unicode_id_start::is_id_continue(c),
            };
            if !valid {
                return Err(self.error("identifier character"));
            }
            i = identifier_end(source, source.len() - rest.len(), false);
        }
        self.extend(&source[i..]);
        self.advance()
    }

    pub fn regexp(&mut self) -> Result<()> {
        // The expression parser chose this lexical goal. For `/=`, the `=` belongs
        // to the pattern even though the operator scanner already consumed it.
        let start = self.offset();
        let body = &self.source[start + 1..];
        let mut class = false;
        let mut escaped = false;
        let mut needs_parser = false;
        for (i, c) in body.char_indices() {
            match c {
                '\n' | '\r' | '\u{2028}' | '\u{2029}' => break,
                _ if escaped => escaped = false,
                '\\' => {
                    escaped = true;
                    needs_parser = true;
                }
                '[' => {
                    class = true;
                    needs_parser = true;
                }
                ']' => {
                    class = false;
                    needs_parser = true;
                }
                '(' | ')' | '{' | '}' | '+' | '?' | '*' => needs_parser = true,
                '/' if !class => {
                    let after = &body[i + 1..];
                    let (rest, unicode) = regexp_flags(after, start + i + 2)?;
                    // Plain characters, anchors, dots and alternatives cannot form
                    // a syntax error by themselves. Never compile or run a pattern.
                    if needs_parser {
                        self.pattern_arena.reset();
                        LiteralParser::new(
                            &self.pattern_arena,
                            &body[..i],
                            unicode,
                            Default::default(),
                        )
                        .parse()
                        .map_err(|e| format!("invalid regular expression at byte {start}: {e}"))?;
                    }
                    self.extend(rest);
                    self.advance()?;
                    return Ok(());
                }
                _ => {}
            }
        }
        Err(format!("unclosed regular expression at byte {start}"))
    }
}

// Only u and v affect the pattern grammar. A following IdentifierPart belongs
// to the literal, even if it cannot start an identifier on its own.
fn regexp_flags(mut rest: &str, mut offset: usize) -> Result<(&str, Option<&'static str>)> {
    let mut seen = 0u32;
    let mut unicode = None;
    while let Some(c) = rest.chars().next() {
        match c {
            'u' | 'v' => {
                if unicode.is_some() {
                    return Err(format!(
                        "conflicting regular expression flags at byte {offset}"
                    ));
                }
                unicode = Some(if c == 'u' { "u" } else { "v" });
            }
            'd' | 'g' | 'i' | 'm' | 's' | 'y' => {
                let bit = 1 << (c as u8 - b'a');
                if seen & bit != 0 {
                    return Err(format!(
                        "duplicate regular expression flag at byte {offset}"
                    ));
                }
                seen |= bit;
            }
            '\\' | '$' | '_' | '\u{200c}' | '\u{200d}' => {
                return Err(format!("invalid regular expression flag at byte {offset}"));
            }
            _ if c.is_ascii_alphanumeric()
                || (!c.is_ascii() && unicode_id_start::is_id_continue_unicode(c)) =>
            {
                return Err(format!("invalid regular expression flag at byte {offset}"));
            }
            _ => break,
        }
        rest = &rest[1..];
        offset += 1;
    }
    Ok((rest, unicode))
}

fn escaped_code(s: &mut &str, unicode: bool) -> Result<u32, &'static str> {
    let digits;
    if unicode && s.starts_with('{') {
        let body = &s[1..];
        let end = body.trim_start_matches(|c: char| c.is_ascii_hexdigit());
        *s = end.strip_prefix('}').ok_or("unclosed unicode escape")?;
        digits = &body[..body.len() - end.len()];
    } else {
        (digits, *s) = s
            .split_at_checked(if unicode { 4 } else { 2 })
            .ok_or("short escape")?;
    }
    // from_str_radix accepts a leading plus, but neither escape syntax does.
    if digits.starts_with('+') {
        return Err("bad escape");
    }
    let code = u32::from_str_radix(digits, 16).map_err(|_| "bad escape")?;
    if code > 0x10ffff {
        return Err("unicode escape out of range");
    }
    Ok(code)
}

// Consume the escape after a backslash. A continuation contributes no character.
// JS strings can contain lone UTF-16 surrogates, so don't require a Rust char here.
fn escape(s: &mut &str) -> Result<Option<u32>, &'static str> {
    let c = s.chars().next().ok_or("short escape")?;
    *s = &s[c.len_utf8()..];
    let value = match c {
        'n' => '\n',
        'r' => '\r',
        't' => '\t',
        'b' => '\x08',
        'f' => '\x0c',
        'v' => '\x0b',
        '0' if !s.starts_with(|c: char| c.is_ascii_digit()) => '\0',
        '0'..='9' => return Err("numeric escape in module"),
        '\n' | '\u{2028}' | '\u{2029}' => return Ok(None),
        '\r' => {
            *s = s.strip_prefix('\n').unwrap_or(*s);
            return Ok(None);
        }
        'x' | 'u' => return escaped_code(s, c == 'u').map(Some),
        other => other,
    };
    Ok(Some(value as u32))
}

// Compare a string or identifier with a fixed ASCII key without allocating. A lone
// surrogate is legal in a string key but cannot match any character in the key.
pub fn matches_key(mut raw: &str, mut key: &str) -> Result<bool> {
    while raw.len() > key.len() {
        let Some((prefix, rest)) = raw.split_once('\\') else {
            return Ok(false);
        };
        let Some(tail) = key.strip_prefix(prefix) else {
            return Ok(false);
        };
        key = tail;
        raw = rest;
        if let Some(code) = escape(&mut raw)? {
            let Some(tail) = char::from_u32(code).and_then(|c| key.strip_prefix(c)) else {
                return Ok(false);
            };
            key = tail;
        }
    }
    Ok(raw == key)
}

// Compare module names by their string values, not the source spelling. Ordinary
// strings and JSX attributes stay in the source buffer.
pub fn cook(raw: &str) -> Result<Cow<'_, str>> {
    if !raw.contains('\\') {
        return Ok(Cow::Borrowed(raw));
    }
    let mut path = String::with_capacity(raw.len());
    let mut s = raw;
    while let Some((prefix, rest)) = s.split_once('\\') {
        path.push_str(prefix);
        s = rest;
        let Some(mut code) = escape(&mut s)? else {
            continue;
        };
        if (0xd800..=0xdbff).contains(&code) {
            s = s.strip_prefix("\\u").ok_or("unpaired surrogate")?;
            let low = escaped_code(&mut s, true)?;
            if !(0xdc00..=0xdfff).contains(&low) {
                return Err("unpaired surrogate".into());
            }
            code = 0x10000 + ((code - 0xd800) << 10) + low - 0xdc00;
        }
        path.push(char::from_u32(code).ok_or("unpaired surrogate")?);
    }
    path.push_str(s);
    Ok(Cow::Owned(path))
}
