#pragma once

#include <cstddef>
#include <cstdint>
#include <string>

#include "Types.h"

namespace rw {

// Computes HMAC-SHA256 of `data` with `key` into `out` (kHmacBytes bytes).
// Returns false if it couldn't; then `out` must not be used.
// mbedTLS on the box, a portable SHA-256 in the PC tests.
using HmacFn = bool (*)(const uint8_t* key, size_t keyLen, const uint8_t* data, size_t dataLen, uint8_t* out);

// Compares two buffers in a time that depends only on `len`.
bool equalConstantTime(const uint8_t* a, const uint8_t* b, size_t len);

// Signs and checks RigWake messages with the pairing key. A null HmacFn counts
// as an HMAC that always fails: nothing is signed or verified.
class Signer {
 public:
  explicit Signer(HmacFn hmac) : hmac_(hmac) {}
  ~Signer() { clearKey(); }
  Signer(const Signer&) = delete;
  Signer& operator=(const Signer&) = delete;

  void setKey(const uint8_t* key);  // kKeyBytes bytes
  void clearKey();                  // wipes the key
  bool hasKey() const { return hasKey_; }

  // "rw1|cmd|<c>|<t>|<n>"
  static std::string commandText(CommandKind kind, int64_t t, const std::string& nonce);
  // "rw1|st|<pc>|<ph>|<r>|<t>|<n>"
  static std::string statusText(PcState pc, Phase ph, Reason r, int64_t t, const std::string& nonce);

  // The lowercase hex HMAC of `text`, or "" if there is no key, no HmacFn, or
  // the HMAC failed.
  std::string signHex(const std::string& text) const;

  // True only if there is a key and an HmacFn, `signatureHex` is 64 lowercase
  // hex characters, the HMAC worked, and it matches. The comparison is
  // constant-time.
  bool verifyHex(const std::string& text, const std::string& signatureHex) const;

 private:
  HmacFn hmac_;
  uint8_t key_[kKeyBytes] = {};
  bool hasKey_ = false;
};

}  // namespace rw
