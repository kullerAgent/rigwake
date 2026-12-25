#pragma once

#include <cstddef>
#include <cstdint>
#include <string>

#include "Types.h"

namespace rw {

constexpr size_t kChannelRandomBytes = 16;

// base64url (RFC 4648 section 5) without padding.
std::string base64UrlEncode(const uint8_t* data, size_t len);

// "rw-" plus the base64url of 16 random bytes: 25 characters, 128 bits.
std::string makeChannelName(const uint8_t* random16);

// True for "rw-" followed by exactly 22 base64url characters.
bool isChannelName(const std::string& name);

// The pairing code RigWake Setup shows as a QR code:
//   "rigwake:" + base64url({"v":1,"k":"<base64url key>","c":"<commands>","s":"<status>"})
// `key` is kKeyBytes bytes. Each channel name must come from its own random
// bytes, separate from the key's. Returns "" unless both names pass
// isChannelName, and also if the two names are equal or either one is
// makeChannelName(key) or makeChannelName(key + 16), a name made from either
// half of the key, which would give that half away to anyone who sees it.
// It wipes its own copies of the key before it returns. The code it returns
// holds the key, so it is the caller's to wipe() once shown.
std::string makePairingCode(const uint8_t* key, const std::string& commands, const std::string& status);

}  // namespace rw
