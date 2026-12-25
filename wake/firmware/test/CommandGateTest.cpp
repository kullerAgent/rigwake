#include <cstdint>
#include <limits>
#include <string>

#include "CommandGate.h"
#include "Sha256.h"
#include "TestKeys.h"
#include "TinyTest.h"

using rw::CommandGate;
using rw::GateClock;
using rw::GateResult;

namespace {

constexpr int64_t kNow = 1731530000;
constexpr int64_t kFirstSync = kNow - 3600;

// A signer with key A, plus a gate over it.
struct Rig {
  rw::Signer signer{&rwtest::hmacSha256};
  rw::NonceCache nonces;
  CommandGate gate{signer, nonces};
  GateClock clock;

  Rig() {
    rwtest::setKeyHex(signer, rwtest::kKeyAHex);
    clock.synced = true;
    clock.now = kNow;
    clock.notBefore = kFirstSync;
  }

  rw::Command command(rw::CommandKind kind, int64_t t, const std::string& nonce) const {
    rw::Command c;
    c.kind = kind;
    c.t = t;
    c.nonce = nonce;
    c.signature = signer.signHex(rw::Signer::commandText(kind, t, nonce));
    return c;
  }
};

}  // namespace

TEST(gate_accepts_a_fresh_signed_command) {
  Rig rig;
  CHECK(rig.gate.check(rig.command(rw::CommandKind::kOn, kNow, "0011223344556677"), rig.clock) == GateResult::kAccept);
  CHECK(rig.nonces.contains("0011223344556677"));
}

TEST(gate_rejects_a_replay) {
  Rig rig;
  const rw::Command c = rig.command(rw::CommandKind::kOn, kNow, "0011223344556677");
  CHECK(rig.gate.check(c, rig.clock) == GateResult::kAccept);
  CHECK(rig.gate.check(c, rig.clock) == GateResult::kReplay);
}

TEST(gate_rejects_a_bad_signature) {
  Rig rig;
  rw::Command c = rig.command(rw::CommandKind::kOn, kNow, "0011223344556677");
  c.kind = rw::CommandKind::kOff;  // signed as "on"
  CHECK(rig.gate.check(c, rig.clock) == GateResult::kBadSignature);
  CHECK(!rig.nonces.contains("0011223344556677"));
}

TEST(gate_checks_the_signature_before_the_clock) {
  Rig rig;
  rw::Command c = rig.command(rw::CommandKind::kOn, kNow, "0011223344556677");
  c.signature = std::string(64, '0');
  rig.clock.synced = false;
  CHECK(rig.gate.check(c, rig.clock) == GateResult::kBadSignature);
}

TEST(gate_rejects_everything_before_the_clock_syncs) {
  Rig rig;
  rig.clock.synced = false;
  CHECK(rig.gate.check(rig.command(rw::CommandKind::kStatus, kNow, "0011223344556677"), rig.clock) ==
        GateResult::kNoClock);
}

TEST(gate_allows_60_seconds_either_way) {
  Rig rig;
  CHECK(rig.gate.check(rig.command(rw::CommandKind::kStatus, kNow - 60, "0000000000000001"), rig.clock) ==
        GateResult::kAccept);
  CHECK(rig.gate.check(rig.command(rw::CommandKind::kStatus, kNow + 60, "0000000000000002"), rig.clock) ==
        GateResult::kAccept);
  CHECK(rig.gate.check(rig.command(rw::CommandKind::kStatus, kNow - 61, "0000000000000003"), rig.clock) ==
        GateResult::kStale);
  CHECK(rig.gate.check(rig.command(rw::CommandKind::kStatus, kNow + 61, "0000000000000004"), rig.clock) ==
        GateResult::kStale);
}

TEST(gate_rejects_commands_from_before_the_mark) {
  Rig rig;
  rig.clock.notBefore = kNow - 10;
  CHECK(rig.gate.check(rig.command(rw::CommandKind::kOn, kNow - 11, "0000000000000001"), rig.clock) ==
        GateResult::kBeforeSync);
  CHECK(rig.gate.check(rig.command(rw::CommandKind::kOn, kNow - 10, "0000000000000002"), rig.clock) ==
        GateResult::kAccept);
}

TEST(gate_rejects_a_command_from_a_phone_ahead_redelivered_after_a_restart) {
  // Before the restart the box accepted t = kNow + 50 (the phone's clock ran
  // ahead) and saved it. After the restart the clock syncs at kNow + 10, and
  // ntfy delivers the same message again: still inside the 60 s window, and
  // after the first sync, but not after the saved t.
  Rig rig;
  rig.clock.now = kNow + 20;
  rig.clock.notBefore = rw::notBeforeMark(kNow + 10, true, kNow + 50);
  CHECK(rig.gate.check(rig.command(rw::CommandKind::kOn, kNow + 50, "0011223344556677"), rig.clock) ==
        GateResult::kBeforeSync);
  CHECK(rig.gate.check(rig.command(rw::CommandKind::kOn, kNow + 51, "8899aabbccddeeff"), rig.clock) ==
        GateResult::kAccept);
}

