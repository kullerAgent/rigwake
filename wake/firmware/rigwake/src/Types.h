#pragma once

#include <cstddef>
#include <cstdint>

namespace rw {

// Sizes in the RigWake protocol (spec "Protocol").
constexpr size_t kKeyBytes = 32;
constexpr size_t kHmacBytes = 32;  // an HMAC-SHA256 tag (not a network MAC address)
constexpr size_t kNonceBytes = 8;
constexpr size_t kNonceHexChars = 2 * kNonceBytes;
constexpr size_t kSignatureHexChars = 2 * kHmacBytes;

// The command in a message from the app: "c".
enum class CommandKind : uint8_t { kStatus, kOn, kOff };

// What the box believes about the PC: "pc".
enum class PcState : uint8_t { kUnknown, kOn, kAsleep, kOff };

// What the box is doing: "ph".
enum class Phase : uint8_t { kIdle, kStarting, kStopping, kFailed };

// Why the box answered the way it did: "r". kNone is the empty string.
enum class Reason : uint8_t {
  kNone,
  kAlreadyOn,
  kCantCheck,
  kNoClock,
  kBusy,
  kCooldown,
  kDidntStart,
  kStillOn,
  kLimit,
};

// The names used on the wire, in signed strings, JSON and logs.
const char* commandName(CommandKind kind);
const char* pcName(PcState pc);
const char* phaseName(Phase phase);
const char* reasonName(Reason reason);

}  // namespace rw
