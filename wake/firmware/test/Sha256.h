// Portable SHA-256 and HMAC-SHA256, for the PC tests only. The box uses mbedTLS.
#pragma once

#include <cstddef>
#include <cstdint>

namespace rwtest {

void sha256(const uint8_t* data, size_t len, uint8_t out[32]);

// Same shape as rw::HmacFn, so the tests can hand it to rw::Signer. Always true.
bool hmacSha256(const uint8_t* key, size_t keyLen, const uint8_t* data, size_t len, uint8_t out[32]);

}  // namespace rwtest
