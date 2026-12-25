#pragma once

#include <cstddef>

#include "Signer.h"

namespace rw {

struct SelfTestResult {
  size_t passed = 0;
  size_t total = 0;
  const char* firstFailure = nullptr;  // the first failing vector's name, or nullptr

  bool ok() const { return total > 0 && passed == total; }
};

// The console's `selftest`: runs the shared test vectors (wake/test-vectors.json)
// through `hmac` (mbedTLS on the box). It checks the raw HMACs, which command
// signatures verify, the signed status messages, and the pairing code.
SelfTestResult runSelfTest(HmacFn hmac);

}  // namespace rw
