#include "StatusMessage.h"

#include "Text.h"

namespace rw {

std::string buildStatus(const Signer& signer, PcState pc, Phase ph, Reason r, int64_t t, const std::string& nonce) {
  if (!signer.hasKey() || !isLowerHex(nonce, kNonceHexChars)) return "";
  const std::string signature = signer.signHex(Signer::statusText(pc, ph, r, t, nonce));
  if (signature.empty()) return "";  // the HMAC failed: never publish an unsigned status
  // The names never need JSON escaping.
  std::string json = "{\"v\":1,\"pc\":\"";
  json += pcName(pc);
  json += "\",\"ph\":\"";
  json += phaseName(ph);
  json += "\",\"r\":\"";
  json += reasonName(r);
  json += "\",\"t\":";
  appendDecimal(json, t);
  json += ",\"n\":\"";
  json += nonce;
  json += "\",\"s\":\"";
  json += signature;
  json += "\"}";
  return json;
}

}  // namespace rw
