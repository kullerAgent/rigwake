#include <cstdint>
#include <string>
#include <vector>

#include "Budget.h"
#include "Controller.h"
#include "TinyTest.h"

using rw::Budget;
using rw::CommandKind;
using rw::Controller;
using rw::Now;
using rw::Phase;
using rw::PcState;
using rw::ProbeKind;
using rw::PublishKind;
using rw::Reason;

namespace {

// Records what the Controller asks for. Publishes are kept as "pc/phase/reason".
class FakePort : public rw::ControllerPort {
 public:
  struct Probe {
    uint32_t id;
    ProbeKind kind;
  };

  void startProbe(uint32_t id, ProbeKind kind) override { probes.push_back(Probe{id, kind}); }

  // Every attempt is recorded; saveWorks = false makes it report a failed save.
  bool saveLastPress(int64_t unixTime) override {
    saved.push_back(unixTime);
    order += "save ";
    return saveWorks;
  }

  bool press(uint32_t ms) override {
    presses.push_back(ms);
    order += "press ";
    return pressWorks;
  }

  void publish(PcState pc, Phase ph, Reason r) override {
    published.push_back(std::string(rw::pcName(pc)) + "/" + rw::phaseName(ph) + "/" + rw::reasonName(r));
  }

  std::vector<Probe> probes;
  std::vector<int64_t> saved;
  std::vector<uint32_t> presses;
  std::vector<std::string> published;
  std::string order;
  bool saveWorks = true;
  bool pressWorks = true;
};

// A Controller with a fake port and a fake clock that starts at 1000 ms.
struct Rig {
  FakePort port;
  Budget budget;
  Controller controller{port, budget};
  Now now;
  uint32_t carryMs = 0;

  Rig() {
    now.ms = 1000;
    now.unixTime = 1731530000;
  }

  void command(CommandKind kind) { controller.onCommand(kind, now); }

  // Moves the clock on and runs one main-loop tick.
  void advance(uint32_t ms) {
    now.ms += ms;
    carryMs += ms;
    now.unixTime += carryMs / 1000;
    carryMs %= 1000;
    controller.tick(now);
  }

  // Answers the most recent probe.
  void answer(PcState pc) {
    CHECK(!port.probes.empty());
    if (!port.probes.empty()) controller.onProbeResult(port.probes.back().id, pc, now);
  }

  size_t probes() const { return port.probes.size(); }
  size_t published() const { return port.published.size(); }
  std::string last() const { return port.published.empty() ? "(none)" : port.published.back(); }
};

// Presses a sleeping PC at 1000 ms, then runs to 181000 ms, 180 s after the
// press, answering every probe "asleep". The start window fails at 121000 ms,
// so the phase is idle again and only the cooldown is left.
void pressThenWait180s(Rig& rig) {
  rig.command(CommandKind::kOn);
  rig.answer(PcState::kAsleep);  // press at 1000 ms
  for (int i = 0; i < 18; ++i) {
    rig.advance(10000);
    if (rig.controller.probing()) rig.answer(PcState::kAsleep);
  }
  CHECK_EQ(rig.port.presses.size(), 1);
  CHECK_EQ(rig.last(), "asleep/failed/didnt_start");
  CHECK(rig.controller.phase() == Phase::kIdle);
}

}  // namespace

// --- status ---

TEST(controller_status_probes_and_replies) {
  Rig rig;
  rig.command(CommandKind::kStatus);
  CHECK_EQ(rig.probes(), 1);
  if (rig.probes() >= 1) CHECK(rig.port.probes[0].kind == ProbeKind::kQuick);
  rig.answer(PcState::kAsleep);
  CHECK_EQ(rig.published(), 1);
  CHECK_EQ(rig.last(), "asleep/idle/");
}

TEST(controller_status_window_publishes_changes_only) {
  Rig rig;
  rig.command(CommandKind::kStatus);
  rig.answer(PcState::kAsleep);
  rig.advance(9999);
  CHECK_EQ(rig.probes(), 1);
  rig.advance(1);  // 10 s after the last probe ended
  CHECK_EQ(rig.probes(), 2);
  rig.answer(PcState::kAsleep);
  CHECK_EQ(rig.published(), 1);  // unchanged
  rig.advance(10000);
  rig.answer(PcState::kOff);
  CHECK_EQ(rig.published(), 2);
  CHECK_EQ(rig.last(), "off/idle/");
}

