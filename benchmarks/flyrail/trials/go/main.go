// BENCHMARK ONLY: an experimental CSS module kernel for the flyrail trials. It is not part of
// Proscenium, and handles only the small CSS subset that the trials use.
//
// Unedited source is copied to the output in the longest possible runs, so the only writes are those
// runs and the class suffixes. All state lives on the stack of one call.
package main

// #include <stddef.h>
// #include <stdint.h>
import "C"

import "unsafe"

const (
	errCapacity  = -1
	errMalformed = -2
	errMissing   = -3
	errRecursion = -4

	maxCalls = 32
)

func main() {}

//export flyrail_compile
func flyrail_compile(
	source *C.uint8_t, length C.size_t,
	definitions *C.uint8_t, dlen C.size_t,
	suffix *C.uint8_t, slen C.size_t,
	output *C.uint8_t, capacity C.size_t,
) C.int64_t {
	c := compiler{
		definitions: borrow(definitions, dlen),
		suffix:      borrow(suffix, slen),
		output:      borrow(output, capacity),
	}
	if code := c.transform(borrow(source, length)); code < 0 {
		return C.int64_t(code)
	}
	return C.int64_t(c.written)
}

func borrow(data *C.uint8_t, length C.size_t) []byte {
	return unsafe.Slice((*byte)(unsafe.Pointer(data)), int(length))
}

type compiler struct {
	definitions []byte
	suffix      []byte
	output      []byte
	written     int

	// Where the body of each open mixin call starts in definitions, to detect cycles.
	open       [maxCalls]int
	calls      int
	expansions int
}

func (c *compiler) write(b []byte) bool {
	if len(b) > len(c.output)-c.written {
		return false
	}
	c.written += copy(c.output[c.written:], b)
	return true
}

// transform compiles a stylesheet or a mixin body, and returns 0 or a negative error code.
func (c *compiler) transform(src []byte) int {
	copied, depth, i := 0, 0, 0 // src[:copied] is already in the output, or was dropped.

	for {
		if i = skipTrivia(src, i); i < 0 {
			return errMalformed
		}
		if i == len(src) {
			break
		}

		start := i
		switch src[i] {
		case ';':
			i++
			continue
		case '}':
			if depth == 0 {
				return errMalformed
			}
			depth--
			i++
			continue
		}

		end := statementEnd(src, start)
		if end < 0 {
			return errMalformed
		}

		if name, ok := keyword(src, start, "@mixin"); ok {
			if end == len(src) || src[end] != ';' {
				return errMalformed
			}
			if !c.write(src[copied:start]) {
				return errCapacity
			}
			if code := c.call(src[:end], name); code < 0 {
				return code
			}
			i = end + 1
			copied = i
			continue
		}

		i = end
		if end < len(src) && src[end] == '{' {
			if src[start] != '@' && len(c.suffix) > 0 {
				if copied = c.scope(src[:end], start, copied); copied < 0 {
					return copied
				}
			}
			depth++
			i++
		}
	}

	if depth != 0 {
		return errMalformed
	}
	if !c.write(src[copied:]) {
		return errCapacity
	}
	return 0
}

// scope suffixes the classes in the selector src[i:], and unwraps :global(...). It returns the new
// copied position, or a negative error code.
func (c *compiler) scope(src []byte, i, copied int) int {
	for i < len(src) {
		switch src[i] {
		case '.':
			i++
			if i == len(src) || !identByte(src[i]) && src[i] != '\\' || digit(src[i]) {
				continue
			}
			i = skipIdent(src, i)
			if !c.write(src[copied:i]) || !c.write(c.suffix) {
				return errCapacity
			}
			copied = i

		case ':':
			colon := i
			i = skipIdent(src, colon+1)
			if i == len(src) || src[i] != '(' {
				continue
			}
			switch string(src[colon+1 : i]) {
			case "is", "not", "where", "has":
				i++ // Step inside. The arguments are selectors too.
			case "global":
				end := skipGroup(src, i)
				if end < 0 {
					return errMalformed
				}
				if !c.write(src[copied:colon]) || !c.write(src[i+1:end-1]) {
					return errCapacity
				}
				i, copied = end, end
			}

		case '(', '[':
			if i = skipGroup(src, i); i < 0 {
				return errMalformed
			}

		default:
			if i = skipToken(src, i); i < 0 {
				return errMalformed
			}
		}
	}
	return copied
}

// call expands `@mixin NAME [from ...]`, where src ends at the semicolon and i follows the keyword.
func (c *compiler) call(src []byte, i int) int {
	name, i := readName(src, i)
	if i < 0 {
		return errMalformed
	}
	if i < len(src) {
		if _, ok := keyword(src, i, "from"); !ok {
			return errMalformed
		}
	}

	start, end := c.define(name)
	if start < 0 {
		return start
	}
	// Empty bodies can exhaust neither output space nor stack while doubling the work.
	c.expansions++
	if c.calls == maxCalls || c.expansions > 4096 {
		return errRecursion
	}
	for _, body := range c.open[:c.calls] {
		if body == start {
			return errRecursion
		}
	}

	c.open[c.calls] = start
	c.calls++
	code := c.transform(c.definitions[start:end])
	c.calls--
	return code
}

