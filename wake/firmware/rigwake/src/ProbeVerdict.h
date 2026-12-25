#pragma once

#include <cstdint>

#include "Types.h"

namespace rw {

// The raw facts one probe of the PC collected (spec "Checking the PC").
struct ProbeFacts {
  bool wifiUp = false;        // the box is on Wi-Fi
  bool macKnown = false;      // a PC MAC is set
  bool failed = false;        // the probe couldn't run, e.g. an lwIP call failed
  bool found = false;         // an address answered ARP with the PC's MAC
  bool pingAnswered = false;  // the found address answered ping
  bool portAnswered = false;  // the found address accepted a TCP connect on port 8045
};

enum class PingFlagChange : uint8_t { kKeep, kSet, kClear };

struct Verdict {
  PcState pc = PcState::kUnknown;
  PingFlagChange flag = PingFlagChange::kKeep;
};

// Turns probe facts into a verdict. `pingFlag` is the saved "PC has answered
// ping" flag: a found but silent PC is Asleep only once ping has been proved to
// work. The returned change is kSet or kClear only when the flag must change.
Verdict decideVerdict(const ProbeFacts& facts, bool pingFlag);

}  // namespace rw
