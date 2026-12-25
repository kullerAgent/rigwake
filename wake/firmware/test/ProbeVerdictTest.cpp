#include "ProbeVerdict.h"
#include "TinyTest.h"

using rw::PcState;
using rw::PingFlagChange;
using rw::ProbeFacts;

namespace {

ProbeFacts reachable() {
  ProbeFacts facts;
  facts.wifiUp = true;
  facts.macKnown = true;
  facts.found = true;
  return facts;
}

}  // namespace

TEST(verdict_unknown_without_wifi) {
  ProbeFacts facts = reachable();
  facts.wifiUp = false;
  facts.pingAnswered = true;
  CHECK(rw::decideVerdict(facts, true).pc == PcState::kUnknown);
  CHECK(rw::decideVerdict(facts, true).flag == PingFlagChange::kKeep);
}

TEST(verdict_unknown_without_a_pc_mac) {
  ProbeFacts facts = reachable();
  facts.macKnown = false;
  CHECK(rw::decideVerdict(facts, true).pc == PcState::kUnknown);
}

TEST(verdict_unknown_when_the_probe_failed) {
  ProbeFacts facts = reachable();
  facts.failed = true;
  CHECK(rw::decideVerdict(facts, true).pc == PcState::kUnknown);
}

TEST(verdict_on_when_ping_answers_and_sets_the_flag) {
  ProbeFacts facts = reachable();
  facts.pingAnswered = true;
  CHECK(rw::decideVerdict(facts, false).pc == PcState::kOn);
  CHECK(rw::decideVerdict(facts, false).flag == PingFlagChange::kSet);
  CHECK(rw::decideVerdict(facts, true).flag == PingFlagChange::kKeep);
}

TEST(verdict_on_when_only_the_port_answers_and_clears_the_flag) {
  ProbeFacts facts = reachable();
  facts.portAnswered = true;
  CHECK(rw::decideVerdict(facts, true).pc == PcState::kOn);
  CHECK(rw::decideVerdict(facts, true).flag == PingFlagChange::kClear);
  CHECK(rw::decideVerdict(facts, false).flag == PingFlagChange::kKeep);
}

TEST(verdict_on_when_both_answer_keeps_a_set_flag) {
  ProbeFacts facts = reachable();
  facts.pingAnswered = true;
  facts.portAnswered = true;
  CHECK(rw::decideVerdict(facts, true).pc == PcState::kOn);
  CHECK(rw::decideVerdict(facts, true).flag == PingFlagChange::kKeep);
}

TEST(verdict_asleep_when_silent_and_ping_proved) {
  CHECK(rw::decideVerdict(reachable(), true).pc == PcState::kAsleep);
  CHECK(rw::decideVerdict(reachable(), true).flag == PingFlagChange::kKeep);
}

TEST(verdict_unknown_when_silent_and_ping_not_proved) {
  CHECK(rw::decideVerdict(reachable(), false).pc == PcState::kUnknown);
}

TEST(verdict_off_when_not_found) {
  ProbeFacts facts = reachable();
  facts.found = false;
  CHECK(rw::decideVerdict(facts, false).pc == PcState::kOff);
  CHECK(rw::decideVerdict(facts, true).pc == PcState::kOff);
  CHECK(rw::decideVerdict(facts, true).flag == PingFlagChange::kKeep);
}
