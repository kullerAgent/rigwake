#include "Parse.h"

#include "Text.h"

namespace rw {
namespace {

bool isHexDigit(char c) { return (c >= '0' && c <= '9') || (c >= 'a' && c <= 'f') || (c >= 'A' && c <= 'F'); }

// WPA2: empty (an open network), 8-63 printable ASCII characters, or 64 hex digits.
bool passwordOk(const std::string& password) {
  if (password.empty()) return true;
  if (password.size() == 64) {
    for (char c : password) {
      if (!isHexDigit(c)) return false;
    }
    return true;
  }
  if (password.size() < 8 || password.size() > 63) return false;
  for (char c : password) {
    const unsigned char u = static_cast<unsigned char>(c);
    if (u < 0x20 || u > 0x7e) return false;
  }
  return true;
}

}  // namespace

std::vector<std::string> splitWords(const std::string& line) {
  std::vector<std::string> words;
  std::string word;
  for (char c : line) {
    if (c == ' ') {
      if (!word.empty()) words.push_back(word);
      word.clear();
    } else {
      word += c;
    }
  }
  if (!word.empty()) words.push_back(word);
  return words;
}

bool parseMac(const std::string& text, uint8_t* out6) {
  if (text.size() != 17) return false;
  const char separator = text[2];
  if (separator != ':' && separator != '-') return false;
  std::string hex;
  for (size_t i = 0; i < 17; ++i) {
    if (i % 3 == 2) {
      if (text[i] != separator) return false;
    } else {
      hex += text[i];
    }
  }
  uint8_t mac[6] = {};
  if (!hexToBytes(hex, mac, 6)) return false;
  // A PC's network card has a unicast address: the lowest bit of the first
  // byte is clear (it is set for multicast and broadcast), and it isn't all zero.
  if ((mac[0] & 0x01) != 0) return false;
  bool allZero = true;
  for (size_t i = 0; i < 6; ++i) allZero = allZero && mac[i] == 0;
  if (allZero) return false;
  for (size_t i = 0; i < 6; ++i) out6[i] = mac[i];
  return true;
}

bool parseIpv4(const std::string& text, uint8_t* out4) {
  uint8_t parts[4] = {};
  size_t part = 0;
  size_t digits = 0;
  int value = 0;
  for (size_t i = 0; i <= text.size(); ++i) {
    const char c = i < text.size() ? text[i] : '.';
    if (c == '.') {
      if (digits == 0 || part >= 4) return false;
      parts[part++] = static_cast<uint8_t>(value);
      digits = 0;
      value = 0;
    } else if (c >= '0' && c <= '9') {
      if (digits > 0 && value == 0) return false;  // a leading zero
      value = value * 10 + (c - '0');
      if (++digits > 3 || value > 255) return false;
    } else {
      return false;
    }
  }
  if (part != 4) return false;
  for (size_t i = 0; i < 4; ++i) out4[i] = parts[i];
  return true;
}

bool parseWifiFields(const std::string& ssidHex, const std::string& passwordHex, std::string& ssid,
                     std::string& password) {
  const bool ok = hexToText(ssidHex, ssid, 32) && !ssid.empty() && ssid.find('\0') == std::string::npos &&
                  hexToText(passwordHex, password, 64) && passwordOk(password);
  if (!ok) {
    wipe(ssid);
    wipe(password);
  }
  return ok;
}

}  // namespace rw