TEST(controller_status_window_ends_after_60s) {
  Rig rig;
  rig.command(CommandKind::kStatus);  // window from 1000 ms
  rig.answer(PcState::kOff);
  for (int i = 0; i < 5; ++i) {
    rig.advance(10000);
    rig.answer(PcState::kOff);
  }
  CHECK_EQ(rig.probes(), 6);
  rig.advance(10000);  // 61000 ms, exactly 60 s in: the window is over
  CHECK_EQ(rig.probes(), 6);
  CHECK(!rig.controller.probing());

  Rig justInside;
  justInside.command(CommandKind::kStatus);  // window from 1000 ms
  justInside.advance(9999);
  justInside.answer(PcState::kOff);  // next probe due at 20999 ms
  for (int i = 0; i < 4; ++i) {
    justInside.advance(10000);
    justInside.answer(PcState::kOff);
  }
  CHECK_EQ(justInside.probes(), 5);
  justInside.advance(10000);  // 60999 ms, 1 ms before the end: still probes
  CHECK_EQ(justInside.probes(), 6);
}

TEST(controller_new_status_restarts_the_window) {
  Rig rig;
  rig.command(CommandKind::kStatus);
  rig.answer(PcState::kOff);
  rig.advance(50000);
  rig.answer(PcState::kOff);
  rig.command(CommandKind::kStatus);  // at 51000 ms
  CHECK_EQ(rig.probes(), 3);
  rig.answer(PcState::kOff);
  CHECK_EQ(rig.published(), 2);  // every status gets a reply
  rig.advance(10000);             // 61000 ms: the first window would have ended
  CHECK_EQ(rig.probes(), 4);
}

TEST(controller_status_while_probing_uses_that_probe) {
  Rig rig;
  rig.command(CommandKind::kStatus);
  rig.command(CommandKind::kStatus);
  CHECK_EQ(rig.probes(), 1);
  rig.answer(PcState::kOn);
  CHECK_EQ(rig.published(), 1);
  CHECK_EQ(rig.last(), "on/idle/");
}

TEST(controller_probe_interval_counts_from_the_end_of_a_probe) {
  Rig rig;
  rig.command(CommandKind::kStatus);
  rig.advance(3000);
  rig.answer(PcState::kOff);  // ends at 4000 ms
  rig.advance(9999);
  CHECK_EQ(rig.probes(), 1);
  rig.advance(1);
  CHECK_EQ(rig.probes(), 2);
}

TEST(controller_status_budget_used_up_sends_limit_once) {
  Rig rig;
  for (int i = 0; i < Budget::kStatusMax; ++i) rig.budget.tryUse(PublishKind::kStatus, rig.now.unixTime);
  rig.command(CommandKind::kStatus);
  CHECK_EQ(rig.probes(), 0);
  CHECK_EQ(rig.last(), "unknown/idle/limit");
  rig.command(CommandKind::kStatus);
  CHECK_EQ(rig.published(), 1);
  CHECK_EQ(rig.probes(), 0);
}

TEST(controller_status_during_start_shows_starting) {
  Rig rig;
  rig.command(CommandKind::kOn);
  rig.answer(PcState::kOff);
  rig.advance(2000);
  rig.command(CommandKind::kStatus);
  CHECK_EQ(rig.probes(), 2);
  rig.answer(PcState::kOff);
  CHECK_EQ(rig.published(), 2);
  CHECK_EQ(rig.last(), "off/starting/");
}

TEST(controller_status_while_probing_adds_no_probe) {
  Rig rig;
  rig.command(CommandKind::kStatus);
  rig.command(CommandKind::kStatus);
  rig.answer(PcState::kOn);
  CHECK_EQ(rig.probes(), 1);  // nothing new right after the shared probe
  rig.command(CommandKind::kOn);  // a full probe
  rig.command(CommandKind::kStatus);
  rig.answer(PcState::kOff);  // presses, and answers the status
  CHECK_EQ(rig.probes(), 2);
  CHECK_EQ(rig.port.presses.size(), 1);
}

TEST(controller_status_window_reports_a_change_its_last_probe_saw) {
  Rig rig;
  rig.command(CommandKind::kStatus);  // window 1000-61000 ms
  rig.advance(8000);
  rig.answer(PcState::kOff);  // 9000 ms
  rig.advance(10000);
  rig.advance(8000);
  rig.answer(PcState::kOff);  // 27000 ms
  rig.advance(10000);
  rig.advance(8000);
  rig.answer(PcState::kOff);  // 45000 ms
  rig.advance(10000);         // 55000 ms: a probe starts inside the window
  CHECK_EQ(rig.probes(), 4);
  rig.advance(7000);  // 62000 ms: the window has closed, the probe still runs
  rig.answer(PcState::kOn);
  CHECK_EQ(rig.published(), 2);
  CHECK_EQ(rig.last(), "on/idle/");
  rig.advance(10000);
  CHECK_EQ(rig.probes(), 4);  // the window stays closed
}

// --- on ---

