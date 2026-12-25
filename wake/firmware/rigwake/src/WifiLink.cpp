#include "WifiLink.h"

#include <Arduino.h>
#include <WiFi.h>

#include <atomic>

#include "Log.h"
#include "Text.h"

namespace rw {
namespace {

std::atomic<uint8_t> lastReason{0};

uint32_t hostOrder(const IPAddress& a) {
  return static_cast<uint32_t>(a[0]) << 24 | static_cast<uint32_t>(a[1]) << 16 |
         static_cast<uint32_t>(a[2]) << 8 | a[3];
}

const char* joinFailureName(uint8_t reason) {
  switch (reason) {
    case WIFI_REASON_NO_AP_FOUND:
    case WIFI_REASON_NO_AP_FOUND_W_COMPATIBLE_SECURITY:
    case WIFI_REASON_NO_AP_FOUND_IN_AUTHMODE_THRESHOLD:
    case WIFI_REASON_NO_AP_FOUND_IN_RSSI_THRESHOLD:
      return "not_found";
    case WIFI_REASON_AUTH_FAIL:
    case WIFI_REASON_4WAY_HANDSHAKE_TIMEOUT:
    case WIFI_REASON_HANDSHAKE_TIMEOUT:
    case WIFI_REASON_AUTH_EXPIRE:
      return "wrong_password";
    default:
      return "failed";
  }
}

void join(const std::string& ssid, const std::string& password) {
  WiFi.begin(ssid.c_str(), password.empty() ? nullptr : password.c_str());
}

}  // namespace

void WifiLink::begin(const std::string& ssid, const std::string& password) {
  WiFi.persistent(false);  // the driver must not keep its own copy of the password
  WiFi.mode(WIFI_STA);
  WiFi.setSleep(false);
  WiFi.setAutoReconnect(true);
  WiFi.onEvent([](arduino_event_id_t, arduino_event_info_t info) { lastReason.store(info.wifi_sta_disconnected.reason); },
               ARDUINO_EVENT_WIFI_STA_DISCONNECTED);
  if (!ssid.empty()) join(ssid, password);
}

bool WifiLink::connected() const { return WiFi.status() == WL_CONNECTED; }

int WifiLink::rssi() const { return connected() ? WiFi.RSSI() : 0; }

uint32_t WifiLink::ip() const { return connected() ? hostOrder(WiFi.localIP()) : 0; }

uint32_t WifiLink::netmask() const { return connected() ? hostOrder(WiFi.subnetMask()) : 0; }

void WifiLink::scan() {
  const int16_t n = WiFi.scanNetworks(false, false, false, 300);
  if (n < 0) {
    reply("wifi error scan_failed");
    return;
  }
  for (int16_t i = 0; i < n; ++i) {
    const String ssid = WiFi.SSID(i);
    const std::string hex = toHex(reinterpret_cast<const uint8_t*>(ssid.c_str()), ssid.length());
    reply("wifi net %s %d %s %d", hex.c_str(), static_cast<int>(WiFi.RSSI(i)),
          WiFi.encryptionType(i) == WIFI_AUTH_OPEN ? "open" : "secured", static_cast<int>(WiFi.channel(i)));
  }
  WiFi.scanDelete();
  reply("wifi scan end %d", static_cast<int>(n));
}

const char* WifiLink::tryJoin(const std::string& ssid, const std::string& password, const std::string& oldSsid,
                              const std::string& oldPassword) {
  WiFi.disconnect(false, false);
  delay(200);
  lastReason.store(0);
  join(ssid, password);
  const uint32_t start = millis();
  while (millis() - start < 20000) {
    if (connected()) return "ok";
    feedLoopWDT();
    delay(100);
  }
  const char* reason = joinFailureName(lastReason.load());
  logLine("wifi join failed reason=%u", static_cast<unsigned>(lastReason.load()));
  WiFi.disconnect(false, false);
  delay(200);
  if (!oldSsid.empty()) join(oldSsid, oldPassword);
  return reason;
}

}  // namespace rw
