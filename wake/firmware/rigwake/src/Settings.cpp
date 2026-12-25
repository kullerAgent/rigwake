#include "Settings.h"

#include "PairingCode.h"
#include "Text.h"
#include "Types.h"

namespace rw {
namespace {

constexpr char kNamespace[] = "rigwake";
constexpr char kSsid[] = "ssid";
constexpr char kPass[] = "pass";
constexpr char kPcMac[] = "pcmac";
constexpr char kPcIp[] = "pcip";
constexpr char kLastIp[] = "lastip";
constexpr char kPingFlag[] = "pingflag";
constexpr char kKey[] = "key";
constexpr char kCommands[] = "chc";
constexpr char kStatus[] = "chs";
constexpr char kLastPress[] = "lastpress";
constexpr char kMaxT[] = "maxt";

}  // namespace

bool Settings::begin() {
  open_ = prefs_.begin(kNamespace, false);
  return open_;
}

bool Settings::loadString(const char* key, std::string& out, size_t maxLen) {
  wipe(out);
  if (!open_ || !prefs_.isKey(key)) return false;
  char buf[72];  // the longest value is a 64-character password
  if (maxLen + 1 > sizeof(buf)) return false;
  const size_t n = prefs_.getString(key, buf, maxLen + 1);
  const bool ok = n > 0 && n <= maxLen + 1;
  if (ok) out.assign(buf, strnlen(buf, maxLen));
  wipeBytes(buf, sizeof(buf));
  return ok;
}

bool Settings::loadI64(const char* key, int64_t& out) {
  if (!open_ || !prefs_.isKey(key)) return false;
  out = prefs_.getLong64(key, 0);
  return true;
}

bool Settings::loadWifi(std::string& ssid, std::string& password) {
  const bool ok = loadString(kSsid, ssid, 32) && !ssid.empty();
  // No password key means an open network.
  if (!ok || !loadString(kPass, password, 64)) wipe(password);
  if (!ok) wipe(ssid);
  return ok;
}

bool Settings::saveWifi(const std::string& ssid, const std::string& password) {
  if (!open_) return false;
  // The password first, the name last: if a write fails, no new name is left
  // with an old password (and Box puts the old pair back).
  if (!password.empty()) {
    if (prefs_.putString(kPass, password.c_str()) != password.size()) return false;
  } else {
    // putString returns 0 for an empty value whether or not it worked, so an open
    // network removes the key instead, and checks that it is gone.
    prefs_.remove(kPass);
    if (prefs_.isKey(kPass)) return false;
  }
  return prefs_.putString(kSsid, ssid.c_str()) == ssid.size();
}

bool Settings::loadPcMac(uint8_t* mac6) {
  return open_ && prefs_.getBytesLength(kPcMac) == 6 && prefs_.getBytes(kPcMac, mac6, 6) == 6;
}

bool Settings::savePcMac(const uint8_t* mac6) { return open_ && prefs_.putBytes(kPcMac, mac6, 6) == 6; }

uint32_t Settings::loadPcIp() { return open_ ? prefs_.getULong(kPcIp, 0) : 0; }

bool Settings::savePcIp(uint32_t ip) { return open_ && prefs_.putULong(kPcIp, ip) == 4; }

uint32_t Settings::loadLastIp() { return open_ ? prefs_.getULong(kLastIp, 0) : 0; }

bool Settings::saveLastIp(uint32_t ip) { return open_ && prefs_.putULong(kLastIp, ip) == 4; }

bool Settings::loadPingFlag() { return open_ && prefs_.getUChar(kPingFlag, 0) == 1; }

bool Settings::savePingFlag(bool set) { return open_ && prefs_.putUChar(kPingFlag, set ? 1 : 0) == 1; }

bool Settings::loadPairing(uint8_t* key32, std::string& commands, std::string& status) {
  const bool ok = open_ && prefs_.getBytesLength(kKey) == kKeyBytes && prefs_.getBytes(kKey, key32, kKeyBytes) == kKeyBytes &&
                  loadString(kCommands, commands, 25) && loadString(kStatus, status, 25) && isChannelName(commands) &&
                  isChannelName(status) && commands != status;
  if (!ok) {
    wipeBytes(key32, kKeyBytes);
    wipe(commands);
    wipe(status);
  }
  return ok;
}

bool Settings::savePairing(const uint8_t* key32, const std::string& commands, const std::string& status) {
  return open_ && prefs_.putBytes(kKey, key32, kKeyBytes) == kKeyBytes &&
         prefs_.putString(kCommands, commands.c_str()) == commands.size() &&
         prefs_.putString(kStatus, status.c_str()) == status.size();
}

bool Settings::loadLastPress(int64_t& unixTime) { return loadI64(kLastPress, unixTime); }

bool Settings::saveLastPress(int64_t unixTime) { return open_ && prefs_.putLong64(kLastPress, unixTime) == 8; }

bool Settings::loadMaxT(int64_t& t) { return loadI64(kMaxT, t); }

bool Settings::saveMaxT(int64_t t) { return open_ && prefs_.putLong64(kMaxT, t) == 8; }

}  // namespace rw
