#include <cstddef>
#include <cstdint>
#include <string>

#include "PairingCode.h"
#include "TestVectors.h"
#include "Text.h"
#include "TinyTest.h"

namespace {

std::string encode(const std::string& text) {
  return rw::base64UrlEncode(reinterpret_cast<const uint8_t*>(text.data()), text.size());
}

// Channel names made from bytes that have nothing to do with any test key:
// 40..4f and 50..5f, as in the shared pairing vector.
const std::string kCommands = "rw-QEFCQ0RFRkdISUpLTE1OTw";
const std::string kStatus = "rw-UFFSU1RVVldYWVpbXF1eXw";

// Key A from wake/test-vectors.json: the bytes 00 01 02 ... 1f.
void fillKeyA(uint8_t* key) {
  for (size_t i = 0; i < rw::kKeyBytes; ++i) key[i] = static_cast<uint8_t>(i);
}

}  // namespace

TEST(pairing_base64url_rfc4648) {
  CHECK_EQ(encode(""), "");
  CHECK_EQ(encode("f"), "Zg");
  CHECK_EQ(encode("fo"), "Zm8");
  CHECK_EQ(encode("foo"), "Zm9v");
  CHECK_EQ(encode("foob"), "Zm9vYg");
  CHECK_EQ(encode("fooba"), "Zm9vYmE");
  CHECK_EQ(encode("foobar"), "Zm9vYmFy");
}

TEST(pairing_base64url_uses_url_characters) {
  const uint8_t bytes[] = {0xfb, 0xff};
  CHECK_EQ(rw::base64UrlEncode(bytes, 2), "-_8");
}

TEST(pairing_channel_names) {
  uint8_t random[16];
  for (int i = 0; i < 16; ++i) random[i] = static_cast<uint8_t>(0x40 + i);
  const std::string name = rw::makeChannelName(random);
  CHECK_EQ(name, kCommands);
  CHECK(rw::isChannelName(name));
}

TEST(pairing_channel_name_checks) {
  CHECK(rw::isChannelName(kStatus));
  CHECK(!rw::isChannelName("rw-UFFSU1RVVldYWVpbXF1eX"));
  CHECK(!rw::isChannelName("rw-UFFSU1RVVldYWVpbXF1eXwA"));
  CHECK(!rw::isChannelName("xx-UFFSU1RVVldYWVpbXF1eXw"));
  CHECK(!rw::isChannelName("rw-UFFSU1RVVldYWVpbXF1e/w"));
  CHECK(!rw::isChannelName(""));
}

TEST(pairing_code_matches_vectors) {
  for (const auto& v : rw::vectors::kPairingVectors) {
    uint8_t key[rw::kKeyBytes];
    CHECK(rw::hexToBytes(v.keyHex, key, rw::kKeyBytes));
    CHECK_EQ(rw::makePairingCode(key, v.commands, v.status), std::string(v.code));
  }
}

TEST(pairing_code_needs_good_channel_names) {
  uint8_t key[rw::kKeyBytes];
  fillKeyA(key);
  CHECK(!rw::makePairingCode(key, kCommands, kStatus).empty());
  CHECK_EQ(rw::makePairingCode(key, kCommands, "status\"x"), "");
  CHECK_EQ(rw::makePairingCode(key, "", kStatus), "");
}

TEST(pairing_code_refuses_equal_names) {
  uint8_t key[rw::kKeyBytes];
  fillKeyA(key);
  CHECK_EQ(rw::makePairingCode(key, kCommands, kCommands), "");
  CHECK_EQ(rw::makePairingCode(key, kStatus, kStatus), "");
}

TEST(pairing_code_refuses_names_made_from_the_key) {
  uint8_t key[rw::kKeyBytes];
  fillKeyA(key);
  // Only here, to check they're refused: the names that would spell out the key.
  const std::string firstHalf = rw::makeChannelName(key);
  const std::string secondHalf = rw::makeChannelName(key + 16);
  CHECK_EQ(rw::makePairingCode(key, firstHalf, kStatus), "");
  CHECK_EQ(rw::makePairingCode(key, kCommands, firstHalf), "");
  CHECK_EQ(rw::makePairingCode(key, secondHalf, kStatus), "");
  CHECK_EQ(rw::makePairingCode(key, kCommands, secondHalf), "");
  CHECK_EQ(rw::makePairingCode(key, firstHalf, secondHalf), "");
}
