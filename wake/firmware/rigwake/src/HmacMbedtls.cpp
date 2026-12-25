#include "HmacMbedtls.h"

#include <mbedtls/md.h>

#include "Text.h"
#include "Types.h"

namespace rw {

bool hmacMbedtls(const uint8_t* key, size_t keyLen, const uint8_t* data, size_t dataLen, uint8_t* out) {
  const mbedtls_md_info_t* info = mbedtls_md_info_from_type(MBEDTLS_MD_SHA256);
  if (info == nullptr || out == nullptr) return false;
  if (mbedtls_md_hmac(info, key, keyLen, data, dataLen, out) != 0) {
    wipeBytes(out, kHmacBytes);
    return false;
  }
  return true;
}

}  // namespace rw
