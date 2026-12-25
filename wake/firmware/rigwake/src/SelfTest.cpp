#include "SelfTest.h"

#include <cstdint>
#include <string>
#include <vector>

#include "PairingCode.h"
#include "StatusMessage.h"
#include "TestVectors.h"
#include "Text.h"

namespace rw {
namespace {

void record(SelfTestResult& result, bool passed, const char* name) {
  ++result.total;
  if (passed) {
    ++result.passed;
  } else if (result.firstFailure == nullptr) {
    result.firstFailure = name;
  }
}

bool hmacMatches(HmacFn hmac, const vectors::HmacVector& v) {
  if (hmac == nullptr) return false;
  const std::string keyHex = v.keyHex;
  std::vector<uint8_t> key(keyHex.size() / 2);
  if (!hexToBytes(keyHex, key.data(), key.size())) return false;
  const std::string text = v.text;
  uint8_t mac[kHmacBytes];
  if (!hmac(key.data(), key.size(), reinterpret_cast<const uint8_t*>(text.data()), text.size(), mac)) return false;
  return toHex(mac, kHmacBytes) == v.macHex;
}

// Loads a vector's 32-byte key into `signer`.
bool loadKey(Signer& signer, const char* keyHex) {
  uint8_t key[kKeyBytes];
  const bool ok = hexToBytes(keyHex, key, kKeyBytes);
  if (ok) signer.setKey(key);
  wipeBytes(key, kKeyBytes);
  return ok;
}

}  // namespace

SelfTestResult runSelfTest(HmacFn hmac) {
  SelfTestResult result;
  for (const auto& v : vectors::kHmacVectors) record(result, hmacMatches(hmac, v), v.name);

  for (const auto& v : vectors::kCommandVectors) {
    Signer signer(hmac);
    const bool passed = loadKey(signer, v.keyHex) && signer.verifyHex(v.text, v.sigHex) == v.valid &&
                        (!v.valid || signer.signHex(v.text) == v.sigHex);
    record(result, passed, v.name);
  }

  for (const auto& v : vectors::kStatusVectors) {
    Signer signer(hmac);
    const bool passed = loadKey(signer, v.keyHex) && buildStatus(signer, v.pc, v.ph, v.r, v.t, v.nonce) == v.json;
    record(result, passed, v.name);
  }

  // The pairing code needs no HMAC, but it is what the phone scans.
  for (const auto& v : vectors::kPairingVectors) {
    uint8_t key[kKeyBytes];
    bool passed = hexToBytes(v.keyHex, key, kKeyBytes);
    if (passed) {
      std::string code = makePairingCode(key, v.commands, v.status);
      passed = code == v.code;
      wipe(code);
    }
    wipeBytes(key, kKeyBytes);
    record(result, passed, v.name);
  }
  return result;
}

}  // namespace rw
