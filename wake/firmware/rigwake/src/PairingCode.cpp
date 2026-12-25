#include "PairingCode.h"

#include "Text.h"

namespace rw {
namespace {

constexpr char kAlphabet[] = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

// The fixed parts of the pairing code and its JSON.
constexpr char kCodePrefix[] = "rigwake:";
constexpr char kJsonHead[] = "{\"v\":1,\"k\":\"";
constexpr char kJsonCommands[] = "\",\"c\":\"";
constexpr char kJsonStatus[] = "\",\"s\":\"";
constexpr char kJsonTail[] = "\"}";

bool isBase64UrlChar(char c) {
  return (c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z') || (c >= '0' && c <= '9') || c == '-' || c == '_';
}

}  // namespace

std::string base64UrlEncode(const uint8_t* data, size_t len) {
  std::string out;
  out.reserve((len * 4 + 2) / 3);
  size_t i = 0;
  for (; i + 3 <= len; i += 3) {
    const uint32_t v = (static_cast<uint32_t>(data[i]) << 16) | (static_cast<uint32_t>(data[i + 1]) << 8) | data[i + 2];
    out += kAlphabet[(v >> 18) & 63];
    out += kAlphabet[(v >> 12) & 63];
    out += kAlphabet[(v >> 6) & 63];
    out += kAlphabet[v & 63];
  }
  if (len - i == 1) {
    const uint32_t v = static_cast<uint32_t>(data[i]) << 16;
    out += kAlphabet[(v >> 18) & 63];
    out += kAlphabet[(v >> 12) & 63];
  } else if (len - i == 2) {
    const uint32_t v = (static_cast<uint32_t>(data[i]) << 16) | (static_cast<uint32_t>(data[i + 1]) << 8);
    out += kAlphabet[(v >> 18) & 63];
    out += kAlphabet[(v >> 12) & 63];
    out += kAlphabet[(v >> 6) & 63];
  }
  return out;
}

std::string makeChannelName(const uint8_t* random16) {
  // Built in one buffer and the base64 wiped, so a name made from key bytes
  // (makePairingCode checks for those) leaves no copy behind.
  std::string body = base64UrlEncode(random16, kChannelRandomBytes);
  std::string name;
  name.reserve(3 + body.size());
  name += "rw-";
  name += body;
  wipe(body);
  return name;
}

bool isChannelName(const std::string& name) {
  if (name.size() != 25 || name.compare(0, 3, "rw-") != 0) return false;
  for (size_t i = 3; i < name.size(); ++i) {
    if (!isBase64UrlChar(name[i])) return false;
  }
  return true;
}

std::string makePairingCode(const uint8_t* key, const std::string& commands, const std::string& status) {
  if (!isChannelName(commands) || !isChannelName(status)) return "";
  // Each name must come from its own random bytes. Two equal names, or a name
  // made from either half of the key (which would publish that half), are refused.
  if (commands == status) return "";
  static_assert(kKeyBytes == 2 * kChannelRandomBytes, "the key splits into two channel-sized halves");
  std::string fromKey[] = {makeChannelName(key), makeChannelName(key + kChannelRandomBytes)};
  bool madeFromKey = false;
  for (const std::string& name : fromKey) {
    if (commands == name || status == name) madeFromKey = true;
  }
  for (std::string& name : fromKey) wipe(name);
  if (madeFromKey) return "";

  // Every string below that holds the key is built in one reserved buffer, so
  // it never reallocates and leaves a copy behind, and is wiped before the
  // return. Channel names and base64url never need JSON escaping.
  std::string keyText = base64UrlEncode(key, kKeyBytes);
  std::string json;
  json.reserve(sizeof(kJsonHead) + keyText.size() + sizeof(kJsonCommands) + commands.size() + sizeof(kJsonStatus) +
               status.size() + sizeof(kJsonTail));
  json += kJsonHead;
  json += keyText;
  json += kJsonCommands;
  json += commands;
  json += kJsonStatus;
  json += status;
  json += kJsonTail;
  wipe(keyText);

  std::string body = base64UrlEncode(reinterpret_cast<const uint8_t*>(json.data()), json.size());
  wipe(json);
  std::string code;
  code.reserve(sizeof(kCodePrefix) + body.size());
  code += kCodePrefix;
  code += body;
  wipe(body);
  return code;
}

}  // namespace rw
