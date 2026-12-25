#pragma once

#include <cstddef>
#include <cstdint>
#include <string>

namespace rw {

// Lowercase hex of `len` bytes.
std::string toHex(const uint8_t* data, size_t len);

// True if `text` is exactly `length` characters of 0-9 and a-f.
bool isLowerHex(const std::string& text, size_t length);

// Decodes exactly 2 * `len` hex digits, either case, into `out`. On failure
// all `len` bytes of `out` are zeroed, so no part of a half-decoded secret is
// left behind.
bool hexToBytes(const std::string& hex, uint8_t* out, size_t len);

// Decodes an even number of hex digits, either case, into raw bytes. Fails,
// leaving `out` wiped and empty, on a bad digit or if the result would be
// longer than `maxBytes`.
bool hexToText(const std::string& hex, std::string& out, size_t maxBytes);

// Sets `len` bytes at `data` to zero through a volatile pointer, so the
// compiler can't drop the writes as dead stores. For keys, tags and other
// secrets that are about to go out of scope.
void wipeBytes(void* data, size_t len);

// Overwrites the whole of `text`'s buffer with zero bytes, then empties it, so
// a secret such as a Wi-Fi password doesn't stay in the string's buffer. That
// includes the bytes past size() that a shortened string may still hold.
// Copies made earlier, and buffers the string has already let go of, are not
// touched.
void wipe(std::string& text);

// Appends `value` in decimal, with a leading '-' if it is negative.
void appendDecimal(std::string& out, int64_t value);

}  // namespace rw