TEST(controller_on_presses_an_off_pc) {
  Rig rig;
  rig.command(CommandKind::kOn);
  CHECK_EQ(rig.probes(), 1);
  if (rig.probes() >= 1) CHECK(rig.port.probes[0].kind == ProbeKind::kFull);
  CHECK_EQ(rig.published(), 0);
  rig.answer(PcState::kOff);
  CHECK_EQ(rig.port.order, "save press ");
  CHECK_EQ(rig.port.saved.size(), 1);
  if (!rig.port.saved.empty()) CHECK_EQ(rig.port.saved[0], rig.now.unixTime);
  CHECK_EQ(rig.port.presses.size(), 1);
  if (!rig.port.presses.empty()) CHECK_EQ(rig.port.presses[0], Controller::kPressMs);
  CHECK_EQ(rig.last(), "off/starting/");
  CHECK(rig.controller.phase() == Phase::kStarting);
}

TEST(controller_on_presses_an_asleep_pc) {
  Rig rig;
  rig.command(CommandKind::kOn);
  rig.answer(PcState::kAsleep);
  CHECK_EQ(rig.port.presses.size(), 1);
  CHECK_EQ(rig.last(), "asleep/starting/");
}

TEST(controller_on_refuses_when_already_on) {
  Rig rig;
  rig.command(CommandKind::kOn);
  rig.answer(PcState::kOn);
  CHECK_EQ(rig.port.presses.size(), 0);
  CHECK_EQ(rig.last(), "on/idle/already_on");
  CHECK(rig.controller.phase() == Phase::kIdle);
}

TEST(controller_on_refuses_when_it_cant_check) {
  Rig rig;
  rig.command(CommandKind::kOn);
  rig.answer(PcState::kUnknown);
  CHECK_EQ(rig.port.presses.size(), 0);
  CHECK_EQ(rig.last(), "unknown/idle/cant_check");
}

TEST(controller_second_on_while_pending_is_busy) {
  Rig rig;
  rig.command(CommandKind::kOn);
  rig.advance(2000);
  rig.command(CommandKind::kOn);
  CHECK_EQ(rig.last(), "unknown/idle/busy");
  CHECK_EQ(rig.probes(), 1);
  rig.answer(PcState::kOff);
  CHECK_EQ(rig.port.presses.size(), 1);
}

TEST(controller_on_while_a_quick_probe_runs_waits_for_it) {
  Rig rig;
  rig.command(CommandKind::kStatus);
  rig.command(CommandKind::kOn);
  CHECK_EQ(rig.probes(), 1);
  rig.answer(PcState::kAsleep);  // answers the status
  CHECK_EQ(rig.last(), "asleep/idle/");
  CHECK_EQ(rig.probes(), 2);
  if (rig.probes() >= 2) CHECK(rig.port.probes[1].kind == ProbeKind::kFull);
  rig.answer(PcState::kAsleep);
  CHECK_EQ(rig.port.presses.size(), 1);
  CHECK_EQ(rig.last(), "asleep/starting/");
}

TEST(controller_on_in_cooldown) {
  Rig rig;
  rig.controller.setLastPress(rig.now.unixTime - 100);
  rig.command(CommandKind::kOn);
  CHECK_EQ(rig.probes(), 0);
  CHECK_EQ(rig.last(), "unknown/idle/cooldown");
}

TEST(controller_cooldown_ends_after_240s) {
  Rig rig;
  rig.controller.setLastPress(rig.now.unixTime - 240);
  rig.command(CommandKind::kOn);
  CHECK_EQ(rig.probes(), 1);
  CHECK_EQ(rig.published(), 0);
}

TEST(controller_cooldown_ignores_a_time_far_in_the_future) {
  Rig tooFar;
  tooFar.controller.setLastPress(tooFar.now.unixTime + 61);
  tooFar.command(CommandKind::kOn);
  CHECK_EQ(tooFar.probes(), 1);
  Rig closeEnough;
  closeEnough.controller.setLastPress(closeEnough.now.unixTime + 60);
  closeEnough.command(CommandKind::kOn);
  CHECK_EQ(closeEnough.last(), "unknown/idle/cooldown");
}

TEST(controller_second_press_waits_for_the_cooldown_while_the_pc_isnt_seen_on) {
  Rig rig;
  pressThenWait180s(rig);  // every probe said asleep
  rig.command(CommandKind::kOn);
  CHECK_EQ(rig.last(), "asleep/idle/cooldown");
  CHECK_EQ(rig.port.presses.size(), 1);
}

TEST(controller_seeing_the_pc_on_ends_the_cooldown) {
  // Turn on wakes the PC, the owner puts it back to sleep a minute later, and
  // Turn on works again: the start the cooldown guards is over.
  Rig rig;
  rig.command(CommandKind::kOn);
  rig.answer(PcState::kAsleep);  // press at 1000 ms
  rig.advance(10000);
  rig.answer(PcState::kOn);
  CHECK_EQ(rig.last(), "on/idle/");
  rig.advance(50000);  // 60 s after the press
  rig.command(CommandKind::kOn);
  CHECK_EQ(rig.probes(), 3);  // a full probe, not a cooldown reply
  CHECK_EQ(rig.last(), "on/idle/");
  rig.answer(PcState::kAsleep);
  CHECK_EQ(rig.port.presses.size(), 2);
  CHECK_EQ(rig.last(), "asleep/starting/");
}

