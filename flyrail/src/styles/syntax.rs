//! CSS component values for the scope and origin passes. A block occupies one sibling slot;
//! its children follow it in source order. Keep offsets into the original UTF-8, not copied text.
use std::borrow::Cow;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Kind {
    Name,
    Id,
    Hash,
    At,
    Function,
    Parens,
    Brackets,
    Block,
    Quoted,
    Url,
    Bad,
    TooDeep,
    Other,
    Delim(u8),
}

#[derive(Debug)]
pub(super) struct Token {
    pub kind: Kind,
    pub start: usize,
    pub end: usize,
    pub stop: usize,
    size: usize,
}

impl Token {
    pub fn name<'a>(&self, css: &'a str) -> Cow<'a, str> {
        let start = self.start + usize::from(matches!(self.kind, Kind::Id | Kind::Hash | Kind::At));
        let end = self.end - usize::from(self.kind == Kind::Function);
        let raw = &css[start..end];
        if !raw.contains('\\') {
            return raw.into();
        }
        let mut out = String::new();
        let mut rest = raw;
        while let Some((head, tail)) = rest.split_once('\\') {
            out.push_str(head);
            let (ch, len) = escape(tail);
            out.push(ch);
            rest = &tail[len..];
        }
        out.push_str(rest);
        out.into()
    }
}

#[derive(Clone, Copy)]
pub(super) struct Values<'a>(pub &'a [Token]);

impl<'a> Iterator for Values<'a> {
    type Item = (&'a Token, Self);
    fn next(&mut self) -> Option<Self::Item> {
        let token = self.0.first()?;
        let (block, rest) = self.0.split_at(token.size);
        self.0 = rest;
        Some((token, Self(&block[1..])))
    }
}

fn space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 12)
}
fn newline(c: u8) -> bool {
    matches!(c, b'\n' | b'\r' | 12)
}
fn initial(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_' || c >= 128
}
fn escaped(s: &[u8]) -> bool {
    matches!(s, [b'\\', c, ..] if !newline(*c))
}
fn ident(s: &[u8]) -> bool {
    let rest = s.strip_prefix(b"-").unwrap_or(s);
    rest.first().is_some_and(|&c| initial(c) || c == b'-') || escaped(rest)
}

pub(super) fn escape(text: &str) -> (char, usize) {
    let bytes = text.as_bytes();
    let digits = bytes
        .iter()
        .take(6)
        .take_while(|c| c.is_ascii_hexdigit())
        .count();
    if digits == 0 {
        let c = text.chars().next().unwrap();
        return (c, c.len_utf8());
    }
    let value = u32::from_str_radix(&text[..digits], 16).unwrap();
    let ch = char::from_u32(value)
        .filter(|&c| c != '\0')
        .unwrap_or(char::REPLACEMENT_CHARACTER);
    let extra = if bytes[digits..].starts_with(b"\r\n") {
        2
    } else {
        usize::from(bytes.get(digits).is_some_and(|&c| space(c)))
    };
    (ch, digits + extra)
}

fn name_end(css: &str, mut i: usize) -> usize {
    let bytes = css.as_bytes();
    while let Some(&c) = bytes.get(i) {
        if initial(c) || c == b'-' || c.is_ascii_digit() {
            i += 1;
        } else if escaped(&bytes[i..]) {
            i += 1 + escape(&css[i + 1..]).1;
        } else {
            break;
        }
    }
    i
}

fn literal(css: &str, mut i: usize, stop: u8) -> (Kind, usize) {
    let bytes = css.as_bytes();
    let url = stop == b')';
    let mut kind = if url { Kind::Url } else { Kind::Quoted };
    while let Some(&c) = bytes.get(i) {
        if c == stop {
            return (kind, i + 1);
        }
        if !url && newline(c) {
            return (Kind::Bad, i);
        }
        if escaped(&bytes[i..]) {
            i += 1 + escape(&css[i + 1..]).1;
            continue;
        }
        if url && (matches!(c, b'(' | b'\'' | b'"' | b'\\') || (c < 32 && !space(c))) {
            kind = Kind::Bad;
        }
        if !url && c == b'\\' && i + 1 < bytes.len() {
            i += if bytes[i + 1..].starts_with(b"\r\n") {
                2
            } else {
                1
            };
        }
        i += 1;
    }
    (Kind::Bad, i)
}