// define finds the body of the last root definition of name. On failure, start is an error code.
func (c *compiler) define(name []byte) (start, end int) {
	src := c.definitions
	start = errMissing

	for i := 0; ; {
		if i = skipTrivia(src, i); i < 0 {
			return errMalformed, 0
		}
		if i == len(src) {
			return start, end
		}

		brace := statementEnd(src, i)
		if brace < 0 {
			return errMalformed, 0
		}
		if brace == len(src) {
			return start, end
		}
		if src[brace] == '}' {
			return errMalformed, 0
		}
		if src[brace] == ';' {
			i = brace + 1
			continue
		}

		next := skipGroup(src, brace)
		if next < 0 {
			return errMalformed, 0
		}
		if at, ok := keyword(src, i, "@define-mixin"); ok {
			defined, after := readName(src[:brace], at)
			if after != brace {
				return errMalformed, 0
			}
			if string(defined) == string(name) {
				start, end = brace+1, next-1
			}
		}
		i = next
	}
}

// readName reads an identifier with trivia around it, and returns the position after both, or -1.
func readName(src []byte, i int) ([]byte, int) {
	if i = skipTrivia(src, i); i < 0 {
		return nil, -1
	}
	end := skipIdent(src, i)
	if end == i {
		return nil, -1
	}
	return src[i:end], skipTrivia(src, end)
}

// keyword reports whether the whole word at i is word, and where it ends.
func keyword(src []byte, i int, word string) (int, bool) {
	end := i + len(word)
	if end > len(src) || string(src[i:end]) != word {
		return i, false
	}
	return end, end == len(src) || !identByte(src[end]) && src[end] != '\\'
}

// The skip functions below return the position after what they skip, or -1 if it is malformed.

// statementEnd finds the `;`, `{` or `}` that ends the statement at i, or the end of src.
func statementEnd(src []byte, i int) int {
	custom := customProperty(src, i)
	for i < len(src) {
		switch src[i] {
		case ';', '}':
			return i
		case ')', ']':
			return -1
		case '{':
			if !custom {
				return i
			}
			i = skipGroup(src, i)
		case '(', '[':
			i = skipGroup(src, i)
		default:
			i = skipToken(src, i)
		}
		if i < 0 {
			return -1
		}
	}
	return i
}

// customProperty reports whether a `--name:` declaration starts at i. Its value may hold braces.
func customProperty(src []byte, i int) bool {
	if i+2 > len(src) || src[i] != '-' || src[i+1] != '-' {
		return false
	}
	i = skipTrivia(src, skipIdent(src, i))
	return i >= 0 && i < len(src) && src[i] == ':'
}

// skipGroup skips the bracketed group that opens at i.
func skipGroup(src []byte, i int) int {
	opener := src[i]
	closer := opener + 2 // As in ASCII `[ ]` and `{ }`.
	if opener == '(' {
		closer = ')'
	}

	i++
	for depth := 1; i < len(src); {
		switch src[i] {
		case opener:
			depth++
			i++
		case closer:
			depth--
			i++
			if depth == 0 {
				return i
			}
		default:
			if i = skipToken(src, i); i < 0 {
				return -1
			}
		}
	}
	return -1
}

// skipToken skips a comment, string, identifier, unquoted url(...) or any other single byte.
func skipToken(src []byte, i int) int {
	b := src[i]
	switch {
	case b == '"' || b == '\'':
		return skipString(src, i)
	case b == '/' && i+1 < len(src) && src[i+1] == '*':
		return skipComment(src, i)
	case identByte(b) || b == '\\':
		end := skipIdent(src, i)
		if end-i == 3 && end < len(src) && src[end] == '(' &&
			b|0x20 == 'u' && src[i+1]|0x20 == 'r' && src[i+2]|0x20 == 'l' {
			return skipURL(src, end)
		}
		return end
	}
	return i + 1
}

// skipURL skips the parentheses of an unquoted url, or nothing when the url is quoted.
func skipURL(src []byte, paren int) int {
	i := paren + 1
	for i < len(src) && space(src[i]) {
		i++
	}
	if i < len(src) && (src[i] == '"' || src[i] == '\'') {
		return paren
	}
	for i < len(src) {
		switch src[i] {
		case ')':
			return i + 1
		case '\\':
			i += 2
		default:
			i++
		}
	}
	return -1
}

func skipString(src []byte, i int) int {
	quote := src[i]
	for i++; i < len(src); i++ {
		switch src[i] {
		case quote:
			return i + 1
		case '\\':
			i++
		case '\n':
			return -1
		}
	}
	return -1
}

func skipComment(src []byte, i int) int {
	for i += 2; i+1 < len(src); i++ {
		if src[i] == '*' && src[i+1] == '/' {
			return i + 2
		}
	}
	return -1
}

func skipTrivia(src []byte, i int) int {
	for i >= 0 && i < len(src) {
		switch {
		case space(src[i]):
			i++
		case src[i] == '/' && i+1 < len(src) && src[i+1] == '*':
			i = skipComment(src, i)
		default:
			return i
		}
	}
	return i
}

func skipIdent(src []byte, i int) int {
	for i < len(src) {
		if identByte(src[i]) {
			i++
		} else if src[i] == '\\' {
			i = skipEscape(src, i)
		} else {
			break
		}
	}
	return i
}

// skipEscape skips a backslash and either one byte, or a hex code with its optional closing space.
func skipEscape(src []byte, i int) int {
	i++
	start := i
	for i < len(src) && i < start+6 && hex(src[i]) {
		i++
	}
	if i == start {
		return min(i+1, len(src))
	}
	if i < len(src) && space(src[i]) {
		i++
	}
	return i
}

func identByte(b byte) bool {
	return b|0x20 >= 'a' && b|0x20 <= 'z' || digit(b) || b == '-' || b == '_' || b >= 0x80
}

func digit(b byte) bool { return b >= '0' && b <= '9' }

func hex(b byte) bool { return digit(b) || b|0x20 >= 'a' && b|0x20 <= 'f' }

func space(b byte) bool { return b == ' ' || b >= '\t' && b <= '\r' }
