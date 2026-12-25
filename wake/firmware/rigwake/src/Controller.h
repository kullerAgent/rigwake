#pragma once

#include <cstdint>

#include "Budget.h"
#include "Types.h"

namespace rw {

enum class ProbeKind : uint8_t {
  kQuick,  // last-seen IP, then at most one sweep: status replies and check windows
  kFull,   // last-seen IP, then up to two sweeps: right before every press
};

// Time as the Controller sees it. Two rules for callers:
// - Every call gets a fresh Now, taken at the time of the call, never one kept
//   from earlier in the loop pass.
// - unixTime must be synced before any command reaches the Controller.
//   CommandGate guarantees this. With the default 0, a Turn on would save
//   lastPress = 0.
struct Now {
  uint32_t ms = 0;   // monotonic milliseconds (millis()); wraps after ~49 days
  int64_t unixTime = 0;  // Unix seconds; valid once the clock has synced
};

// What the Controller asks the rest of the box to do.
class ControllerPort {
 public:
  virtual ~ControllerPort() = default;

  // Starts one PC probe. Its verdict must come back later through
  // Controller::onProbeResult with the same id, never from inside this call.
  virtual void startProbe(uint32_t id, ProbeKind kind) = 0;

  // Saves the Turn on press time in NVS. Called just before the press, which
  // happens only if this returns true. It must return false on any NVS write
  // or commit error.
  virtual bool saveLastPress(int64_t unixTime) = 0;

  // Starts a relay press of `ms` milliseconds. False if the relay couldn't start.
  virtual bool press(uint32_t ms) = 0;

  // Publishes a signed status. The Controller has already applied the Budget.
  virtual void publish(PcState pc, Phase ph, Reason r) = 0;
};

// The wake box's state machine (spec "Controller rules"). It is pure: commands,
// probe results and time come in; probes, presses and publishes go out through
// the port. The `failed` phase is only ever published, in the message that ends
// a check window; right after it the phase is `idle` again.
//
// Two rules about the Turn on press:
// - It happens only after its time is saved. If saveLastPress fails, the box
//   publishes `busy` and doesn't press, so no press can escape the cooldown.
// - The 240 s cooldown after it is kept by Unix time, which survives restarts,
//   and within a boot by the millisecond clock too, so an SNTP step forward or
//   back can't shorten it.
// - The cooldown ends early once a probe sees the PC on: it only guards a PC
//   that may still be starting.
class Controller {
 public:
  static constexpr uint32_t kPressMs = 300;
  static constexpr uint32_t kHoldMs = 5000;
  static constexpr uint32_t kReleaseGuardMs = 10000;
  static constexpr int64_t kCooldownSeconds = 240;
  static constexpr uint32_t kCooldownMs = static_cast<uint32_t>(kCooldownSeconds * 1000);
  static constexpr int64_t kFutureToleranceSeconds = 60;
  static constexpr uint32_t kStatusWindowMs = 60000;
  static constexpr uint32_t kStatusIntervalMs = 10000;
  static constexpr uint32_t kStartWindowMs = 120000;
  static constexpr uint32_t kStartIntervalMs = 10000;
  static constexpr uint32_t kStopWindowMs = 30000;  // after the hold ends
  static constexpr uint32_t kStopIntervalMs = 5000;
  static constexpr uint32_t kPendingTimeoutMs = 20000;
  static constexpr uint32_t kProbeLostMs = 30000;

  Controller(ControllerPort& port, Budget& budget) : port_(port), budget_(budget) {}
  Controller(const Controller&) = delete;
  Controller& operator=(const Controller&) = delete;

  // The last Turn on press time saved in NVS. Call at boot, if there is one.
  void setLastPress(int64_t unixTime);

  // A command that CommandGate accepted, so the clock is synced.
  void onCommand(CommandKind kind, const Now& now);

  // A correctly signed command that arrived before the first clock sync.
  void onNoClock();

  // A probe's verdict. Results for any probe but the running one are ignored.
  void onProbeResult(uint32_t id, PcState pc, const Now& now);

  // A relay press the Controller didn't ask for (the USB `click`).
  void notePress(uint32_t ms, const Now& now);

  // Call on every main-loop pass: timeouts, window ends and scheduled probes.
  void tick(const Now& now);

  PcState verdict() const { return verdict_; }
  Phase phase() const { return phase_; }
  bool probing() const { return probing_; }

 private:
  static bool reached(uint32_t now, uint32_t since, uint32_t delay) {
    // Every timer here is under 5 minutes, so an elapsed time at or over 2^31
    // can only mean `now` stepped back a little: that reads as "not yet".
    const uint32_t elapsed = now - since;
    return elapsed < 0x80000000u && elapsed >= delay;
  }

  void expire(const Now& now);
  bool relayBusy(const Now& now) const;
  bool inCooldown(const Now& now) const;
  uint32_t probeInterval() const;
  void startProbe(ProbeKind kind, bool forPending, const Now& now);
  void maybeStartProbe(const Now& now);
  bool decidePress(const Now& now);
  bool checkWindowEnd(const Now& now);
  bool publishAction(PcState pc, Phase ph, Reason r, const Now& now);
  bool publishStatus(const Now& now);
  void record(PcState pc);

  ControllerPort& port_;
  Budget& budget_;

  PcState verdict_ = PcState::kUnknown;
  Phase phase_ = Phase::kIdle;
  uint32_t windowStartMs_ = 0;  // kStarting: the press; kStopping: the hold

  bool pressed_ = false;  // a press started less than its length + 10 s ago
  uint32_t pressStartMs_ = 0;
  uint32_t pressMs_ = 0;

  bool hasLastPress_ = false;
  int64_t lastPressUnix_ = 0;
  // A Turn on press in this boot whose cooldown hasn't passed by the ms clock.
  // Cleared once it has, because reached() would read a gap of 2^31 ms or more
  // as "not yet".
  bool pressedThisBoot_ = false;
  uint32_t lastPressMs_ = 0;

  bool pending_ = false;  // a Turn on waits for its full probe
  uint32_t pendingSinceMs_ = 0;
  bool wantFull_ = false;

  bool probing_ = false;
  uint32_t probeId_ = 0;
  uint32_t probeStartMs_ = 0;
  bool probeForPending_ = false;
  bool probeStale_ = false;  // started before a force-off hold ended, so it can't confirm Off
  bool probeInStatusWindow_ = false;  // started while the status window was open
  bool wantQuickNow_ = false;
  uint32_t nextProbeBaseMs_ = 0;
  uint32_t nextProbeDelayMs_ = 0;

  bool statusWindow_ = false;
  uint32_t statusWindowStartMs_ = 0;
  bool replyDue_ = false;  // a `status` waits for the next probe result

  bool hasPublished_ = false;
  PcState publishedPc_ = PcState::kUnknown;
  Phase publishedPhase_ = Phase::kIdle;
};

}  // namespace rw
