// Character classes, both the traditional grammar (with Annex B when neither `u` nor `v` is set)
// and the `v` flag's set notation.

use super::{Atom, Parser};

const MAX_NESTING: usize = 1000;

const UNTERMINATED: &str = "Unterminated character class";
const INVALID_CLASS: &str = "Invalid character class";
const INVALID_CHARACTER: &str = "Invalid character in character class";
const INVALID_OPERATION: &str = "Invalid set operation in character class";
const INVALID_ESCAPE: &str = "Invalid escape";
const OUT_OF_ORDER: &str = "Range out of order in character class";

impl<'a> Parser<'a> {
    // Called after `[`, and consumes the closing `]`. Returns whether the class may match strings
    // rather than only single characters.
    pub(super) fn class(&mut self) -> Result<bool, &'static str> {
        if self.sets {
            self.set_class(0)
        } else {
            self.class_ranges()?;
            Ok(false)
        }
    }

    fn class_ranges(&mut self) -> Result<(), &'static str> {
        self.eat("^");
        // Without `u`, a character outside the BMP is two code units, and each is its own atom.
        // This holds the second one until it is read.
        let mut low = None;
        while low.is_some() || !self.eat("]") {
            let start = self.class_atom(&mut low)?;
            if low.is_some() || !self.eat("-") {
                continue;
            }
            if self.eat("]") {
                return Ok(());
            }
            match (start, self.class_atom(&mut low)?) {
                (Atom::Char(start), Atom::Char(end)) if start > end => return Err(OUT_OF_ORDER),
                (Atom::Char(_), Atom::Char(_)) => {}
                _ if self.unicode => return Err(INVALID_CLASS),
                _ => {}
            }
        }
        Ok(())
    }

    fn class_atom(&mut self, low: &mut Option<u32>) -> Result<Atom, &'static str> {
        if let Some(unit) = low.take() {
            return Ok(Atom::Char(unit));
        }
        if self.eat("\\") {
            // Without `u`, a backslash escapes only the first of a surrogate pair's two units,
            // which reads the same as the unescaped character.
            let pair = !self.unicode && self.peek().is_some_and(|c| c > '\u{ffff}');
            if !pair {
                return self.class_escape();
            }
        }
        let code = self.bump().ok_or(UNTERMINATED)? as u32;
        if self.unicode || code <= 0xffff {
            return Ok(Atom::Char(code));
        }
        let offset = code - 0x10000;
        *low = Some(0xdc00 + (offset & 0x3ff));
        Ok(Atom::Char(0xd800 + (offset >> 10)))
    }

    // Called after the backslash.
    fn class_escape(&mut self) -> Result<Atom, &'static str> {
        if !self.unicode && self.rest.starts_with('c') {
            let control = |&c: &u8| c.is_ascii_alphanumeric() || c == b'_';
            if !self.rest.as_bytes().get(1).is_some_and(control) {
                // The backslash stands for itself, and the `c` is the next atom.
                return Ok(Atom::Char('\\' as u32));
            }
        }
        self.escape(true)
    }

    fn set_class(&mut self, depth: usize) -> Result<bool, &'static str> {
        if depth > MAX_NESTING {
            return Err("Regular expression too large");
        }
        let negated = self.eat("^");
        let strings = self.set_contents(depth)?;
        if negated && strings {
            return Err("Negated character class may contain strings");
        }
        Ok(strings)
    }

    fn set_contents(&mut self, depth: usize) -> Result<bool, &'static str> {
        if self.eat("]") {
            return Ok(false);
        }
        let mut operand = self.set_operand(depth)?;
        if self.eat("&&") {
            // An intersection has strings only when every operand does.
            let mut strings = matches!(operand, Atom::Set(true));
            loop {
                if self.peek() == Some('&') {
                    return Err(INVALID_CHARACTER);
                }
                strings &= matches!(self.set_operand(depth)?, Atom::Set(true));
                if self.set_operation_ends("&&")? {
                    return Ok(strings);
                }
            }
        }
        if self.eat("--") {
            // Subtracting never adds strings, so only the first operand counts.
            loop {
                self.set_operand(depth)?;
                if self.set_operation_ends("--")? {
                    return Ok(matches!(operand, Atom::Set(true)));
                }
            }
        }
        let mut strings = false;
        loop {
            match operand {
                Atom::Char(start) if !self.rest.starts_with("--") && self.eat("-") => {
                    match self.set_character()? {
                        Atom::Char(end) if start > end => return Err(OUT_OF_ORDER),
                        Atom::Char(_) => {}
                        _ => return Err(INVALID_CLASS),
                    }
                }
                Atom::Set(true) => strings = true,
                _ => {}
            }
            if self.eat("]") {
                return Ok(strings);
            }
            if self.rest.starts_with("&&") || self.rest.starts_with("--") {
                return Err(INVALID_OPERATION);
            }
            operand = self.set_operand(depth)?;
        }
    }

    // Operators can't be mixed in one class, nor can an operand be a range or a union.
    fn set_operation_ends(&mut self, operator: &str) -> Result<bool, &'static str> {
        if self.eat("]") {
            Ok(true)
        } else if self.eat(operator) {
            Ok(false)
        } else if self.rest.is_empty() {
            Err(UNTERMINATED)
        } else {
            Err(INVALID_OPERATION)
        }
    }

    fn set_operand(&mut self, depth: usize) -> Result<Atom, &'static str> {
        if self.eat("[") {
            Ok(Atom::Set(self.set_class(depth + 1)?))
        } else if self.eat("\\q") {
            Ok(Atom::Set(self.set_strings()?))
        } else {
            self.set_character()
        }
    }

    // Called after `\q`. An alternative of exactly one character is not a string.
    fn set_strings(&mut self) -> Result<bool, &'static str> {
        if !self.eat("{") {
            return Err(INVALID_ESCAPE);
        }
        let mut strings = false;
        let mut length = 0usize;
        loop {
            let last = self.eat("}");
            if last || self.eat("|") {
                strings |= length != 1;
                length = 0;
                if last {
                    return Ok(strings);
                }
            } else {
                match self.set_character()? {
                    Atom::Char(_) => length += 1,
                    _ => return Err(INVALID_ESCAPE),
                }
            }
        }
    }

    // A single character, or an escape such as `\d` or `\p{…}` which stands for a set.
    fn set_character(&mut self) -> Result<Atom, &'static str> {
        if self.eat("\\") {
            return self.class_escape();
        }
        if let [first, second, ..] = self.rest.as_bytes() {
            if first == second && b"&!#$%*+,.:;<=>?@^`~".contains(first) {
                return Err(INVALID_OPERATION);
            }
        }
        match self.bump().ok_or(UNTERMINATED)? {
            '(' | ')' | '[' | ']' | '{' | '}' | '/' | '-' | '|' => Err(INVALID_CHARACTER),
            c => Ok(Atom::Char(c as u32)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::validate;
    use super::MAX_NESTING;

    fn check(unicode: bool, sets: bool, valid: &[&str], invalid: &[&str]) {
        for body in valid {
            assert_eq!(validate(body, unicode, sets), Ok(()), "{body}");
        }
        for body in invalid {
            assert!(validate(body, unicode, sets).is_err(), "{body}");
        }
    }

    #[test]
    fn legacy_classes() {
        check(
            false,
            false,
            &[
                "[]",
                "[^]",
                "[^^]",
                "[-]",
                "[a-]",
                "[-a]",
                "[a-z]",
                "[[]",
                "[(){}/|&&--]",
                r"[\]]",
                r"[\d-z]",
                r"[a-\d]",
                r"[\w-\d]",
                r"[\d-a-z]",
                r"[\b\B\-]",
                r"[\1\8\377]",
                r"[\400]",
                r"[\c]",
                r"[\c*]",
                r"[\c_\c1]",
                r"[\q{a}]",
                "[😀]",
                "[a-😀]",
                r"[a-😀-\uffff]",
                r"[\😀]",
            ],
            &[
                "[",
                "[^",
                "[a",
                "[a-",
                r"[\]",
                "[z-a]",
                r"[\b-\0]",
                "[😀-😁]",
                "[a-😀-z]",
                r"[\d-😀-a]",
                r"[\c-a]",
                r"[a-\c]",
                r"[a-\143-b-a]",
            ],
        );
    }

    #[test]
    fn unicode_classes() {
        check(
            true,
            false,
            &[
                "[]",
                "[^]",
                "[a-]",
                r"[\d-]",
                r"[-\d]",
                r"[\b\-\0]",
                r"[\cA]",
                "[😀-😁]",
                "[[(){}/|&&]",
                r"[\^\/]",
            ],
            &[
                "[😁-😀]",
                r"[\d-z]",
                r"[a-\d]",
                r"[\1]",
                r"[\00]",
                r"[\8]",
                r"[\B]",
                r"[\c]",
                r"[\c1]",
                r"[\c_]",
                r"[\q]",
                r"[\&]",
                r"[\😀]",
                "[a",
            ],
        );
    }

    #[test]
    fn set_operations() {
        check(
            true,
            true,
            &[
                "[]",
                "[^]",
                "[[]]",
                "[[^]a]",
                "[a-z0-9_]",
                r"[\d\w]",
                "[a&&b&&[c-d]]",
                r"[\w--\d--[a-c]]",
                "[[a-z]&&[aeiou]]",
                "[a&b]",
                r"[a&&\&]",
                "[^^]",
                "[a^]",
                r"[a\-z]",
                "[a-z[b]c-d]",
            ],
            &[
                "[",
                "[[]",
                "[a&&",
                "[a--",
                "[a&&]",
                "[&&a]",
                "[--a]",
                "[a&&&b]",
                "[a&&&&b]",
                "[a---b]",
                "[ab&&c]",
                "[ab--c]",
                "[a-z&&b]",
                "[a&&b-c]",
                "[a&&bc]",
                "[a&&b--c]",
                "[a--b&&c]",
                "[a-]",
                "[-a]",
                r"[\d-a]",
                r"[a-\d]",
                "[a-[b]]",
                "[z-a]",
                "[a-&&b]",
            ],
        );
    }

    #[test]
    fn set_punctuation() {
        for c in "()[]{}/-|".chars() {
            assert!(validate(&format!("[{c}]"), true, true).is_err(), "{c}");
            assert_eq!(validate(&format!("[\\{c}]"), true, true), Ok(()), "{c}");
        }
        for c in "&!#$%*+,.:;<=>?@^`~".chars() {
            assert_eq!(validate(&format!("[a{c}]"), true, true), Ok(()), "{c}");
            assert!(validate(&format!("[a{c}{c}]"), true, true).is_err(), "{c}");
            assert_eq!(
                validate(&format!("[\\{c}\\{c}]"), true, true),
                Ok(()),
                "{c}"
            );
        }
        check(
            true,
            true,
            &[r"[\b\cA\0]"],
            &[r"[\B]", r"[\1]", r"[\_]", r"[\']", "[^^^]"],
        );
    }

    #[test]
    fn set_strings() {
        check(
            true,
            true,
            &[
                r"[\q{}]",
                r"[\q{abc|d|}]",
                r"[\q{\b\-\}}]",
                r"[^\q{a|b}]",
                r"[^\q{😀}]",
                r"[^\q{ab}&&a]",
                r"[^a--\q{ab}]",
                r"[^[a\q{b}]]",
            ],
            &[
                r"[\q]",
                r"[\q{]",
                r"[\q{a]",
                r"[\q{\d}]",
                r"[\q{a-b}]",
                r"[\q{[a]}]",
                r"[\q{&&}]",
                r"[\q{a}-b]",
                r"[a-\q{b}]",
                r"[^\q{}]",
                r"[^\q{ab}]",
                r"[^\q{a|}]",
                r"[^\q{ab}--a]",
                r"[^\q{ab}&&\q{cd}]",
                r"[^[a\q{bc}]]",
                r"[[^\q{ab}]]",
            ],
        );
    }

    #[test]
    fn set_nesting_is_limited() {
        let nested = |depth| format!("{}{}", "[".repeat(depth), "]".repeat(depth));
        assert_eq!(validate(&nested(MAX_NESTING), true, true), Ok(()));
        assert!(validate(&nested(MAX_NESTING * 100), true, true).is_err());
        assert_eq!(validate(&"[]".repeat(MAX_NESTING * 2), true, true), Ok(()));
    }
}
