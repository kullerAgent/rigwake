#include "NtfyWire.h"

#include "PairingCode.h"
#include "Text.h"

namespace rw {
namespace {

bool isAsciiDigit(char c) { return c >= '0' && c <= '9'; }
bool isAsciiLetter(char c) { return (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z'); }

bool isSinceDuration(const std::string& since) {
  if (since.size() < 2 || since.size() > 5 || since.back() != 's') return false;
  for (size_t i = 0; i + 1 < since.size(); ++i) {
    if (!isAsciiDigit(since[i])) return false;
  }
  return true;
}

constexpr char kHeaders[] = "Host: ntfy.sh\r\nUser-Agent: rigwake\r\n";

}  // namespace

bool isNtfyMessageId(const std::string& id) {
  if (id.size() != kNtfyIdChars) return false;
  bool letter = false;
  for (char c : id) {
    if (isAsciiLetter(c)) {
      letter = true;
    } else if (!isAsciiDigit(c)) {
      return false;
    }
  }
  return letter;
}

int httpStatusCode(const std::string& statusLine) {
  // "HTTP/1.0 200 OK" or "HTTP/1.1 429 Too Many Requests": a 3-digit code
  // after the first space, followed by a space or the end of the line.
  if (statusLine.compare(0, 7, "HTTP/1.") != 0) return -1;
  const size_t space = statusLine.find(' ');
  if (space == std::string::npos || statusLine.size() < space + 4) return -1;
  int code = 0;
  for (size_t i = space + 1; i < space + 4; ++i) {
    if (!isAsciiDigit(statusLine[i])) return -1;
    code = code * 10 + (statusLine[i] - '0');
  }
  if (statusLine.size() > space + 4 && statusLine[space + 4] != ' ') return -1;
  return code;
}

std::string subscribeRequest(const std::string& channel, const std::string& since) {
  if (!isChannelName(channel)) return "";
  if (!isNtfyMessageId(since) && !isSinceDuration(since)) return "";
  std::string request = "GET /";
  request += channel;
  request += "/json?since=";
  request += since;
  request += " HTTP/1.0\r\n";
  request += kHeaders;
  request += "\r\n";
  return request;
}

std::string publishRequest(const std::string& channel, const std::string& body) {
  if (!isChannelName(channel) || body.empty() || body.size() > kMaxPublishBytes) return "";
  std::string request = "POST /";
  request += channel;
  request += " HTTP/1.1\r\n";
  request += kHeaders;
  request += "Content-Type: text/plain\r\nContent-Length: ";
  appendDecimal(request, static_cast<int64_t>(body.size()));
  request += "\r\nConnection: close\r\n\r\n";
  request += body;
  return request;
}

}  // namespace rw
