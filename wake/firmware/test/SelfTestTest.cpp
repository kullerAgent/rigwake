#include <cstddef>
#include <cstdint>
#include <cstring>
#include <string>

#include "SelfTest.h"
#include "Sha256.h"
#include "TestVectors.h"
#include "TinyTest.h"

namespace {

constexpr size_t kVectorCount =
    sizeof(rw::vectors::kHmacVectors) / sizeof(rw::vectors::kHmacVectors[0]) +
    sizeof(rw::vectors::kCommandVectors) / sizeof(rw::vectors::kCommandVectors[0]) +
    sizeof(rw::vectors::kStatusVectors) / sizeof(rw::vectors::kStatusVectors[0]) +
    sizeof(rw::vectors::kPairingVectors) / sizeof(rw::vectors::kPairingVectors[0]);

// Claims success but returns a wrong tag.
bool brokenHmac(const uint8_t*, size_t, const uint8_t*, size_t, uint8_t* out) {
  std::memset(out, 0x5a, 32);
  return true;
}

}  // namespace

TEST(selftest_passes_with_a_correct_hmac) {
  const rw::SelfTestResult r = rw::runSelfTest(rwtest::hmacSha256);
  CHECK(r.ok());
  CHECK_EQ(r.total, kVectorCount);
  CHECK_EQ(r.passed, kVectorCount);
  CHECK(r.firstFailure == nullptr);
}

TEST(selftest_fails_without_an_hmac) {
  const rw::SelfTestResult r = rw::runSelfTest(nullptr);
  CHECK(!r.ok());
  CHECK_EQ(r.total, kVectorCount);
  CHECK(r.firstFailure != nullptr);
  if (r.firstFailure != nullptr) CHECK_EQ(std::string(r.firstFailure), "rfc4231 case 1");
}

TEST(selftest_fails_with_a_wrong_hmac) {
  const rw::SelfTestResult r = rw::runSelfTest(brokenHmac);
  CHECK(!r.ok());
  // Only the pairing code, which needs no HMAC, and the vectors that expect a
  // signature to fail can pass.
  CHECK(r.passed < r.total);
  if (r.firstFailure != nullptr) CHECK_EQ(std::string(r.firstFailure), "rfc4231 case 1");
}
