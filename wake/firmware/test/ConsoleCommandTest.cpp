#include <cstdint>
#include <string>

#include "ConsoleCommand.h"
#include "TinyTest.h"

using rw::ConsoleKind;
using rw::ConsoleRequest;
using rw::parseConsoleLine;

namespace {

const char kKeyHex[] = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
const char kCommands[] = "rw-QEFCQ0RFRkdISUpLTE1OTw";
const char kStatus[] = "rw-UFFSU1RVVldYWVpbXF1eXw";

ConsoleKind kindOf(const std::string& line) {
  ConsoleRequest r;
  parseConsoleLine(line, r);
  return r.kind;
}

bool allZero(const uint8_t* data, size_t len) {
  for (size_t i = 0; i < len; ++i) {
    if (data[i] != 0) return false;
  }
  return true;
}

}  // namespace

TEST(console_simple_commands) {
  CHECK(kindOf("info") == ConsoleKind::kInfo);
  CHECK(kindOf("selftest") == ConsoleKind::kSelfTest);
  CHECK(kindOf("probe") == ConsoleKind::kProbe);
  CHECK(kindOf("click") == ConsoleKind::kClick);
  CHECK(kindOf("paniccheck") == ConsoleKind::kPanicCheck);
  CHECK(kindOf("wifi scan") == ConsoleKind::kWifiScan);
  CHECK(kindOf("pair new") == ConsoleKind::kPairNew);
  CHECK(kindOf("pingflag clear") == ConsoleKind::kPingFlagClear);
  CHECK(kindOf("set pcip auto") == ConsoleKind::kSetPcIpAuto);
}

TEST(console_blank_lines_are_empty) {
  CHECK(kindOf("") == ConsoleKind::kEmpty);
  CHECK(kindOf("   ") == ConsoleKind::kEmpty);
}

TEST(console_tolerates_extra_spaces) {
  CHECK(kindOf("  info  ") == ConsoleKind::kInfo);
  CHECK(kindOf("wifi   scan") == ConsoleKind::kWifiScan);
}

TEST(console_anything_else_is_unknown) {
  CHECK(kindOf("INFO") == ConsoleKind::kUnknown);
  CHECK(kindOf("info now") == ConsoleKind::kUnknown);
  CHECK(kindOf("click 5000") == ConsoleKind::kUnknown);
  CHECK(kindOf("wifi") == ConsoleKind::kUnknown);
  CHECK(kindOf("wifi scan now") == ConsoleKind::kUnknown);
  CHECK(kindOf("pair") == ConsoleKind::kUnknown);
  CHECK(kindOf("pair old") == ConsoleKind::kUnknown);
  CHECK(kindOf("set") == ConsoleKind::kUnknown);
  CHECK(kindOf("set key 00") == ConsoleKind::kUnknown);
  CHECK(kindOf("pingflag") == ConsoleKind::kUnknown);
  CHECK(kindOf("a b c d e f") == ConsoleKind::kUnknown);
  CHECK(kindOf("info\t") == ConsoleKind::kUnknown);
}

TEST(console_set_pcmac) {
  ConsoleRequest r;
  parseConsoleLine("set pcmac 02:00:5e:10:20:30", r);
  CHECK(r.kind == ConsoleKind::kSetPcMac);
  CHECK(r.ok());
  CHECK(r.mac[0] == 0x02 && r.mac[2] == 0x5e && r.mac[5] == 0x30);
}

TEST(console_set_pcmac_rejects_bad_input) {
  const char* lines[] = {"set pcmac", "set pcmac zz:00:5e:10:20:30", "set pcmac ff:ff:ff:ff:ff:ff",
                         "set pcmac 02:00:5e:10:20:30 extra"};
  for (const char* line : lines) {
    ConsoleRequest r;
    parseConsoleLine(line, r);
    CHECK(r.kind == ConsoleKind::kSetPcMac);
    CHECK_EQ(std::string(r.error == nullptr ? "" : r.error), "bad_mac");
    CHECK(allZero(r.mac, 6));
  }
}

