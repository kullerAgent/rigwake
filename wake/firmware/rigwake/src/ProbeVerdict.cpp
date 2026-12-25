#include "ProbeVerdict.h"

namespace rw {

Verdict decideVerdict(const ProbeFacts& facts, bool pingFlag) {
  Verdict verdict;
  if (!facts.wifiUp || !facts.macKnown || facts.failed) return verdict;  // unknown
  if (!facts.found) {
    verdict.pc = PcState::kOff;
    return verdict;
  }
  if (facts.pingAnswered) {
    verdict.pc = PcState::kOn;
    if (!pingFlag) verdict.flag = PingFlagChange::kSet;
    return verdict;
  }
  if (facts.portAnswered) {
    // On, but ping went unanswered: the ping rule is gone, so silence no
    // longer proves sleep.
    verdict.pc = PcState::kOn;
    if (pingFlag) verdict.flag = PingFlagChange::kClear;
    return verdict;
  }
  verdict.pc = pingFlag ? PcState::kAsleep : PcState::kUnknown;
  return verdict;
}

}  // namespace rw
