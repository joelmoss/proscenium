//! BENCHMARK ONLY: an original CSS module compiler experiment, not shipping code.
//!
//! Appends a suffix to the class names in selectors, unwraps `:global(...)`, applies `:global` to
//! the rest of its rule and expands `@mixin` calls. Everything else is copied byte for byte. It is
//! not a full CSS parser.
//!
//! A statement is scanned once to find what ends it, which tells a rule from a declaration. Only
//! rule selectors are then walked again. Unedited bytes are copied in runs that can span many
//! statements, and nothing is allocated on the heap.

mod scan;

use std::mem::MaybeUninit;

const TOO_SMALL: i64 = -1;
const MALFORMED: i64 = -2;
const MISSING_MIXIN: i64 = -3;
const TOO_DEEP: i64 = -4;

const MAX_OPEN_CALLS: usize = 32;

type Result<T, E = i64> = std::result::Result<T, E>;

/// # Safety
///
/// Each pointer must be valid for its length, and `output` must not overlap the inputs. A pointer
/// may be null when its length is zero.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn flyrail_compile(
    source: *const u8,
    len: usize,
    definitions: *const u8,
    dlen: usize,
    suffix: *const u8,
    slen: usize,
    output: *mut u8,
    capacity: usize,
) -> i64 {
    // SAFETY: the caller guarantees the inputs are readable for the duration of this call.
    let (source, definitions, suffix) =
        unsafe { (input(source, len), input(definitions, dlen), input(suffix, slen)) };
    let output: &mut [MaybeUninit<u8>] = if capacity == 0 {
        &mut []
    } else {
        // SAFETY: the caller guarantees `capacity` writable bytes that nothing else refers to.
        unsafe { std::slice::from_raw_parts_mut(output.cast(), capacity) }
    };

    let mut compiler = Compiler {
        definitions, suffix, output, written: 0, open: [0; MAX_OPEN_CALLS], depth: 0, expansions: 0,
        global: false, nested: false,
    };
    match compiler.statements(source) {
        Ok(()) => compiler.written as i64,
        Err(code) => code,
    }
}

unsafe fn input<'a>(pointer: *const u8, len: usize) -> &'a [u8] {
    if len == 0 {
        return &[];
    }
    // SAFETY: the caller guarantees `len` readable bytes.
    unsafe { std::slice::from_raw_parts(pointer, len) }
}

struct Compiler<'a> {
    definitions: &'a [u8],
    suffix: &'a [u8],
    output: &'a mut [MaybeUninit<u8>],
    written: usize,
    /// Where the body of each open mixin call starts in `definitions`.
    open: [usize; MAX_OPEN_CALLS],
    depth: usize,
    expansions: usize,
    /// Whether a bare `:global` applies here. A mixin body inherits this and `nested` from its call.
    global: bool,
    /// Whether this is inside a style rule, where `&` stands for its selector.
    nested: bool,
}

impl<'a> Compiler<'a> {
    /// Compiles a stylesheet or a mixin body. `copied` is how far `css` has been written out.
    fn statements(&mut self, css: &'a [u8]) -> Result<()> {
        let mut copied = 0;
        let mut braces = 0usize;
        let mut at = 0;
        // How many braces were open where `global` and `nested` were set, if it was in this call.
        let mut global_from = None;
        let mut nested_from = None;

        loop {
            let start = skip_trivia(css, at)?;
            let (end, terminator) = statement_end(css, start)?;
            let prelude = &css[..end];
            let global = self.global;

            if let Some(after) = at_keyword(prelude, start, b"@mixin") {
                if terminator != Some(b';') {
                    return Err(MALFORMED);
                }
                self.write(&css[copied..start])?;
                self.call(mixin_name(prelude, after)?)?;
                copied = end + 1;
            } else if terminator == Some(b'{')
                && !self.suffix.is_empty()
                && prelude.get(start) != Some(&b'@')
            {
                copied = self.selector(prelude, start, copied)?;
            }

            match terminator {
                Some(b'{') => {
                    if self.global && !global {
                        global_from = Some(braces);
                    }
                    if !self.nested && prelude.get(start) != Some(&b'@') {
                        self.nested = true;
                        nested_from = Some(braces);
                    }
                    braces += 1;
                }
                Some(b'}') => {
                    braces = braces.checked_sub(1).ok_or(MALFORMED)?;
                    if global_from == Some(braces) {
                        self.global = false;
                        global_from = None;
                    }
                    if nested_from == Some(braces) {
                        self.nested = false;
                        nested_from = None;
                    }
                }
                Some(_) => {}
                None if braces == 0 => return self.write(&css[copied..]),
                None => return Err(MALFORMED),
            }
            at = end + 1;
        }
    }