TEST(controller_seeing_the_pc_on_ends_a_cooldown_saved_before_a_restart) {
  Rig rig;
  rig.controller.setLastPress(rig.now.unixTime - 100);
  rig.command(CommandKind::kOn);
  CHECK_EQ(rig.last(), "unknown/idle/cooldown");
  rig.command(CommandKind::kStatus);
  rig.answer(PcState::kOn);
  rig.command(CommandKind::kOn);
  CHECK_EQ(rig.probes(), 2);
  rig.answer(PcState::kOff);
  CHECK_EQ(rig.port.presses.size(), 1);
  CHECK_EQ(rig.last(), "off/starting/");
}

TEST(controller_press_dropped_when_cooldown_began_while_probing) {
  Rig rig;
  rig.command(CommandKind::kOn);
  rig.controller.setLastPress(rig.now.unixTime);
  rig.answer(PcState::kOff);
  CHECK_EQ(rig.port.presses.size(), 0);
  CHECK_EQ(rig.last(), "off/idle/cooldown");
}

TEST(controller_pending_on_times_out) {
  Rig rig;
  rig.command(CommandKind::kStatus);
  rig.answer(PcState::kAsleep);  // a known verdict, so `unknown` below is the timeout's
  rig.command(CommandKind::kOn);
  rig.advance(19999);
  CHECK_EQ(rig.published(), 1);
  rig.advance(1);
  CHECK_EQ(rig.published(), 2);
  CHECK_EQ(rig.last(), "unknown/idle/cant_check");
  rig.answer(PcState::kOff);  // too late: no press
  CHECK_EQ(rig.port.presses.size(), 0);
}

TEST(controller_press_failure_reports_busy) {
  Rig rig;
  rig.port.pressWorks = false;
  rig.command(CommandKind::kOn);
  rig.answer(PcState::kOff);
  CHECK_EQ(rig.last(), "off/idle/busy");
  CHECK(rig.controller.phase() == Phase::kIdle);
  CHECK_EQ(rig.port.saved.size(), 1);  // the cooldown stays, to be safe
}

TEST(controller_on_doesnt_press_unless_the_press_time_is_saved) {
  Rig rig;
  rig.port.saveWorks = false;
  rig.command(CommandKind::kOn);
  rig.answer(PcState::kOff);
  CHECK_EQ(rig.port.order, "save ");  // and no press
  CHECK_EQ(rig.port.presses.size(), 0);
  CHECK_EQ(rig.published(), 1);
  CHECK_EQ(rig.last(), "off/idle/busy");
  CHECK(rig.controller.phase() == Phase::kIdle);
  rig.advance(10000);
  CHECK_EQ(rig.probes(), 1);  // no check window started

  // Nothing was pressed, so there is no cooldown: a Turn on with a working
  // save presses as usual.
  rig.port.saveWorks = true;
  rig.command(CommandKind::kOn);
  CHECK_EQ(rig.probes(), 2);
  rig.answer(PcState::kOff);
  CHECK_EQ(rig.port.order, "save save press ");
  CHECK_EQ(rig.port.presses.size(), 1);
  CHECK_EQ(rig.last(), "off/starting/");
  CHECK(rig.controller.phase() == Phase::kStarting);
}

TEST(controller_start_window_confirms_on) {
  Rig rig;
  rig.command(CommandKind::kOn);
  rig.answer(PcState::kOff);  // press at 1000 ms
  rig.advance(9999);
  CHECK_EQ(rig.probes(), 1);
  rig.advance(1);
  CHECK_EQ(rig.probes(), 2);
  if (rig.probes() >= 2) CHECK(rig.port.probes[1].kind == ProbeKind::kQuick);
  rig.answer(PcState::kOff);
  CHECK_EQ(rig.published(), 1);  // nothing new while it boots
  rig.advance(10000);
  rig.answer(PcState::kOn);
  CHECK_EQ(rig.last(), "on/idle/");
  CHECK(rig.controller.phase() == Phase::kIdle);
  rig.advance(10000);
  CHECK_EQ(rig.probes(), 3);  // the window is over
}

TEST(controller_start_window_fails_after_120s) {
  Rig rig;
  rig.command(CommandKind::kOn);
  rig.answer(PcState::kOff);  // press at 1000 ms
  for (int i = 0; i < 11; ++i) {
    rig.advance(10000);
    CHECK(rig.controller.probing());
    rig.answer(PcState::kOff);
  }
  rig.advance(9999);  // 120999 ms: still starting
  CHECK(rig.controller.phase() == Phase::kStarting);
  CHECK_EQ(rig.last(), "off/starting/");
  rig.advance(1);  // 121000 ms: 120 s after the press
  CHECK(!rig.controller.probing());
  CHECK_EQ(rig.last(), "off/failed/didnt_start");
  CHECK(rig.controller.phase() == Phase::kIdle);
  CHECK_EQ(rig.port.presses.size(), 1);
}

