#pragma once

#include <cstddef>
#include <cstdint>
#include <string>

#include "Types.h"

namespace rw {

// The longest console line. `wifi set` is the longest command:
// "wifi set " + 64 hex (32-byte SSID) + " " + 128 hex (64-character password).
constexpr size_t kConsoleMaxLine = 256;
static_assert(kConsoleMaxLine >= 9 + 64 + 1 + 128, "wifi set must fit on one console line");

// The USB console commands (spec "USB console").
enum class ConsoleKind : uint8_t {
  kEmpty,    // a blank line: no reply
  kUnknown,  // anything else: "unknown command", never echoed
  kInfo,
  kSelfTest,
  kProbe,
  kClick,
  kPanicCheck,  // desk test only: hold the relay, then crash on purpose
  kSetPcMac,
  kSetPcIp,
  kSetPcIpAuto,
  kWifiScan,
  kWifiSet,
  kPairNew,
  kPingFlagClear,
  kBench,
};

// One parsed console line. A known command with bad arguments has `error` set
// ("bad_mac", "bad_ip", "bad_fields" or "bad_args") and its fields empty. The
// destructor wipes the password, the key and the channel names.
struct ConsoleRequest {
  ConsoleKind kind = ConsoleKind::kEmpty;
  const char* error = nullptr;
  uint8_t mac[6] = {};             // kSetPcMac
  uint8_t ip[4] = {};              // kSetPcIp
  std::string ssid;                // kWifiSet
  std::string password;            // kWifiSet; empty for an open network
  uint8_t key[kKeyBytes] = {};     // kBench
  std::string commands;            // kBench
  std::string status;              // kBench

  ConsoleRequest() = default;
  ~ConsoleRequest() { clear(); }
  ConsoleRequest(const ConsoleRequest&) = delete;
  ConsoleRequest& operator=(const ConsoleRequest&) = delete;

  bool ok() const { return error == nullptr; }
  void clear();  // back to kEmpty, secrets wiped
};

// Parses one console line, without its newline. Words are separated by one or
// more spaces; leading and trailing spaces are ignored. Commands are lowercase
// and exact; a known command word with extra words is kUnknown.
// `wifi set <hex ssid>` with no password field means an open network.
// `bench <hex key> <commands> <status>` needs a 64-hex key and two different
// channel names.
// Copies of secret words are wiped before it returns; the caller wipes `line`.
void parseConsoleLine(const std::string& line, ConsoleRequest& out);

}  // namespace rw
