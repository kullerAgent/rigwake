#include <cstdint>
#include <string>

#include "Sha256.h"
#include "Text.h"
#include "TinyTest.h"

namespace {

const uint8_t* bytes(const std::string& s) { return reinterpret_cast<const uint8_t*>(s.data()); }

std::string sha256Hex(const std::string& text) {
  uint8_t out[32];
  rwtest::sha256(bytes(text), text.size(), out);
  return rw::toHex(out, 32);
}

std::string hmacHex(const std::string& key, const std::string& text) {
  uint8_t out[32];
  CHECK(rwtest::hmacSha256(bytes(key), key.size(), bytes(text), text.size(), out));
  return rw::toHex(out, 32);
}

}  // namespace

TEST(sha256_known_hashes) {
  CHECK_EQ(sha256Hex(""), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
  CHECK_EQ(sha256Hex("abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
  CHECK_EQ(sha256Hex("abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
           "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1");
}

// 55, 56 and 64 bytes sit on the padding boundaries. These values were computed
// with node's crypto (they aren't in FIPS 180-2).
TEST(sha256_padding_edges) {
  CHECK_EQ(sha256Hex(std::string(55, 'a')), "9f4390f8d30c2dd92ec9f095b65e2b9ae9b0a925a5258e241c9f1e910f734318");
  CHECK_EQ(sha256Hex(std::string(56, 'a')), "b35439a4ac6f0948b6d6f9e3c6af0f5f590ce20f1bde7090ef7970686ec6738a");
  CHECK_EQ(sha256Hex(std::string(64, 'a')), "ffe054fe7ae0cb6dc65c3af9b61d5209f439851db43d0ba5997337df154668eb");
}

TEST(sha256_hmac_rfc4231) {
  CHECK_EQ(hmacHex(std::string(20, '\x0b'), "Hi There"),
           "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7");
  CHECK_EQ(hmacHex("Jefe", "what do ya want for nothing?"),
           "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
  CHECK_EQ(hmacHex(std::string(131, '\xaa'), "Test Using Larger Than Block-Size Key - Hash Key First"),
           "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54");
}