TEST(controller_start_window_waits_for_the_running_probe) {
  Rig rig;
  rig.command(CommandKind::kOn);
  rig.answer(PcState::kOff);  // press at 1000 ms; the window ends at 121000 ms
  for (int i = 0; i < 10; ++i) {
    rig.advance(10000);
    rig.answer(PcState::kOff);
  }
  rig.advance(10000);  // 111000 ms: a probe starts and keeps running
  CHECK(rig.controller.probing());
  rig.advance(10000);  // 121000 ms: the window is over, but the probe runs
  CHECK_EQ(rig.last(), "off/starting/");
  CHECK(rig.controller.phase() == Phase::kStarting);
  rig.advance(4000);
  rig.answer(PcState::kOn);  // 125000 ms: its result still counts
  CHECK_EQ(rig.last(), "on/idle/");
  CHECK(rig.controller.phase() == Phase::kIdle);
}

TEST(controller_on_while_starting_is_cooldown_even_after_a_clock_step_back) {
  Rig rig;
  rig.command(CommandKind::kOn);
  rig.answer(PcState::kOff);  // press at 1000 ms
  rig.advance(15000);         // the relay is free again; the PC still boots
  rig.answer(PcState::kOff);
  rig.now.unixTime -= 120;  // a clock re-sync steps back 2 minutes
  rig.command(CommandKind::kOn);
  CHECK_EQ(rig.last(), "off/starting/cooldown");
  CHECK_EQ(rig.probes(), 2);  // no full probe
  CHECK_EQ(rig.port.presses.size(), 1);
}

TEST(controller_future_last_press_counts_again_once_the_clock_is_back) {
  Rig rig;
  rig.command(CommandKind::kOn);
  rig.answer(PcState::kOff);  // press at 1000 ms
  CHECK_EQ(rig.port.saved.size(), 1);
  const int64_t pressedAt = rig.port.saved.empty() ? 0 : rig.port.saved[0];
  rig.advance(15000);  // the relay is free again; the PC still boots
  rig.answer(PcState::kOff);
  rig.now.unixTime -= 120;  // a clock re-sync steps back 2 minutes
  rig.command(CommandKind::kOn);
  CHECK_EQ(rig.last(), "off/starting/cooldown");  // starting still blocks it
  CHECK_EQ(rig.port.presses.size(), 1);
  // (In this boot the ms clock keeps the cooldown whatever Unix time says:
  // controller_cooldown_survives_a_clock_step_back.)

  // After a reboot only the saved press time is left, and it looks 105 s
  // ahead: ignored for now. The PC isn't seen on, which would end it anyway.
  Rig rebooted;
  rebooted.now.unixTime = rig.now.unixTime;
  rebooted.controller.setLastPress(pressedAt);
  rebooted.command(CommandKind::kOn);
  CHECK_EQ(rebooted.probes(), 1);
  rebooted.answer(PcState::kUnknown);
  CHECK_EQ(rebooted.last(), "unknown/idle/cant_check");
  rebooted.now.unixTime = pressedAt + 100;  // the clock is corrected
  rebooted.command(CommandKind::kOn);
  CHECK_EQ(rebooted.last(), "unknown/idle/cooldown");  // the real press counts again
  CHECK_EQ(rebooted.probes(), 1);
  CHECK_EQ(rebooted.port.presses.size(), 0);
}

TEST(controller_cooldown_survives_a_clock_step_forward) {
  Rig rig;
  pressThenWait180s(rig);
  const size_t probesBefore = rig.probes();
  rig.now.unixTime += 233;  // an SNTP step: by Unix time the press is 413 s old
  rig.command(CommandKind::kOn);
  CHECK_EQ(rig.last(), "asleep/idle/cooldown");
  CHECK_EQ(rig.probes(), probesBefore);  // no full probe
  CHECK_EQ(rig.port.presses.size(), 1);
}

TEST(controller_cooldown_survives_a_clock_step_back) {
  Rig rig;
  pressThenWait180s(rig);
  const size_t probesBefore = rig.probes();
  // An SNTP step back of 300 s: the press now looks 120 s in the future, so
  // the Unix-time rule ignores it for now.
  rig.now.unixTime -= 300;
  rig.command(CommandKind::kOn);
  CHECK_EQ(rig.last(), "asleep/idle/cooldown");
  CHECK_EQ(rig.probes(), probesBefore);
  CHECK_EQ(rig.port.presses.size(), 1);
}

