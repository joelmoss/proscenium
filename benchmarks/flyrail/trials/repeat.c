// Run the same exported function without crossing the Ruby boundary for every sheet.
#include <stddef.h>
#include <stdint.h>

typedef int64_t (*compiler)(const uint8_t *, size_t, const uint8_t *, size_t,
                            const uint8_t *, size_t, uint8_t *, size_t);

int64_t flyrail_repeat(compiler compile, size_t count, const uint8_t *source, size_t len,
                       const uint8_t *defs, size_t defs_len, const uint8_t *suffix,
                       size_t suffix_len, uint8_t *out, size_t capacity) {
    int64_t total = 0;
    for (size_t i = 0; i < count; ++i) {
        int64_t written = compile(source, len, defs, defs_len, suffix, suffix_len, out, capacity);
        if (written < 0) return written;
        total += written;
    }
    return total;
}