TEST(gate_rejected_commands_do_not_use_up_the_nonce) {
  Rig rig;
  CHECK(rig.gate.check(rig.command(rw::CommandKind::kOn, kNow - 100, "0011223344556677"), rig.clock) ==
        GateResult::kStale);
  CHECK(rig.gate.check(rig.command(rw::CommandKind::kOn, kFirstSync - 1, "0011223344556677"),
                       GateClock{true, kFirstSync + 30, kFirstSync}) == GateResult::kBeforeSync);
  CHECK(rig.gate.check(rig.command(rw::CommandKind::kOn, kNow, "0011223344556677"),
                       GateClock{false, 0, 0}) == GateResult::kNoClock);
  CHECK_EQ(rig.nonces.size(), 0);
  CHECK(rig.gate.check(rig.command(rw::CommandKind::kOn, kNow, "0011223344556677"), rig.clock) ==
        GateResult::kAccept);
}

TEST(gate_a_late_replay_is_stale) {
  Rig rig;
  const rw::Command c = rig.command(rw::CommandKind::kOn, kNow, "0011223344556677");
  CHECK(rig.gate.check(c, rig.clock) == GateResult::kAccept);
  rig.clock.now = kNow + 61;
  CHECK(rig.gate.check(c, rig.clock) == GateResult::kStale);
}

TEST(gate_without_a_key_accepts_nothing) {
  Rig rig;
  const rw::Command c = rig.command(rw::CommandKind::kOn, kNow, "0011223344556677");
  rig.signer.clearKey();
  CHECK(rig.gate.check(c, rig.clock) == GateResult::kBadSignature);
}

TEST(gate_without_a_key_refuses_a_zero_key_tag) {
  rw::Command c;
  c.kind = rw::CommandKind::kOn;
  c.t = kNow;
  c.nonce = "0011223344556677";
  // A keyless Signer holds an all-zero key, so this tag is the one it would match.
  c.signature = rwtest::zeroKeyTagHex(rw::Signer::commandText(c.kind, c.t, c.nonce));

  rw::Signer keyless{&rwtest::hmacSha256};
  rw::NonceCache nonces;
  CommandGate gate{keyless, nonces};
  CHECK(gate.check(c, GateClock{true, kNow, kFirstSync}) == GateResult::kBadSignature);
  CHECK(!nonces.contains(c.nonce));

  Rig cleared;
  cleared.signer.clearKey();
  CHECK(cleared.gate.check(c, cleared.clock) == GateResult::kBadSignature);
  CHECK(!cleared.nonces.contains(c.nonce));
}

TEST(gate_result_names) {
  CHECK_EQ(std::string(rw::gateResultName(GateResult::kAccept)), "accept");
  CHECK_EQ(std::string(rw::gateResultName(GateResult::kBadSignature)), "bad_signature");
  CHECK_EQ(std::string(rw::gateResultName(GateResult::kNoClock)), "no_clock");
  CHECK_EQ(std::string(rw::gateResultName(GateResult::kStale)), "stale");
  CHECK_EQ(std::string(rw::gateResultName(GateResult::kBeforeSync)), "before_sync");
  CHECK_EQ(std::string(rw::gateResultName(GateResult::kReplay)), "replay");
}

TEST(not_before_is_the_first_sync_without_a_saved_time) {
  CHECK_EQ(rw::notBeforeMark(kNow, false, 0), kNow);
  CHECK_EQ(rw::notBeforeMark(kNow, false, kNow + 50), kNow);  // no saved time: the value is ignored
}

TEST(not_before_is_one_after_a_saved_time_past_the_first_sync) {
  CHECK_EQ(rw::notBeforeMark(kNow, true, kNow - 100), kNow);
  CHECK_EQ(rw::notBeforeMark(kNow, true, kNow - 1), kNow);
  CHECK_EQ(rw::notBeforeMark(kNow, true, kNow), kNow + 1);
  CHECK_EQ(rw::notBeforeMark(kNow, true, kNow + 50), kNow + 51);
  CHECK_EQ(rw::notBeforeMark(kNow, true, kNow + rw::kSavedAheadLimitSeconds), kNow + rw::kSavedAheadLimitSeconds + 1);
}

TEST(not_before_ignores_a_saved_time_too_far_ahead) {
  CHECK_EQ(rw::notBeforeMark(kNow, true, kNow + rw::kSavedAheadLimitSeconds + 1), kNow);
  CHECK_EQ(rw::notBeforeMark(kNow, true, std::numeric_limits<int64_t>::max()), kNow);
  CHECK_EQ(rw::notBeforeMark(kNow, true, std::numeric_limits<int64_t>::min()), kNow);
  CHECK_EQ(rw::notBeforeMark(0, true, std::numeric_limits<int64_t>::max()), 0);
}