TEST(controller_cooldown_ends_after_240000_ms) {
  Rig rig;
  pressThenWait180s(rig);
  rig.advance(59999);  // 239999 ms after the press
  rig.command(CommandKind::kOn);
  CHECK_EQ(rig.last(), "asleep/idle/cooldown");
  const size_t probesBefore = rig.probes();
  rig.advance(1);  // 240000 ms after the press; Unix time agrees
  rig.command(CommandKind::kOn);
  CHECK_EQ(rig.probes(), probesBefore + 1);
  rig.answer(PcState::kAsleep);
  CHECK_EQ(rig.port.presses.size(), 2);
  CHECK_EQ(rig.last(), "asleep/starting/");
}

TEST(controller_cooldown_by_ms_is_forgotten_once_over) {
  // reached() reads a gap of 2^31 ms or more as "not yet", so a press must not
  // stay remembered after its cooldown, or it would come back ~24.8 days later.
  Rig rig;
  pressThenWait180s(rig);
  rig.advance(60000);        // 240 s after the press: the cooldown is over
  rig.advance(0x80000000u);  // 2^31 ms later, with no command in between
  const size_t probesBefore = rig.probes();
  rig.command(CommandKind::kOn);
  CHECK_EQ(rig.probes(), probesBefore + 1);
  rig.answer(PcState::kAsleep);
  CHECK_EQ(rig.port.presses.size(), 2);
}

TEST(controller_usb_click_while_pending_drops_the_press) {
  Rig rig;
  rig.command(CommandKind::kOn);  // full probe running
  rig.advance(1000);
  rig.controller.notePress(Controller::kPressMs, rig.now);  // a USB click
  rig.advance(1000);
  rig.answer(PcState::kOff);
  CHECK_EQ(rig.port.presses.size(), 0);
  CHECK_EQ(rig.last(), "off/idle/busy");
}

TEST(controller_old_full_probe_cant_serve_a_new_on) {
  Rig rig;
  rig.command(CommandKind::kOn);  // full probe 1
  rig.advance(20000);             // the Turn on times out; probe 1 still runs
  CHECK_EQ(rig.last(), "unknown/idle/cant_check");
  rig.command(CommandKind::kOn);  // a new Turn on waits for probe 1 to end
  CHECK_EQ(rig.probes(), 1);
  rig.answer(PcState::kOff);  // probe 1 ends: it isn't this Turn on's probe
  CHECK_EQ(rig.port.presses.size(), 0);
  CHECK_EQ(rig.probes(), 2);
  if (rig.probes() >= 2) CHECK(rig.port.probes[1].kind == ProbeKind::kFull);
  rig.answer(PcState::kOff);
  CHECK_EQ(rig.port.presses.size(), 1);
}

TEST(controller_late_full_probe_result_without_a_tick_doesnt_press) {
  Rig rig;
  rig.command(CommandKind::kOn);
  rig.now.ms += 20000;  // the result comes 20 s later, before any tick
  rig.now.unixTime += 20;
  rig.answer(PcState::kOff);
  CHECK_EQ(rig.port.presses.size(), 0);
  CHECK_EQ(rig.published(), 1);
  CHECK_EQ(rig.last(), "unknown/idle/cant_check");
}

// --- off ---

TEST(controller_off_holds_and_confirms) {
  Rig rig;
  rig.command(CommandKind::kOff);
  CHECK_EQ(rig.port.presses.size(), 1);
  if (!rig.port.presses.empty()) CHECK_EQ(rig.port.presses[0], Controller::kHoldMs);
  CHECK_EQ(rig.last(), "unknown/stopping/");
  CHECK_EQ(rig.probes(), 0);
  rig.advance(4999);
  CHECK_EQ(rig.probes(), 0);
  rig.advance(1);  // the hold ends
  CHECK_EQ(rig.probes(), 1);
  rig.answer(PcState::kOn);
  rig.advance(5000);
  CHECK_EQ(rig.probes(), 2);
  rig.answer(PcState::kOff);
  CHECK_EQ(rig.last(), "off/idle/");
  CHECK(rig.controller.phase() == Phase::kIdle);
}

TEST(controller_off_fails_after_35s) {
  Rig rig;
  rig.command(CommandKind::kOff);  // hold at 1000 ms
  for (int i = 0; i < 6; ++i) {
    rig.advance(5000);
    CHECK(rig.controller.probing());
    rig.answer(PcState::kOn);
  }
  rig.advance(5000);  // 36000 ms: hold + 30 s
  CHECK(!rig.controller.probing());
  CHECK_EQ(rig.last(), "on/failed/still_on");
  CHECK(rig.controller.phase() == Phase::kIdle);
}

TEST(controller_off_is_busy_while_holding_and_just_after) {
  Rig rig;
  rig.command(CommandKind::kOff);  // hold 1000-6000 ms
  rig.advance(2000);
  rig.command(CommandKind::kOff);
  CHECK_EQ(rig.last(), "unknown/stopping/busy");
  rig.advance(3000);
  rig.answer(PcState::kOff);
  CHECK_EQ(rig.last(), "off/idle/");
  rig.advance(1000);  // released 1 s ago
  rig.command(CommandKind::kOff);
  CHECK_EQ(rig.last(), "off/idle/busy");
  rig.advance(9000);  // released 10 s ago
  rig.command(CommandKind::kOff);
  CHECK_EQ(rig.port.presses.size(), 2);
  CHECK_EQ(rig.last(), "off/stopping/");
}