    /// Scopes the selector that runs from `at` to the end of `css`. Returns the new `copied`.
    /// Sets `global` at a bare `:global`, which the caller resets at the end of the rule.
    fn selector(&mut self, css: &[u8], mut at: usize, mut copied: usize) -> Result<usize> {
        // The first byte of the last token that was not trivia. A brace marks the start.
        let mut last = b'{';
        while let Some(&byte) = css.get(at) {
            let mut token = byte;
            match byte {
                b'.' => {
                    let name = at + 1;
                    at = ident_end(css, name)?;
                    if !self.global && at > name && !css[name].is_ascii_digit() {
                        self.write(&css[copied..at])?;
                        self.write(self.suffix)?;
                        copied = at;
                    }
                }
                b':' => {
                    let colon = at;
                    let element = css.get(at + 1) == Some(&b':');
                    let name = at + 1 + usize::from(element);
                    at = ident_end(css, name)?;
                    let global = !element && css[name..at] == *b"global";
                    if css.get(at) != Some(&b'(') || element {
                        if global {
                            self.write(&css[copied..colon])?;
                            self.switch(last, css.get(skip_trivia(css, at)?))?;
                            copied = at;
                        } else {
                            last = byte;
                        }
                        continue; // The arguments of a pseudo-element are skipped as a block.
                    }
                    if global {
                        let argument = at + 1;
                        at = block_end(css, at)?;
                        self.write(&css[copied..colon])?;
                        self.write(&css[argument..at - 1])?;
                        copied = at;
                    } else if takes_selectors(&css[name..at]) {
                        at += 1;
                        token = b'(';
                    }
                }
                b'[' | b'(' => at = block_end(css, at)?,
                _ => {
                    at = token_end(css, at)?;
                    if is_space(byte) || byte == b'/' {
                        token = last;
                    }
                }
            }
            last = token;
        }
        Ok(copied)
    }

    /// Replaces a bare `:global` between the tokens `last` and `next`. A selector with nothing else
    /// in it becomes `&`. Outside a style rule that would match descendants of the root element
    /// only, so a block of global rules becomes a group that always applies.
    fn switch(&mut self, last: u8, next: Option<&u8>) -> Result<()> {
        self.global = true;
        if !matches!(next, None | Some(b',' | b')')) {
            return Ok(());
        }
        match last {
            b'{' if next.is_none() && !self.nested => self.write(b"@media all"),
            b'{' | b',' | b'(' => self.write(b"&"),
            b'>' | b'+' | b'~' => Err(MALFORMED), // The combinator has nothing to select.
            _ => Ok(()),
        }
    }

    fn call(&mut self, name: &[u8]) -> Result<()> {
        let (start, end) = find_mixin(self.definitions, name)?;
        self.expansions += 1;
        if self.expansions > 4096 || self.depth == MAX_OPEN_CALLS || self.open[..self.depth].contains(&start) {
            return Err(TOO_DEEP);
        }
        self.open[self.depth] = start;
        self.depth += 1;
        let definitions = self.definitions;
        self.statements(&definitions[start..end])?;
        self.depth -= 1;
        Ok(())
    }

    fn write(&mut self, bytes: &[u8]) -> Result<()> {
        let free = &mut self.output[self.written..];
        free.get_mut(..bytes.len()).ok_or(TOO_SMALL)?.write_copy_of_slice(bytes);
        self.written += bytes.len();
        Ok(())
    }
}

/// The range of the body of the last root `@define-mixin` with this name.
fn find_mixin(css: &[u8], name: &[u8]) -> Result<(usize, usize)> {
    let mut found = None;
    let mut at = 0;
    loop {
        let start = skip_trivia(css, at)?;
        let (end, terminator) = statement_end(css, start)?;
        let definition = at_keyword(&css[..end], start, b"@define-mixin");
        match terminator {
            Some(b'{') => {
                at = block_end(css, end)?;
                if let Some(after) = definition
                    && mixin_name(&css[..end], after)? == name
                {
                    found = Some((end + 1, at - 1));
                }
            }
            Some(b';') if definition.is_none() => at = end + 1,
            None if definition.is_none() => return found.ok_or(MISSING_MIXIN),
            _ => return Err(MALFORMED),
        }
    }
}

