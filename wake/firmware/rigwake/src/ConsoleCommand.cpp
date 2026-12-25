#include "ConsoleCommand.h"

#include "PairingCode.h"
#include "Parse.h"
#include "Text.h"

namespace rw {
namespace {

constexpr size_t kMaxWords = 5;

// Word positions in the line, so no secret is copied just to split it.
struct Words {
  size_t pos[kMaxWords] = {};
  size_t len[kMaxWords] = {};
  size_t count = 0;
  bool tooMany = false;
};

Words split(const std::string& line) {
  Words w;
  size_t i = 0;
  while (i < line.size()) {
    while (i < line.size() && line[i] == ' ') ++i;
    if (i == line.size()) break;
    const size_t start = i;
    while (i < line.size() && line[i] != ' ') ++i;
    if (w.count == kMaxWords) {
      w.tooMany = true;
      break;
    }
    w.pos[w.count] = start;
    w.len[w.count] = i - start;
    ++w.count;
  }
  return w;
}

bool wordIs(const std::string& line, const Words& w, size_t index, const char* text) {
  return index < w.count && line.compare(w.pos[index], w.len[index], text) == 0;
}

std::string word(const std::string& line, const Words& w, size_t index) {
  return index < w.count ? line.substr(w.pos[index], w.len[index]) : std::string();
}

// A command of exactly the words given, nothing after them.
bool isExactly(const std::string& line, const Words& w, const char* a, const char* b = nullptr) {
  const size_t n = b == nullptr ? 1 : 2;
  return w.count == n && wordIs(line, w, 0, a) && (b == nullptr || wordIs(line, w, 1, b));
}

void parseWifiSet(const std::string& line, const Words& w, ConsoleRequest& out) {
  out.kind = ConsoleKind::kWifiSet;
  if (w.count != 3 && w.count != 4) {
    out.error = "bad_fields";
    return;
  }
  std::string ssidHex = word(line, w, 2);
  std::string passwordHex = word(line, w, 3);  // "" when missing: an open network
  if (!parseWifiFields(ssidHex, passwordHex, out.ssid, out.password)) out.error = "bad_fields";
  wipe(ssidHex);
  wipe(passwordHex);
}

void parseBench(const std::string& line, const Words& w, ConsoleRequest& out) {
  out.kind = ConsoleKind::kBench;
  if (w.count != 4) {
    out.error = "bad_args";
    return;
  }
  std::string keyHex = word(line, w, 1);
  const bool keyOk = hexToBytes(keyHex, out.key, kKeyBytes);
  wipe(keyHex);
  out.commands = word(line, w, 2);
  out.status = word(line, w, 3);
  if (!keyOk || !isChannelName(out.commands) || !isChannelName(out.status) || out.commands == out.status) {
    wipeBytes(out.key, kKeyBytes);
    wipe(out.commands);
    wipe(out.status);
    out.error = "bad_args";
  }
}

}  // namespace

void ConsoleRequest::clear() {
  kind = ConsoleKind::kEmpty;
  error = nullptr;
  wipeBytes(mac, sizeof(mac));
  wipeBytes(ip, sizeof(ip));
  wipe(ssid);
  wipe(password);
  wipeBytes(key, sizeof(key));
  wipe(commands);
  wipe(status);
}

void parseConsoleLine(const std::string& line, ConsoleRequest& out) {
  out.clear();
  const Words w = split(line);
  if (w.count == 0 && !w.tooMany) return;  // kEmpty
  out.kind = ConsoleKind::kUnknown;
  if (w.tooMany) return;

  if (isExactly(line, w, "info")) {
    out.kind = ConsoleKind::kInfo;
  } else if (isExactly(line, w, "selftest")) {
    out.kind = ConsoleKind::kSelfTest;
  } else if (isExactly(line, w, "probe")) {
    out.kind = ConsoleKind::kProbe;
  } else if (isExactly(line, w, "click")) {
    out.kind = ConsoleKind::kClick;
  } else if (isExactly(line, w, "paniccheck")) {
    out.kind = ConsoleKind::kPanicCheck;
  } else if (isExactly(line, w, "wifi", "scan")) {
    out.kind = ConsoleKind::kWifiScan;
  } else if (isExactly(line, w, "pair", "new")) {
    out.kind = ConsoleKind::kPairNew;
  } else if (isExactly(line, w, "pingflag", "clear")) {
    out.kind = ConsoleKind::kPingFlagClear;
  } else if (wordIs(line, w, 0, "set") && wordIs(line, w, 1, "pcmac")) {
    out.kind = ConsoleKind::kSetPcMac;
    if (w.count != 3 || !parseMac(word(line, w, 2), out.mac)) out.error = "bad_mac";
  } else if (wordIs(line, w, 0, "set") && wordIs(line, w, 1, "pcip")) {
    if (w.count == 3 && wordIs(line, w, 2, "auto")) {
      out.kind = ConsoleKind::kSetPcIpAuto;
    } else {
      out.kind = ConsoleKind::kSetPcIp;
      if (w.count != 3 || !parseIpv4(word(line, w, 2), out.ip)) out.error = "bad_ip";
    }
  } else if (wordIs(line, w, 0, "wifi") && wordIs(line, w, 1, "set")) {
    parseWifiSet(line, w, out);
  } else if (wordIs(line, w, 0, "bench")) {
    parseBench(line, w, out);
  }
}

}  // namespace rw
