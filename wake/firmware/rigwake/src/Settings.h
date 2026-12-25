#pragma once

#include <Preferences.h>

#include <cstdint>
#include <string>

namespace rw {

// What the box keeps in NVS (namespace "rigwake"). Every save commits at once
// and returns false on any write or commit error. A missing or malformed value
// loads as "not set". The bench key is never saved.
class Settings {
 public:
  bool begin();

  // Wi-Fi. The password is wiped from every buffer this class used.
  bool loadWifi(std::string& ssid, std::string& password);
  bool saveWifi(const std::string& ssid, const std::string& password);

  // The PC: its MAC, an optional fixed IP (0 = find it by ARP), and the IP it
  // was last found at (0 = none). IPs are host-order numbers (ProbePlan.h).
  bool loadPcMac(uint8_t* mac6);
  bool savePcMac(const uint8_t* mac6);
  uint32_t loadPcIp();
  bool savePcIp(uint32_t ip);
  uint32_t loadLastIp();
  bool saveLastIp(uint32_t ip);

  // The "PC has answered ping" flag.
  bool loadPingFlag();
  bool savePingFlag(bool set);

  // Pairing: the key and both channel names. Loads only a complete, valid set.
  bool loadPairing(uint8_t* key32, std::string& commands, std::string& status);
  bool savePairing(const uint8_t* key32, const std::string& commands, const std::string& status);

  // The last Turn on press, and the highest accepted command time (Unix seconds).
  bool loadLastPress(int64_t& unixTime);
  bool saveLastPress(int64_t unixTime);
  bool loadMaxT(int64_t& t);
  bool saveMaxT(int64_t t);

 private:
  bool loadString(const char* key, std::string& out, size_t maxLen);
  bool loadI64(const char* key, int64_t& out);

  Preferences prefs_;
  bool open_ = false;
};

}  // namespace rw
