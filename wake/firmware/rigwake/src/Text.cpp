#include "Text.h"

namespace rw {
namespace {

constexpr char kHexDigits[] = "0123456789abcdef";

int hexValue(char c) {
  if (c >= '0' && c <= '9') return c - '0';
  if (c >= 'a' && c <= 'f') return c - 'a' + 10;
  if (c >= 'A' && c <= 'F') return c - 'A' + 10;
  return -1;
}

}  // namespace

std::string toHex(const uint8_t* data, size_t len) {
  std::string out;
  out.reserve(len * 2);
  for (size_t i = 0; i < len; ++i) {
    out += kHexDigits[data[i] >> 4];
    out += kHexDigits[data[i] & 0x0f];
  }
  return out;
}

bool isLowerHex(const std::string& text, size_t length) {
  if (text.size() != length) return false;
  for (char c : text) {
    if (!((c >= '0' && c <= '9') || (c >= 'a' && c <= 'f'))) return false;
  }
  return true;
}

bool hexToBytes(const std::string& hex, uint8_t* out, size_t len) {
  if (hex.size() != len * 2) {
    wipeBytes(out, len);
    return false;
  }
  for (size_t i = 0; i < len; ++i) {
    const int high = hexValue(hex[2 * i]);
    const int low = hexValue(hex[2 * i + 1]);
    if (high < 0 || low < 0) {
      wipeBytes(out, len);
      return false;
    }
    out[i] = static_cast<uint8_t>((high << 4) | low);
  }
  return true;
}

bool hexToText(const std::string& hex, std::string& out, size_t maxBytes) {
  wipe(out);
  if (hex.size() % 2 != 0 || hex.size() / 2 > maxBytes) return false;
  // One buffer, sized up front: growing it would leave old copies of the
  // decoded bytes behind in freed memory.
  out.reserve(hex.size() / 2);
  for (size_t i = 0; i < hex.size(); i += 2) {
    const int high = hexValue(hex[i]);
    const int low = hexValue(hex[i + 1]);
    if (high < 0 || low < 0) {
      wipe(out);
      return false;
    }
    out += static_cast<char>((high << 4) | low);
  }
  return true;
}

void wipeBytes(void* data, size_t len) {
  volatile unsigned char* p = static_cast<volatile unsigned char*>(data);
  for (size_t i = 0; i < len; ++i) p[i] = 0;
}

void wipe(std::string& text) {
  // A string that was shortened can still hold old bytes past size(), so the
  // whole buffer is zeroed. Growing to capacity() never reallocates.
  text.resize(text.capacity());
  wipeBytes(&text[0], text.size());
  text.clear();
}

void appendDecimal(std::string& out, int64_t value) {
  // Work on the magnitude as unsigned, so the most negative value works too.
  uint64_t magnitude = value < 0 ? 0 - static_cast<uint64_t>(value) : static_cast<uint64_t>(value);
  char digits[20];
  size_t count = 0;
  do {
    digits[count++] = static_cast<char>('0' + magnitude % 10);
    magnitude /= 10;
  } while (magnitude != 0);
  if (value < 0) out += '-';
  while (count > 0) out += digits[--count];
}

}  // namespace rw