TEST(controller_on_is_busy_during_a_force_off) {
  Rig rig;
  rig.command(CommandKind::kOff);
  rig.advance(20000);  // the relay is free again, the check window still runs
  rig.answer(PcState::kOn);
  rig.command(CommandKind::kOn);
  CHECK_EQ(rig.last(), "on/stopping/busy");
  CHECK_EQ(rig.port.presses.size(), 1);
}

TEST(controller_off_cancels_a_pending_on) {
  Rig rig;
  rig.command(CommandKind::kOn);  // full probe running
  rig.advance(1000);
  rig.command(CommandKind::kOff);
  rig.answer(PcState::kOff);  // the full probe ends: no press, and it can't confirm Off
  CHECK_EQ(rig.port.presses.size(), 1);
  if (!rig.port.presses.empty()) CHECK_EQ(rig.port.presses[0], Controller::kHoldMs);
  CHECK_EQ(rig.published(), 1);
  CHECK_EQ(rig.last(), "unknown/stopping/");
  CHECK(rig.controller.phase() == Phase::kStopping);
  rig.advance(4999);
  CHECK_EQ(rig.probes(), 1);
  rig.advance(1);  // the hold ends: the next probe can confirm Off
  CHECK_EQ(rig.probes(), 2);
  rig.answer(PcState::kOff);
  CHECK_EQ(rig.last(), "off/idle/");
  rig.advance(15000);  // 22000 ms: past the cancelled Turn on's 20 s timeout
  CHECK_EQ(rig.published(), 2);  // no late cant_check
  CHECK_EQ(rig.port.presses.size(), 1);
}

TEST(controller_status_during_the_hold_cant_confirm_off) {
  Rig rig;
  rig.command(CommandKind::kOff);  // hold 1000-6000 ms
  rig.advance(1000);
  rig.command(CommandKind::kStatus);
  CHECK_EQ(rig.probes(), 1);
  rig.answer(PcState::kOff);
  CHECK_EQ(rig.last(), "off/stopping/");
  CHECK(rig.controller.phase() == Phase::kStopping);
  rig.advance(4000);  // the hold ends
  CHECK_EQ(rig.probes(), 2);
  rig.answer(PcState::kOff);
  CHECK_EQ(rig.last(), "off/idle/");
}

TEST(controller_one_message_when_a_press_also_answers_status) {
  Rig rig;
  rig.command(CommandKind::kOn);  // full probe running
  rig.command(CommandKind::kStatus);
  CHECK_EQ(rig.probes(), 1);
  rig.answer(PcState::kOff);
  CHECK_EQ(rig.published(), 1);
  CHECK_EQ(rig.last(), "off/starting/");
}

TEST(controller_off_ends_a_turn_on_check_window) {
  Rig rig;
  rig.command(CommandKind::kOn);
  rig.answer(PcState::kOff);  // press at 1000 ms
  rig.advance(10000);
  rig.answer(PcState::kOff);
  rig.advance(1000);  // released over 10 s ago
  rig.command(CommandKind::kOff);
  CHECK_EQ(rig.last(), "off/stopping/");
  rig.advance(5000);
  rig.answer(PcState::kOff);
  CHECK_EQ(rig.last(), "off/idle/");
  rig.advance(200000);  // long after the Turn on window would have ended
  CHECK_EQ(rig.last(), "off/idle/");
  CHECK_EQ(rig.port.presses.size(), 2);
}

TEST(controller_off_just_after_a_turn_on_press_is_busy) {
  Rig rig;
  rig.command(CommandKind::kOn);
  rig.answer(PcState::kOff);  // press at 1000 ms
  rig.advance(2000);
  rig.command(CommandKind::kOff);
  CHECK_EQ(rig.last(), "off/starting/busy");
  CHECK_EQ(rig.port.presses.size(), 1);
  CHECK(rig.controller.phase() == Phase::kStarting);
}

TEST(controller_second_off_is_busy_for_the_whole_stop_window) {
  Rig rig;
  rig.command(CommandKind::kOff);  // hold 1000-6000 ms, relay busy until 16000 ms
  for (int i = 0; i < 4; ++i) {
    rig.advance(5000);
    rig.answer(PcState::kOn);
  }
  // 21000 ms: the relay is free, and the stop window runs until 36000 ms.
  CHECK(rig.controller.phase() == Phase::kStopping);
  rig.command(CommandKind::kOff);
  CHECK_EQ(rig.last(), "on/stopping/busy");
  CHECK_EQ(rig.port.presses.size(), 1);
}

