#include <cstddef>
#include <cstdint>
#include <string>

#include "Sha256.h"
#include "Signer.h"
#include "TestKeys.h"
#include "TestVectors.h"
#include "TinyTest.h"

using rw::Signer;

namespace {

// Writes the real tag, then reports failure: a Signer that used `out` anyway
// would accept a good signature.
bool failingHmac(const uint8_t* key, size_t keyLen, const uint8_t* data, size_t dataLen, uint8_t* out) {
  rwtest::hmacSha256(key, keyLen, data, dataLen, out);
  return false;
}

}  // namespace

TEST(signer_command_text) {
  CHECK_EQ(Signer::commandText(rw::CommandKind::kStatus, 1731530000, "9f2c4e1a0b7d3c58"),
           "rw1|cmd|status|1731530000|9f2c4e1a0b7d3c58");
  CHECK_EQ(Signer::commandText(rw::CommandKind::kOff, 7, "0011223344556677"), "rw1|cmd|off|7|0011223344556677");
}

TEST(signer_status_text_keeps_empty_reason) {
  CHECK_EQ(Signer::statusText(rw::PcState::kAsleep, rw::Phase::kIdle, rw::Reason::kNone, 1731530003, "0123456789abcdef"),
           "rw1|st|asleep|idle||1731530003|0123456789abcdef");
}

TEST(signer_signs_status_vectors) {
  for (const auto& v : rw::vectors::kStatusVectors) {
    Signer signer(&rwtest::hmacSha256);
    rwtest::setKeyHex(signer, v.keyHex);
    const std::string text = Signer::statusText(v.pc, v.ph, v.r, v.t, v.nonce);
    CHECK_EQ(text, std::string(v.text));
    CHECK_EQ(signer.signHex(text), std::string(v.sigHex));
    CHECK(signer.verifyHex(text, v.sigHex));
  }
}

TEST(signer_verifies_command_vectors) {
  for (const auto& v : rw::vectors::kCommandVectors) {
    Signer signer(&rwtest::hmacSha256);
    rwtest::setKeyHex(signer, v.keyHex);
    CHECK_EQ(signer.verifyHex(v.text, v.sigHex), v.valid);
  }
}

TEST(signer_rejects_malformed_signatures) {
  Signer signer(&rwtest::hmacSha256);
  rwtest::setKeyHex(signer, rwtest::kKeyAHex);
  const std::string text = "rw1|cmd|on|1|0011223344556677";
  std::string good = signer.signHex(text);
  CHECK(signer.verifyHex(text, good));
  std::string upper = good;
  for (char& c : upper) {
    if (c >= 'a' && c <= 'f') c = static_cast<char>(c - 'a' + 'A');
  }
  if (upper != good) CHECK(!signer.verifyHex(text, upper));
  // One wrong hex character, at any of the 64 places, is refused.
  CHECK_EQ(good.size(), 64);
  int accepted = 0;
  for (size_t i = 0; i < good.size(); ++i) {
    std::string flipped = good;
    flipped[i] = flipped[i] == '0' ? '1' : '0';
    if (signer.verifyHex(text, flipped)) ++accepted;
  }
  CHECK_EQ(accepted, 0);
  CHECK(!signer.verifyHex(text, good.substr(0, 63)));
  CHECK(!signer.verifyHex(text, good + "0"));
  CHECK(!signer.verifyHex(text, ""));
  CHECK(!signer.verifyHex(text + "x", good));
}

TEST(signer_without_key_signs_nothing) {
  Signer signer(&rwtest::hmacSha256);
  CHECK(!signer.hasKey());
  CHECK_EQ(signer.signHex("anything"), "");
  CHECK(!signer.verifyHex("anything", std::string(64, '0')));
}

TEST(signer_without_key_refuses_a_tag_made_with_a_zero_key) {
  const std::string text = Signer::commandText(rw::CommandKind::kOn, 1731530000, "0011223344556677");
  const std::string zeroTag = rwtest::zeroKeyTagHex(text);

  // The tag is good under an all-zero key...
  const uint8_t zeroKey[rw::kKeyBytes] = {};
  Signer zero(&rwtest::hmacSha256);
  zero.setKey(zeroKey);
  CHECK(zero.verifyHex(text, zeroTag));

  // ...which is what a keyless Signer holds, so only its key check refuses it.
  Signer never(&rwtest::hmacSha256);
  CHECK(!never.verifyHex(text, zeroTag));

  Signer cleared(&rwtest::hmacSha256);
  rwtest::setKeyHex(cleared, rwtest::kKeyAHex);
  cleared.clearKey();
  CHECK(!cleared.verifyHex(text, zeroTag));
}

TEST(signer_fails_safe_when_the_hmac_fails) {
  Signer good(&rwtest::hmacSha256);
  rwtest::setKeyHex(good, rwtest::kKeyAHex);
  const std::string sig = good.signHex("x");
  CHECK(good.verifyHex("x", sig));

  Signer signer(&failingHmac);
  rwtest::setKeyHex(signer, rwtest::kKeyAHex);
  CHECK(signer.hasKey());
  CHECK_EQ(signer.signHex("x"), "");
  CHECK(!signer.verifyHex("x", sig));
  CHECK(!signer.verifyHex("x", std::string(64, '0')));
}

TEST(signer_with_a_null_hmac_fails_safe) {
  Signer good(&rwtest::hmacSha256);
  rwtest::setKeyHex(good, rwtest::kKeyAHex);
  const std::string sig = good.signHex("x");

  Signer signer(nullptr);
  rwtest::setKeyHex(signer, rwtest::kKeyAHex);
  CHECK(signer.hasKey());
  CHECK_EQ(signer.signHex("x"), "");
  CHECK(!signer.verifyHex("x", sig));
}

TEST(signer_clear_key_forgets_it) {
  Signer signer(&rwtest::hmacSha256);
  rwtest::setKeyHex(signer, rwtest::kKeyAHex);
  const std::string sig = signer.signHex("x");
  CHECK(signer.hasKey());
  signer.clearKey();
  CHECK(!signer.hasKey());
  CHECK(!signer.verifyHex("x", sig));
}

TEST(signer_equal_constant_time) {
  const uint8_t a[] = {1, 2, 3};
  const uint8_t b[] = {1, 2, 3};
  const uint8_t c[] = {1, 2, 4};
  const uint8_t d[] = {9, 2, 3};  // differs in the first byte only
  CHECK(rw::equalConstantTime(a, b, 3));
  CHECK(!rw::equalConstantTime(a, c, 3));
  CHECK(rw::equalConstantTime(a, c, 2));
  CHECK(!rw::equalConstantTime(d, a, 3));
  CHECK(!rw::equalConstantTime(a, d, 3));
}
