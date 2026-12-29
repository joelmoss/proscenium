//! Lists the directives that link stylesheets to each other: imports, mixin calls and definitions.
//!
//! Nothing is resolved or expanded here. Offsets are into the source, so no text is copied.

use std::mem::MaybeUninit;

use super::{
    MALFORMED, Result, ident_end, input, is_space, mixin_name, skip_trivia, statement_end,
    string_end,
};

/// A valid directive or keyword that this trial does not handle.
const UNSUPPORTED: i64 = -5;

const IMPORT: i64 = 0;
const CALL: i64 = 1;
const DEFINITION: i64 = 2;

/// Half-open byte ranges. One that does not apply is `NONE`.
#[repr(C)]
pub struct Record {
    kind: i64,
    directive: [i64; 2],
    name: [i64; 2],
    url: [i64; 2],
    body: [i64; 2],
}

const NONE: [i64; 2] = [-1, -1];

/// Returns how many records the source has, or a negative error code. Only the first `capacity`
/// are written, so a caller given a larger count must retry with room for that many.
///
/// # Safety
///
/// `source` must be valid for `len` bytes, or may be null when `len` is zero. `output` must be
/// aligned, writable for `capacity` records and must not overlap the source.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn flyrail_scan(
    source: *const u8,
    len: usize,
    output: *mut Record,
    capacity: usize,
) -> i64 {
    // SAFETY: the caller guarantees the source is readable for the duration of this call.
    let source = unsafe { input(source, len) };
    let output: &mut [MaybeUninit<Record>] = if capacity == 0 {
        &mut []
    } else {
        // SAFETY: the caller guarantees `capacity` writable records that nothing else refers to.
        unsafe { std::slice::from_raw_parts_mut(output.cast(), capacity) }
    };
    scan(source, output).map_or_else(|code| code, |count| count as i64)
}

fn scan(css: &[u8], output: &mut [MaybeUninit<Record>]) -> Result<usize> {
    let mut count = 0;
    let mut braces = 0usize;
    // The root definition being scanned. Its place is reserved, and it is written when it closes.
    let mut open: Option<(usize, Record)> = None;
    // A byte order mark would otherwise hide a directive on the first line.
    let mut at = if css.starts_with(b"\xEF\xBB\xBF") { 3 } else { 0 };

    loop {
        let start = skip_trivia(css, at)?;
        let (end, terminator) = statement_end(css, start)?;
        let prelude = &css[..end];

        if prelude.get(start) == Some(&b'@') {
            let after = ident_end(prelude, start + 1)?;
            let keyword = &prelude[start + 1..after];
            let record = |kind, name, url| Record {
                kind, directive: range(start, end + 1), name, url, body: NONE,
            };

            if keyword.contains(&b'\\') {
                return Err(UNSUPPORTED); // It could spell any of the keywords below.
            } else if keyword.eq_ignore_ascii_case(b"import") {
                if terminator != Some(b';') {
                    return Err(MALFORMED);
                }
                if braces > 0 {
                    return Err(UNSUPPORTED);
                }
                let (url, after) = import_url(prelude, skip_trivia(prelude, after)?)?;
                nothing_after(prelude, after)?;
                write(output, count, record(IMPORT, NONE, url));
                count += 1;
            } else if keyword == b"mixin" {
                if terminator != Some(b';') {
                    return Err(MALFORMED);
                }
                let (name, after) = name(prelude, after)?;
                let url = from_url(prelude, after)?;
                write(output, count, record(CALL, name, url));
                count += 1;
            } else if keyword == b"define-mixin" && braces == 0 {
                if terminator != Some(b'{') {
                    return Err(MALFORMED);
                }
                let (name, after) = name(prelude, after)?;
                nothing_after(prelude, after)?;
                open = Some((count, record(DEFINITION, name, NONE)));
                count += 1;
            }
        }

        match terminator {
            Some(b'{') => braces += 1,
            Some(b'}') => {
                braces = braces.checked_sub(1).ok_or(MALFORMED)?;
                if braces == 0
                    && let Some((index, mut definition)) = open.take()
                {
                    // Until now the directive ended just after its opening brace.
                    definition.body = [definition.directive[1], end as i64];
                    definition.directive[1] = end as i64 + 1;
                    write(output, index, definition);
                }
            }
            Some(_) => {}
            None if braces == 0 => return Ok(count),
            None => return Err(MALFORMED),
        }
        at = end + 1;
    }
}

fn write(output: &mut [MaybeUninit<Record>], index: usize, record: Record) {
    if let Some(slot) = output.get_mut(index) {
        slot.write(record);
    }
}

fn range(start: usize, end: usize) -> [i64; 2] {
    [start as i64, end as i64]
}

/// The range of the mixin name after an at-keyword, and the index after it.
fn name(css: &[u8], at: usize) -> Result<([i64; 2], usize)> {
    let start = skip_trivia(css, at)?;
    let end = start + mixin_name(css, start)?.len();
    Ok((range(start, end), end))
}

fn nothing_after(css: &[u8], at: usize) -> Result<()> {
    if skip_trivia(css, at)? == css.len() { Ok(()) } else { Err(UNSUPPORTED) }
}

/// The range of the URL in an optional `from url(...)` clause that ends the call.
fn from_url(css: &[u8], at: usize) -> Result<[i64; 2]> {
    let start = skip_trivia(css, at)?;
    if start == css.len() {
        return Ok(NONE);
    }
    let end = ident_end(css, start)?;
    if css[start..end] != *b"from" {
        return Err(UNSUPPORTED);
    }
    let (url, after) = url_function(css, skip_trivia(css, end)?)?;
    nothing_after(css, after)?;
    Ok(url)
}

fn import_url(css: &[u8], at: usize) -> Result<([i64; 2], usize)> {
    match css.get(at) {
        Some(b'"' | b'\'') => quoted(css, at),
        _ => url_function(css, at),
    }
}

/// The range inside `url(...)` without quotes or outer spaces, and the index after the bracket.
fn url_function(css: &[u8], at: usize) -> Result<([i64; 2], usize)> {
    let open = at + 4;
    if !css.get(at..open).is_some_and(|start| start.eq_ignore_ascii_case(b"url(")) {
        return Err(MALFORMED);
    }
    let start = skip_spaces(css, open);
    let (url, close) = if matches!(css.get(start), Some(b'"' | b'\'')) {
        let (url, after) = quoted(css, start)?;
        (url, skip_trivia(css, after)?)
    } else {
        // A comment is not recognised in an unquoted URL.
        let length = css[start..]
            .iter()
            .position(|&byte| {
                is_space(byte) || byte.is_ascii_control() || b"\"'()\\".contains(&byte)
            })
            .ok_or(MALFORMED)?;
        let end = start + length;
        (url(css, start, end)?, skip_spaces(css, end))
    };
    if css.get(close) == Some(&b')') { Ok((url, close + 1)) } else { Err(MALFORMED) }
}

fn quoted(css: &[u8], at: usize) -> Result<([i64; 2], usize)> {
    let after = string_end(css, at)?;
    Ok((url(css, at + 1, after - 1)?, after))
}

/// A URL is reported as a slice of the source, so one that holds an escape is refused.
fn url(css: &[u8], start: usize, end: usize) -> Result<[i64; 2]> {
    if css.get(end) == Some(&b'\\') || css[start..end].contains(&b'\\') {
        return Err(UNSUPPORTED);
    }
    if start == end { Err(MALFORMED) } else { Ok(range(start, end)) }
}

fn skip_spaces(css: &[u8], at: usize) -> usize {
    at + css[at..].iter().take_while(|&&byte| is_space(byte)).count()
}