TEST(controller_release_guard_is_10s) {
  Rig rig;
  rig.command(CommandKind::kOff);  // hold 1000-6000 ms
  rig.advance(5000);
  rig.answer(PcState::kOff);  // idle at 6000 ms
  rig.advance(9999);          // released 9999 ms ago
  rig.command(CommandKind::kOff);
  CHECK_EQ(rig.last(), "off/idle/busy");
  rig.advance(1);  // released 10000 ms ago
  rig.command(CommandKind::kOff);
  CHECK_EQ(rig.port.presses.size(), 2);
  CHECK_EQ(rig.last(), "off/stopping/");
}

TEST(controller_failed_hold_drops_a_pending_on) {
  // Pins today's behaviour: the force off is refused as busy, and the Turn on
  // it would have cancelled is dropped all the same.
  Rig rig;
  rig.command(CommandKind::kOn);  // full probe running
  rig.port.pressWorks = false;
  rig.command(CommandKind::kOff);
  CHECK_EQ(rig.last(), "unknown/idle/busy");
  CHECK(rig.controller.phase() == Phase::kIdle);
  rig.port.pressWorks = true;
  rig.answer(PcState::kOff);
  CHECK_EQ(rig.port.presses.size(), 1);  // only the hold that failed
  if (!rig.port.presses.empty()) CHECK_EQ(rig.port.presses[0], Controller::kHoldMs);
  CHECK_EQ(rig.published(), 1);
  rig.advance(20000);  // and no late cant_check
  CHECK_EQ(rig.published(), 1);
}

// --- probes, clock and budget ---

TEST(controller_lost_probe_counts_as_unknown) {
  Rig rig;
  rig.command(CommandKind::kStatus);
  rig.advance(29999);
  CHECK(rig.controller.probing());
  CHECK_EQ(rig.published(), 0);
  rig.advance(1);  // 30 s without a result
  CHECK(!rig.controller.probing());
  CHECK_EQ(rig.last(), "unknown/idle/");
  rig.controller.onProbeResult(1, PcState::kOff, rig.now);  // late: ignored
  CHECK_EQ(rig.published(), 1);
  rig.advance(10000);
  CHECK_EQ(rig.probes(), 2);
  rig.controller.onProbeResult(1, PcState::kOn, rig.now);  // an older probe: ignored
  CHECK(rig.controller.probing());
}

TEST(controller_no_clock_goes_once) {
  Rig rig;
  rig.controller.onNoClock();
  rig.controller.onNoClock();
  CHECK_EQ(rig.published(), 1);
  CHECK_EQ(rig.last(), "unknown/idle/no_clock");
}

TEST(controller_usb_click_makes_it_busy) {
  Rig rig;
  rig.controller.notePress(Controller::kPressMs, rig.now);
  rig.command(CommandKind::kOn);
  CHECK_EQ(rig.last(), "unknown/idle/busy");
  rig.advance(10300);
  rig.command(CommandKind::kOn);
  CHECK_EQ(rig.probes(), 1);
}

TEST(controller_acts_when_the_budget_is_used_up) {
  Rig rig;
  for (int i = 0; i < Budget::kTotalMax; ++i) rig.budget.tryUse(PublishKind::kAction, rig.now.unixTime);
  rig.command(CommandKind::kOn);
  rig.answer(PcState::kOff);
  CHECK_EQ(rig.port.presses.size(), 1);
  CHECK_EQ(rig.published(), 0);
}

TEST(controller_survives_millis_wraparound) {
  Rig rig;
  rig.now.ms = 0xFFFFFFFFu - 4999;  // 5 s before millis() wraps
  rig.command(CommandKind::kStatus);
  rig.answer(PcState::kOff);
  rig.advance(9999);
  CHECK_EQ(rig.probes(), 1);
  rig.advance(1);
  CHECK_EQ(rig.probes(), 2);
}

TEST(controller_ms_step_back_doesnt_end_a_stop_window) {
  Rig rig;
  Now later = rig.now;
  later.ms += 5;
  rig.controller.onCommand(CommandKind::kOff, later);  // hold from 1005 ms
  rig.controller.tick(rig.now);                         // a call at 1000 ms: 5 ms back
  CHECK(rig.controller.phase() == Phase::kStopping);
  CHECK_EQ(rig.last(), "unknown/stopping/");
  rig.command(CommandKind::kOff);
  CHECK_EQ(rig.last(), "unknown/stopping/busy");
  CHECK_EQ(rig.port.presses.size(), 1);
}

TEST(controller_ms_step_back_doesnt_time_out_a_pending_on) {
  Rig rig;
  Now later = rig.now;
  later.ms += 5;
  rig.controller.onCommand(CommandKind::kOn, later);  // pending from 1005 ms
  rig.controller.tick(rig.now);                        // 5 ms back
  CHECK(rig.controller.probing());
  CHECK_EQ(rig.published(), 0);
  rig.answer(PcState::kOff);
  CHECK_EQ(rig.port.presses.size(), 1);
}
