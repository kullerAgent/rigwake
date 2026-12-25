#include "CommandGate.h"

#include <string>

namespace rw {

const char* gateResultName(GateResult result) {
  switch (result) {
    case GateResult::kAccept: return "accept";
    case GateResult::kBadSignature: return "bad_signature";
    case GateResult::kNoClock: return "no_clock";
    case GateResult::kStale: return "stale";
    case GateResult::kBeforeSync: return "before_sync";
    case GateResult::kReplay: return "replay";
  }
  return "?";
}

int64_t notBeforeMark(int64_t firstSync, bool hasSavedMaxT, int64_t savedMaxT) {
  if (!hasSavedMaxT || savedMaxT < firstSync) return firstSync;
  // Here savedMaxT >= firstSync >= 0, so neither line below can overflow.
  if (savedMaxT - firstSync > kSavedAheadLimitSeconds) return firstSync;
  return savedMaxT + 1;
}

GateResult CommandGate::check(const Command& command, const GateClock& clock) {
  const std::string text = Signer::commandText(command.kind, command.t, command.nonce);
  if (!signer_.verifyHex(text, command.signature)) return GateResult::kBadSignature;
  if (!clock.synced) return GateResult::kNoClock;
  // No overflow: CommandParser only passes t > 0, and a synced clock is >= 0.
  const int64_t age = clock.now - command.t;
  if (age > kWindowSeconds || age < -kWindowSeconds) return GateResult::kStale;
  if (command.t < clock.notBefore) return GateResult::kBeforeSync;
  if (nonces_.contains(command.nonce)) return GateResult::kReplay;
  nonces_.remember(command.nonce);
  return GateResult::kAccept;
}

}  // namespace rw