/// The index after `keyword` when it is the whole at-keyword at `at`.
fn at_keyword(css: &[u8], at: usize, keyword: &[u8]) -> Option<usize> {
    let rest = css[at..].strip_prefix(keyword)?;
    let ends = rest.first().is_none_or(|&byte| !is_ident(byte) && byte != b'\\');
    ends.then_some(at + keyword.len())
}

/// The mixin name after an at-keyword. A `from` clause may follow it, and is not checked.
fn mixin_name(css: &[u8], at: usize) -> Result<&[u8]> {
    let start = skip_trivia(css, at)?;
    let end = ident_end(css, start)?;
    let separated = css.get(end).is_none_or(|&byte| is_space(byte) || byte == b'/');
    if end > start && separated { Ok(&css[start..end]) } else { Err(MALFORMED) }
}

fn takes_selectors(pseudo_class: &[u8]) -> bool {
    [&b"is"[..], b"not", b"where", b"has"]
        .iter()
        .any(|name| pseudo_class.eq_ignore_ascii_case(name))
}

/// Finds the `;`, `{` or `}` that ends the statement at `at`, or the end of the input.
fn statement_end(css: &[u8], mut at: usize) -> Result<(usize, Option<u8>)> {
    // The value of a custom property may itself hold braces.
    let custom_property = css[at..].starts_with(b"--");
    let mut nesting = Nesting::default();
    while let Some(&byte) = css.get(at) {
        if nesting.is_closed()
            && (matches!(byte, b';' | b'}') || (byte == b'{' && !custom_property))
        {
            return Ok((at, Some(byte)));
        }
        nesting.visit(byte)?;
        at = token_end(css, at)?;
    }
    if nesting.is_closed() { Ok((at, None)) } else { Err(MALFORMED) }
}

/// The index after the bracket that closes the one at `at`.
fn block_end(css: &[u8], mut at: usize) -> Result<usize> {
    let mut nesting = Nesting::default();
    while let Some(&byte) = css.get(at) {
        nesting.visit(byte)?;
        at = token_end(css, at)?;
        if nesting.is_closed() {
            return Ok(at);
        }
    }
    Err(MALFORMED)
}

/// Counts open brackets by kind. It does not check the order that different kinds close in.
#[derive(Default)]
struct Nesting {
    parens: usize,
    squares: usize,
    braces: usize,
}

impl Nesting {
    fn visit(&mut self, byte: u8) -> Result<()> {
        let (count, opens) = match byte {
            b'(' => (&mut self.parens, true),
            b')' => (&mut self.parens, false),
            b'[' => (&mut self.squares, true),
            b']' => (&mut self.squares, false),
            b'{' => (&mut self.braces, true),
            b'}' => (&mut self.braces, false),
            _ => return Ok(()),
        };
        *count = if opens { *count + 1 } else { count.checked_sub(1).ok_or(MALFORMED)? };
        Ok(())
    }

    fn is_closed(&self) -> bool {
        self.parens | self.squares | self.braces == 0
    }
}

/// The index after the token at `at`: a comment, string, identifier, unquoted `url(...)` or byte.
fn token_end(css: &[u8], at: usize) -> Result<usize> {
    match css[at] {
        b'"' | b'\'' => string_end(css, at),
        b'/' if css.get(at + 1) == Some(&b'*') => comment_end(css, at),
        byte if is_ident(byte) || byte == b'\\' => {
            let end = ident_end(css, at)?;
            if css.get(end) == Some(&b'(') && css[at..end].eq_ignore_ascii_case(b"url") {
                url_end(css, end)
            } else {
                Ok(end)
            }
        }
        _ => Ok(at + 1),
    }
}

fn skip_trivia(css: &[u8], mut at: usize) -> Result<usize> {
    loop {
        match css.get(at) {
            Some(&byte) if is_space(byte) => at += 1,
            Some(b'/') if css.get(at + 1) == Some(&b'*') => at = comment_end(css, at)?,
            _ => return Ok(at),
        }
    }
}

fn comment_end(css: &[u8], at: usize) -> Result<usize> {
    let body = at + 2;
    let length = css[body..].windows(2).position(|pair| pair == b"*/").ok_or(MALFORMED)?;
    Ok(body + length + 2)
}

fn string_end(css: &[u8], at: usize) -> Result<usize> {
    let quote = css[at];
    let mut at = at + 1;
    loop {
        match css.get(at) {
            Some(&byte) if byte == quote => return Ok(at + 1),
            Some(b'\\') if css[at + 1..].starts_with(b"\r\n") => at += 3,
            Some(b'\\') => at += 2,
            None | Some(b'\n' | b'\r' | b'\x0c') => return Err(MALFORMED),
            Some(_) => at += 1,
        }
    }
}

