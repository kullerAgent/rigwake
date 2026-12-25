#pragma once

#include <cstddef>
#include <cstdint>

namespace rw {

// HMAC-SHA256 through mbedTLS, in the shape of rw::HmacFn. Returns false, with
// `out` zeroed, whenever mbedTLS reports an error.
bool hmacMbedtls(const uint8_t* key, size_t keyLen, const uint8_t* data, size_t dataLen, uint8_t* out);

}  // namespace rw
