// Helpers for tests that need a Signer with a test key.
#pragma once

#include <cstdint>
#include <string>

#include "Sha256.h"
#include "Signer.h"
#include "Text.h"
#include "TinyTest.h"

namespace rwtest {

// Key A from wake/test-vectors.json: the bytes 00 01 02 ... 1f.
inline const char kKeyAHex[] = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";

// Gives `signer` the key in `keyHex` (64 hex characters). A key that doesn't
// decode fails the running test, so it can't silently leave `signer` keyless.
inline void setKeyHex(rw::Signer& signer, const std::string& keyHex) {
  uint8_t key[rw::kKeyBytes];
  const bool decoded = rw::hexToBytes(keyHex, key, rw::kKeyBytes);
  CHECK(decoded);
  if (decoded) signer.setKey(key);
}

// The hex HMAC of `text` under an all-zero key. A Signer with no key holds
// exactly that key, so it would accept this tag if it skipped its key check.
inline std::string zeroKeyTagHex(const std::string& text) {
  const uint8_t zeroKey[rw::kKeyBytes] = {};
  uint8_t tag[rw::kHmacBytes] = {};
  hmacSha256(zeroKey, sizeof(zeroKey), reinterpret_cast<const uint8_t*>(text.data()), text.size(), tag);
  return rw::toHex(tag, sizeof(tag));
}

}  // namespace rwtest