/// Skips `(...)` after `url` when its argument is unquoted. A quoted one is left to the caller.
fn url_end(css: &[u8], open: usize) -> Result<usize> {
    let mut at = open + 1;
    while css.get(at).is_some_and(|&byte| is_space(byte)) {
        at += 1;
    }
    if matches!(css.get(at), Some(b'"' | b'\'')) {
        return Ok(open);
    }
    loop {
        match css.get(at) {
            Some(b')') => return Ok(at + 1),
            Some(b'\\') => at += 2,
            Some(_) => at += 1,
            None => return Err(MALFORMED),
        }
    }
}

/// The end of the identifier at `at`, which is `at` itself when there is none.
fn ident_end(css: &[u8], mut at: usize) -> Result<usize> {
    while let Some(&byte) = css.get(at) {
        if is_ident(byte) {
            at += 1;
        } else if byte == b'\\' {
            at = escape_end(css, at)?;
        } else {
            break;
        }
    }
    Ok(at)
}

/// Skips a backslash and one byte, or up to six hex digits and the space that may end them.
fn escape_end(css: &[u8], at: usize) -> Result<usize> {
    let start = at + 1;
    let digits =
        css[start..].iter().take(6).take_while(|byte| byte.is_ascii_hexdigit()).count();
    let end = start + digits;
    match css.get(end) {
        None if digits == 0 => Err(MALFORMED),
        Some(&byte) if digits == 0 || is_space(byte) => Ok(end + 1),
        _ => Ok(end),
    }
}

fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | b'\x0c')
}

fn is_ident(byte: u8) -> bool {
    const IDENT: [bool; 256] = {
        let mut table = [false; 256];
        let mut byte = 0;
        while byte < 256 {
            table[byte] = byte >= 0x80
                || (byte as u8).is_ascii_alphanumeric()
                || matches!(byte as u8, b'-' | b'_');
            byte += 1;
        }
        table
    };
    IDENT[byte as usize]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn compile(css: &str, definitions: &str) -> Result<String> {
        let mut output = vec![0u8; 1024];
        // SAFETY: every pointer comes from a live slice of the given length.
        let written = unsafe {
            flyrail_compile(
                css.as_ptr(), css.len(), definitions.as_ptr(), definitions.len(),
                b"_X".as_ptr(), 2, output.as_mut_ptr(), output.len(),
            )
        };
        output.truncate(usize::try_from(written).map_err(|_| written)?);
        Ok(String::from_utf8(output).unwrap())
    }

    #[test]
    fn global_blocks_end_with_their_rule() {
        for (css, expected) in [
            (".a{color:red;:global{.b{top:0;.c:is(.d){top:0}}.e &{top:0}}.f{top:0}}.g{}",
             ".a_X{color:red;&{.b{top:0;.c:is(.d){top:0}}.e &{top:0}}.f_X{top:0}}.g_X{}"),
            (":global /* x */ {.b{top:0}}.a{}", "@media all /* x */ {.b{top:0}}.a_X{}"),
            ("@media print{:global{.b{}}.a{}}", "@media print{@media all{.b{}}.a_X{}}"),
            (".a{@media print{:global{.b{}}.c{}}}", ".a_X{@media print{&{.b{}}.c_X{}}}"),
            (".a{:global{:global{.b{}}.c{}}.d{}}", ".a_X{&{&{.b{}}.c{}}.d_X{}}"),
            (".a :global{.b{}}.c:global .d{}.e{}", ".a_X {.b{}}.c_X .d{}.e_X{}"),
            (".a{& :global{.b{}}:global,.c{}}", ".a_X{& {.b{}}&,.c{}}"),
            (":global(.a) .b{.c{}}", ".a .b_X{.c_X{}}"),
        ] {
            assert_eq!(compile(css, "").as_deref(), Ok(expected), "{css}");
        }
        assert_eq!(compile(".a > :global{.b{}}", ""), Err(MALFORMED));
    }

    #[test]
    fn mixins_inherit_and_contain_global_blocks() {
        let definitions = "@define-mixin m{& .b{}}@define-mixin g{:global{.b{}}}";
        assert_eq!(
            compile(".a{:global{@mixin m;}@mixin m;@mixin g;.c{}}@mixin g;", definitions).as_deref(),
            Ok(".a_X{&{& .b{}}& .b_X{}&{.b{}}.c_X{}}@media all{.b{}}"),
        );
    }
}
