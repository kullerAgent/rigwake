#include <cstddef>
#include <cstdint>
#include <string>

#include "Sha256.h"
#include "StatusMessage.h"
#include "TestKeys.h"
#include "TestVectors.h"
#include "TinyTest.h"

namespace {

bool failingHmac(const uint8_t*, size_t, const uint8_t*, size_t, uint8_t*) { return false; }

}  // namespace

TEST(status_message_matches_vectors) {
  for (const auto& v : rw::vectors::kStatusVectors) {
    rw::Signer signer(&rwtest::hmacSha256);
    rwtest::setKeyHex(signer, v.keyHex);
    CHECK_EQ(rw::buildStatus(signer, v.pc, v.ph, v.r, v.t, v.nonce), std::string(v.json));
  }
}

TEST(status_message_needs_a_key) {
  rw::Signer signer(&rwtest::hmacSha256);
  CHECK_EQ(rw::buildStatus(signer, rw::PcState::kOn, rw::Phase::kIdle, rw::Reason::kNone, 5, "0123456789abcdef"), "");
}

TEST(status_message_is_never_unsigned) {
  rw::Signer signer(&failingHmac);
  rwtest::setKeyHex(signer, rwtest::kKeyAHex);
  CHECK(signer.hasKey());
  CHECK_EQ(rw::buildStatus(signer, rw::PcState::kOn, rw::Phase::kIdle, rw::Reason::kNone, 5, "0123456789abcdef"), "");
}

TEST(status_message_needs_a_good_nonce) {
  rw::Signer signer(&rwtest::hmacSha256);
  rwtest::setKeyHex(signer, rwtest::kKeyAHex);
  CHECK_EQ(rw::buildStatus(signer, rw::PcState::kOn, rw::Phase::kIdle, rw::Reason::kNone, 5, "0123"), "");
  CHECK_EQ(rw::buildStatus(signer, rw::PcState::kOn, rw::Phase::kIdle, rw::Reason::kNone, 5, "0123456789ABCDEF"), "");
}
