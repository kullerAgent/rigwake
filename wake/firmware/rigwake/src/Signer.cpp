#include "Signer.h"

#include <cstring>

#include "Text.h"

namespace rw {

bool equalConstantTime(const uint8_t* a, const uint8_t* b, size_t len) {
  // volatile, so the compiler can't stop the loop early once a difference shows.
  volatile uint8_t diff = 0;
  for (size_t i = 0; i < len; ++i) diff = static_cast<uint8_t>(diff | (a[i] ^ b[i]));
  return diff == 0;
}

void Signer::setKey(const uint8_t* key) {
  std::memcpy(key_, key, kKeyBytes);
  hasKey_ = true;
}

void Signer::clearKey() {
  wipeBytes(key_, sizeof(key_));
  hasKey_ = false;
}

std::string Signer::commandText(CommandKind kind, int64_t t, const std::string& nonce) {
  std::string text = "rw1|cmd|";
  text += commandName(kind);
  text += '|';
  appendDecimal(text, t);
  text += '|';
  text += nonce;
  return text;
}

std::string Signer::statusText(PcState pc, Phase ph, Reason r, int64_t t, const std::string& nonce) {
  std::string text = "rw1|st|";
  text += pcName(pc);
  text += '|';
  text += phaseName(ph);
  text += '|';
  text += reasonName(r);
  text += '|';
  appendDecimal(text, t);
  text += '|';
  text += nonce;
  return text;
}

// The tag buffers below are wiped before every return, so no tag is left on
// the stack.

std::string Signer::signHex(const std::string& text) const {
  if (!hasKey_ || hmac_ == nullptr) return "";
  uint8_t mac[kHmacBytes] = {};
  const bool ok = hmac_(key_, kKeyBytes, reinterpret_cast<const uint8_t*>(text.data()), text.size(), mac);
  std::string hex = ok ? toHex(mac, kHmacBytes) : std::string();
  wipeBytes(mac, sizeof(mac));
  return hex;
}

bool Signer::verifyHex(const std::string& text, const std::string& signatureHex) const {
  if (!hasKey_ || hmac_ == nullptr || !isLowerHex(signatureHex, kSignatureHexChars)) return false;
  uint8_t given[kHmacBytes] = {};
  uint8_t expected[kHmacBytes] = {};
  const bool ok =
      hexToBytes(signatureHex, given, kHmacBytes) &&
      hmac_(key_, kKeyBytes, reinterpret_cast<const uint8_t*>(text.data()), text.size(), expected) &&
      equalConstantTime(given, expected, kHmacBytes);
  wipeBytes(given, sizeof(given));
  wipeBytes(expected, sizeof(expected));
  return ok;
}

}  // namespace rw
