#pragma once

#include <cstdint>
#include <string>
#include <vector>

namespace rw {

// Splits a console line on spaces. Runs of spaces count as one.
std::vector<std::string> splitWords(const std::string& line);

// "aa:bb:cc:dd:ee:ff", with ':' or '-' between bytes, either case. The address
// must be unicast: the all-zero address and multicast ones (the lowest bit of
// the first byte set, which includes broadcast ff:ff:ff:ff:ff:ff) are
// rejected. Locally administered addresses, such as 02:00:5e:..., are fine.
// On failure `out6` is left untouched.
bool parseMac(const std::string& text, uint8_t* out6);

// Dotted decimal "a.b.c.d": each part 0-255, no leading zeros, no spaces. On
// failure `out4` is left untouched. Purely syntactic: which addresses make
// sense is up to the caller.
bool parseIpv4(const std::string& text, uint8_t* out4);

// The two hex fields of `wifi set <hex ssid> <hex password>`.
// - The SSID must be 1-32 bytes with no zero byte. Other bytes are allowed,
//   because SSIDs are often UTF-8.
// - The password follows WPA2: empty (an open network), 8-63 printable ASCII
//   characters (0x20-0x7e), or 64 hex digits (a raw key).
// On failure both outputs are overwritten and left empty, so a rejected
// password doesn't linger.
bool parseWifiFields(const std::string& ssidHex, const std::string& passwordHex, std::string& ssid,
                     std::string& password);

}  // namespace rw
