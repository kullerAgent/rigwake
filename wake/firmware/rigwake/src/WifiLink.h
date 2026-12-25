#pragma once

#include <cstdint>
#include <string>

namespace rw {

// The box's Wi-Fi station. The core reconnects on its own after a drop; the
// main loop restarts the box if Wi-Fi stays down for 10 minutes (Box).
class WifiLink {
 public:
  // Station mode, power save off (spec "ntfy link"), nothing saved by the Wi-Fi
  // driver itself. Joins the saved network if there is one.
  void begin(const std::string& ssid, const std::string& password);

  bool connected() const;
  int rssi() const;
  uint32_t ip() const;       // host order; 0 when not connected
  uint32_t netmask() const;  // host order; 0 when not connected

  // `wifi scan`: one line per 2.4 GHz network, then "wifi scan end". SSIDs are
  // printed in hex, so a network's name can't fake a reply line.
  void scan();

  // `wifi set`: tries the network for up to 20 s. Returns "ok" or a reason:
  // "not_found", "wrong_password" or "failed". On failure it goes back to the
  // previous network, given in `oldSsid` and `oldPassword` (empty: none).
  const char* tryJoin(const std::string& ssid, const std::string& password, const std::string& oldSsid,
                      const std::string& oldPassword);
};

}  // namespace rw