TEST(console_set_pcip) {
  ConsoleRequest r;
  parseConsoleLine("set pcip 192.0.2.10", r);
  CHECK(r.kind == ConsoleKind::kSetPcIp);
  CHECK(r.ok());
  CHECK(r.ip[0] == 192 && r.ip[1] == 0 && r.ip[2] == 2 && r.ip[3] == 10);

  ConsoleRequest bad;
  parseConsoleLine("set pcip 192.0.2.300", bad);
  CHECK(bad.kind == ConsoleKind::kSetPcIp);
  CHECK_EQ(std::string(bad.error == nullptr ? "" : bad.error), "bad_ip");
  ConsoleRequest missing;
  parseConsoleLine("set pcip", missing);
  CHECK_EQ(std::string(missing.error == nullptr ? "" : missing.error), "bad_ip");
}

TEST(console_wifi_set) {
  ConsoleRequest r;
  // "HomeNet" and "secret12"
  parseConsoleLine("wifi set 486f6d654e6574 7365637265743132", r);
  CHECK(r.kind == ConsoleKind::kWifiSet);
  CHECK(r.ok());
  CHECK_EQ(r.ssid, "HomeNet");
  CHECK_EQ(r.password, "secret12");
}

TEST(console_wifi_set_without_a_password_is_an_open_network) {
  ConsoleRequest r;
  parseConsoleLine("wifi set 486f6d654e6574", r);
  CHECK(r.kind == ConsoleKind::kWifiSet);
  CHECK(r.ok());
  CHECK_EQ(r.ssid, "HomeNet");
  CHECK(r.password.empty());
}

TEST(console_wifi_set_rejects_bad_fields_and_keeps_nothing) {
  const char* lines[] = {"wifi set", "wifi set 486f6d654e6574 73", "wifi set zz 7365637265743132",
                         "wifi set 486f6d654e6574 7365637265743132 extra"};
  for (const char* line : lines) {
    ConsoleRequest r;
    parseConsoleLine(line, r);
    CHECK(r.kind == ConsoleKind::kWifiSet);
    CHECK_EQ(std::string(r.error == nullptr ? "" : r.error), "bad_fields");
    CHECK(r.ssid.empty());
    CHECK(r.password.empty());
  }
}

TEST(console_wifi_set_fits_the_longest_fields) {
  std::string ssidHex;
  for (int i = 0; i < 32; ++i) ssidHex += "61";  // 32 bytes: "aaaa..."
  const std::string passwordHex(128, '3');       // 64 bytes "3333...": a raw 64-hex-digit key
  const std::string line = "wifi set " + ssidHex + " " + passwordHex;
  CHECK(line.size() <= rw::kConsoleMaxLine);
  ConsoleRequest r;
  parseConsoleLine(line, r);
  CHECK(r.ok());
  CHECK_EQ(r.ssid, std::string(32, 'a'));
  CHECK_EQ(r.password, std::string(64, '3'));
}

TEST(console_bench) {
  ConsoleRequest r;
  parseConsoleLine(std::string("bench ") + kKeyHex + " " + kCommands + " " + kStatus, r);
  CHECK(r.kind == ConsoleKind::kBench);
  CHECK(r.ok());
  CHECK(r.key[0] == 0x00 && r.key[1] == 0x01 && r.key[31] == 0x1f);
  CHECK_EQ(r.commands, kCommands);
  CHECK_EQ(r.status, kStatus);
}

TEST(console_bench_rejects_bad_args_and_keeps_nothing) {
  const std::string lines[] = {
      "bench",
      std::string("bench ") + kKeyHex + " " + kCommands,
      std::string("bench 0011 ") + kCommands + " " + kStatus,
      std::string("bench ") + kKeyHex + " rw-short " + kStatus,
      std::string("bench ") + kKeyHex + " " + kCommands + " " + kCommands,
  };
  for (const std::string& line : lines) {
    ConsoleRequest r;
    parseConsoleLine(line, r);
    CHECK(r.kind == ConsoleKind::kBench);
    CHECK_EQ(std::string(r.error == nullptr ? "" : r.error), "bad_args");
    CHECK(allZero(r.key, rw::kKeyBytes));
    CHECK(r.commands.empty());
    CHECK(r.status.empty());
  }
}

TEST(console_a_reused_request_starts_clean) {
  ConsoleRequest r;
  parseConsoleLine("wifi set 486f6d654e6574 7365637265743132", r);
  CHECK(r.ok());
  parseConsoleLine("info", r);
  CHECK(r.kind == ConsoleKind::kInfo);
  CHECK(r.ssid.empty());
  CHECK(r.password.empty());
}