pub(super) fn parse(css: &str) -> Vec<Token> {
    #[cfg(all(feature = "css-bench", feature = "profile"))]
    super::trial::PARSED_BYTES.fetch_add(css.len(), std::sync::atomic::Ordering::Relaxed);
    use Kind::*;
    let bytes = css.as_bytes();
    // Most values contain a few bytes per token. Cap the estimate for long strings and data URLs.
    let mut tokens: Vec<Token> = Vec::with_capacity((css.len() / 3).min(4096));
    let mut stack = Vec::new();
    let mut i = 0;
    while let Some(&c) = bytes.get(i) {
        let start = i;
        i += 1;
        if stack.last().is_some_and(|&(_, close)| close == c) {
            let (index, _): (usize, u8) = stack.pop().unwrap();
            tokens[index].size = tokens.len() - index;
            tokens[index].stop = i;
            continue;
        }
        let mut close = None;
        let kind = match c {
            c if space(c) => continue,
            b'/' if bytes.get(i) == Some(&b'*') => {
                i += 1;
                i = css[i..].find("*/").map_or(bytes.len(), |n| i + n + 2);
                continue;
            }
            b'\'' | b'"' => {
                let (kind, end) = literal(css, i, c);
                i = end;
                kind
            }
            b'{' => {
                close = Some(b'}');
                Block
            }
            b'(' => {
                close = Some(b')');
                Parens
            }
            b'[' => {
                close = Some(b']');
                Brackets
            }
            b'@' if ident(&bytes[i..]) => {
                i = name_end(css, i);
                At
            }
            b'#' => {
                let id = ident(&bytes[i..]);
                i = name_end(css, i);
                if id { Id } else { Hash }
            }
            _ if ident(&bytes[start..]) => {
                i = name_end(css, start);
                if bytes.get(i) != Some(&b'(') {
                    Name
                } else {
                    i += 1;
                    let function = Token {
                        kind: Function,
                        start,
                        end: i,
                        stop: i,
                        size: 1,
                    };
                    let mut arg = i;
                    while bytes.get(arg).is_some_and(|&c| space(c)) {
                        arg += 1;
                    }
                    if function.name(css).eq_ignore_ascii_case("url")
                        && !matches!(bytes.get(arg), Some(b'\'' | b'"'))
                    {
                        let (kind, end) = literal(css, arg, b')');
                        i = end;
                        kind
                    } else {
                        close = Some(b')');
                        Function
                    }
                }
            }
            b'0'..=b'9' => {
                i = name_end(css, start);
                Other
            }
            _ => Delim(c),
        };
        if let Some(end) = close {
            // Bound subsequent recursive visitors even on malformed input.
            if stack.len() == 256 {
                return vec![Token {
                    kind: TooDeep,
                    start,
                    end: i,
                    stop: i,
                    size: 1,
                }];
            }
            stack.push((tokens.len(), end));
        }
        tokens.push(Token {
            kind,
            start,
            end: i,
            stop: i,
            size: 1,
        });
    }
    for (index, _) in stack {
        tokens[index].kind = Bad;
        tokens[index].size = tokens.len() - index;
        tokens[index].stop = bytes.len();
    }
    tokens
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn punctuation_inside_values_does_not_close_the_rule() {
        let text = r#".\66 oo{--x:{a:'}'};background:url(data:,{};);&:is(.x,[data-v="}"]){color:red}}.after{}"#;
        let tokens = parse(text);
        let top: Vec<_> = Values(&tokens).collect();
        assert_eq!(top[1].0.name(text), "foo");
        assert_eq!(top[4].0.name(text), "after");
        let mut children = top[2].1;
        assert_eq!(children.next().unwrap().0.name(text), "--x");
        assert_eq!(children.filter(|(t, _)| t.kind == Kind::Block).count(), 2);
    }
}
