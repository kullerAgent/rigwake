#pragma once

#include <cstdint>

#include "CommandParser.h"
#include "NonceCache.h"
#include "Signer.h"

namespace rw {

// The box's clock, as CommandGate needs it.
struct GateClock {
  bool synced = false;
  int64_t now = 0;        // Unix seconds
  int64_t notBefore = 0;  // Unix seconds: the earliest `t` accepted in this boot (see notBeforeMark)
};

enum class GateResult : uint8_t { kAccept, kBadSignature, kNoClock, kStale, kBeforeSync, kReplay };

// "accept", "bad_signature", "no_clock", "stale", "before_sync" or "replay", for logs.
const char* gateResultName(GateResult result);

// The earliest command time the box accepts in this boot. The nonce cache
// doesn't survive a restart, so this mark stops replays across one:
// - `firstSync`: Unix seconds of the first clock sync after this boot;
// - `savedMaxT`: the highest `t` accepted before the restart, kept in NVS. A
//   command from a phone whose clock is ahead can have a `t` later than the
//   next boot's first sync, and ntfy can deliver it again after the restart.
// The mark is the later of `firstSync` and `savedMaxT + 1`. An accepted `t` is
// at most 60 s ahead of a synced clock, so a saved one more than
// kSavedAheadLimitSeconds after `firstSync` can't be real: it is ignored, so a
// corrupt value can't lock out every command. `firstSync` must be >= 0.
constexpr int64_t kSavedAheadLimitSeconds = 120;
int64_t notBeforeMark(int64_t firstSync, bool hasSavedMaxT, int64_t savedMaxT);

// Applies the acceptance rules (spec "Acceptance rules") to a parsed command.
class CommandGate {
 public:
  static constexpr int64_t kWindowSeconds = 60;

  CommandGate(const Signer& signer, NonceCache& nonces) : signer_(signer), nonces_(nonces) {}

  // Checks, in this order: the signature, that the clock is synced, |now - t|
  // <= 60 s, t not before clock.notBefore, and that the nonce is unused. The
  // signature comes first, so a forged message can't make the box answer.
  // Only an accepted command's nonce is remembered.
  GateResult check(const Command& command, const GateClock& clock);

 private:
  const Signer& signer_;
  NonceCache& nonces_;
};

}  // namespace rw
