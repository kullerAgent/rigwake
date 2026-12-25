// The shared test vectors themselves. The units' own tests use them too.
#include <cstdint>
#include <string>
#include <vector>

#include "Sha256.h"
#include "TestVectors.h"
#include "Text.h"
#include "TinyTest.h"

TEST(vectors_hmac_match_portable_sha256) {
  for (const auto& v : rw::vectors::kHmacVectors) {
    const std::string keyHex = v.keyHex;
    std::vector<uint8_t> key(keyHex.size() / 2);
    CHECK(rw::hexToBytes(keyHex, key.data(), key.size()));
    const std::string text = v.text;
    uint8_t mac[32];
    CHECK(rwtest::hmacSha256(key.data(), key.size(), reinterpret_cast<const uint8_t*>(text.data()), text.size(), mac));
    CHECK_EQ(rw::toHex(mac, 32), std::string(v.macHex));
  }
}

TEST(vectors_have_every_kind) {
  CHECK(sizeof(rw::vectors::kHmacVectors) / sizeof(rw::vectors::kHmacVectors[0]) >= 4);
  CHECK(sizeof(rw::vectors::kCommandVectors) / sizeof(rw::vectors::kCommandVectors[0]) >= 5);
  CHECK(sizeof(rw::vectors::kStatusVectors) / sizeof(rw::vectors::kStatusVectors[0]) >= 4);
  CHECK(sizeof(rw::vectors::kPairingVectors) / sizeof(rw::vectors::kPairingVectors[0]) >= 1);
}
