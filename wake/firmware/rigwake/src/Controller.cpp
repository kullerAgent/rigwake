#include "Controller.h"

namespace rw {

void Controller::setLastPress(int64_t unixTime) {
  hasLastPress_ = true;
  lastPressUnix_ = unixTime;
}

void Controller::onCommand(CommandKind kind, const Now& now) {
  expire(now);
  switch (kind) {
    case CommandKind::kStatus:
      if (!budget_.canUse(PublishKind::kStatus, now.unixTime)) {
        // Status budget used up: say so once a day, then answer only on and off.
        if (budget_.tryUse(PublishKind::kLimit, now.unixTime)) {
          port_.publish(verdict_, phase_, Reason::kLimit);
          record(verdict_);
        }
        return;
      }
      statusWindow_ = true;
      statusWindowStartMs_ = now.ms;
      replyDue_ = true;
      if (!probing_) wantQuickNow_ = true;  // else the running probe answers
      maybeStartProbe(now);
      return;

    case CommandKind::kOn:
      if (relayBusy(now) || phase_ == Phase::kStopping || pending_) {
        publishAction(verdict_, phase_, Reason::kBusy, now);
        return;
      }
      // A PC that is still starting is in cooldown too, whatever the clocks
      // say. The ms-clock cooldown covers this already; it's a second guard.
      if (inCooldown(now) || phase_ == Phase::kStarting) {
        publishAction(verdict_, phase_, Reason::kCooldown, now);
        return;
      }
      pending_ = true;
      pendingSinceMs_ = now.ms;
      wantFull_ = true;
      maybeStartProbe(now);
      return;

    case CommandKind::kOff:
      // A pending Turn on does not block force off; it is cancelled instead.
      if (relayBusy(now) || phase_ == Phase::kStopping) {
        publishAction(verdict_, phase_, Reason::kBusy, now);
        return;
      }
      pending_ = false;
      wantFull_ = false;
      probeForPending_ = false;
      if (!port_.press(kHoldMs)) {
        publishAction(verdict_, phase_, Reason::kBusy, now);
        return;
      }
      notePress(kHoldMs, now);
      if (probing_) probeStale_ = true;  // it started before the hold
      phase_ = Phase::kStopping;  // also ends a Turn on check window
      windowStartMs_ = now.ms;
      nextProbeBaseMs_ = now.ms;
      nextProbeDelayMs_ = kHoldMs;  // first check when the hold ends
      publishAction(verdict_, phase_, Reason::kNone, now);
      return;
  }
}

void Controller::onNoClock() {
  if (!budget_.tryNoClock()) return;
  // Always unknown/idle: it says only that the box can't take commands yet. It
  // isn't a state report, even if a USB click happens to be running.
  port_.publish(PcState::kUnknown, Phase::kIdle, Reason::kNoClock);
  record(PcState::kUnknown);
}

void Controller::onProbeResult(uint32_t id, PcState pc, const Now& now) {
  if (!probing_ || id != probeId_) return;
  expire(now);
  probing_ = false;
  verdict_ = pc;
  // A PC seen on has finished starting, so the cooldown has done its job. Every
  // probe starts after the press it would follow, so this On is a fresh one.
  // The saved press time stays in NVS: after a restart it counts again until
  // the PC is seen on, which errs on the safe side.
  if (pc == PcState::kOn) {
    pressedThisBoot_ = false;
    hasLastPress_ = false;
  }
  nextProbeBaseMs_ = now.ms;
  nextProbeDelayMs_ = probeInterval();
  const bool forPending = probeForPending_;
  probeForPending_ = false;
  const bool fresh = !probeStale_;
  probeStale_ = false;
  // A probe that started in the status window reports a change even if the
  // window closed while it ran.
  const bool inStatusWindow = probeInStatusWindow_;
  probeInStatusWindow_ = false;

  bool sent = false;
  if (forPending && pending_) {
    pending_ = false;
    sent = decidePress(now);
  }
  if (phase_ == Phase::kStarting && pc == PcState::kOn) {
    phase_ = Phase::kIdle;
    sent = publishAction(pc, phase_, Reason::kNone, now) || sent;
  } else if (phase_ == Phase::kStopping && pc == PcState::kOff && fresh) {
    phase_ = Phase::kIdle;
    sent = publishAction(pc, phase_, Reason::kNone, now) || sent;
  }
  sent = checkWindowEnd(now) || sent;
  if (phase_ == Phase::kStopping && !reached(now.ms, windowStartMs_, kHoldMs)) {
    // A probe that started before a force off: check again when the hold ends.
    nextProbeBaseMs_ = windowStartMs_;
    nextProbeDelayMs_ = kHoldMs;
  }

  if (replyDue_) {
    replyDue_ = false;
    if (!sent) publishStatus(now);  // a message just sent already answers it
  } else if (inStatusWindow && (!hasPublished_ || publishedPc_ != verdict_ || publishedPhase_ != phase_)) {
    publishStatus(now);
  }
  maybeStartProbe(now);
}

void Controller::notePress(uint32_t ms, const Now& now) {
  pressed_ = true;
  pressStartMs_ = now.ms;
  pressMs_ = ms;
}

void Controller::tick(const Now& now) {
  if (probing_ && reached(now.ms, probeStartMs_, kProbeLostMs)) {
    onProbeResult(probeId_, PcState::kUnknown, now);  // a lost probe means "can't check"
  }
  expire(now);
  if (!probing_) checkWindowEnd(now);
  maybeStartProbe(now);
}

void Controller::expire(const Now& now) {
  if (pressed_ && reached(now.ms, pressStartMs_, pressMs_ + kReleaseGuardMs)) pressed_ = false;
  if (pressedThisBoot_ && reached(now.ms, lastPressMs_, kCooldownMs)) pressedThisBoot_ = false;
  if (statusWindow_ && reached(now.ms, statusWindowStartMs_, kStatusWindowMs)) statusWindow_ = false;
  if (pending_ && reached(now.ms, pendingSinceMs_, kPendingTimeoutMs)) {
    // No probe result in time: fail safe, without a press.
    pending_ = false;
    wantFull_ = false;
    probeForPending_ = false;
    publishAction(PcState::kUnknown, phase_, Reason::kCantCheck, now);
  }
}

bool Controller::relayBusy(const Now& now) const {
  return pressed_ && !reached(now.ms, pressStartMs_, pressMs_ + kReleaseGuardMs);
}

bool Controller::inCooldown(const Now& now) const {
  // Within a boot the ms clock keeps the cooldown, whatever an SNTP step does
  // to Unix time.
  if (pressedThisBoot_ && !reached(now.ms, lastPressMs_, kCooldownMs)) return true;
  if (!hasLastPress_) return false;
  // Ignored only while it stays that far ahead, never dropped: after a clock
  // step back, a real press counts again once the clock is corrected.
  if (lastPressUnix_ > now.unixTime + kFutureToleranceSeconds) return false;
  // Written so that no value of lastPressUnix_, even a corrupt one, can overflow.
  return lastPressUnix_ > now.unixTime - kCooldownSeconds;
}

uint32_t Controller::probeInterval() const {
  if (phase_ == Phase::kStopping) return kStopIntervalMs;
  if (phase_ == Phase::kStarting) return kStartIntervalMs;
  return kStatusIntervalMs;
}

void Controller::startProbe(ProbeKind kind, bool forPending, const Now& now) {
  ++probeId_;
  probing_ = true;
  probeStartMs_ = now.ms;
  probeForPending_ = forPending;
  probeInStatusWindow_ = statusWindow_;
  // A probe that starts during a force-off hold can't speak for after it.
  probeStale_ = phase_ == Phase::kStopping && !reached(now.ms, windowStartMs_, kHoldMs);
  port_.startProbe(probeId_, kind);
}

void Controller::maybeStartProbe(const Now& now) {
  if (probing_) return;
  if (wantFull_) {
    wantFull_ = false;
    startProbe(ProbeKind::kFull, true, now);
    return;
  }
  if (wantQuickNow_) {
    wantQuickNow_ = false;
    startProbe(ProbeKind::kQuick, false, now);
    return;
  }
  const bool window = statusWindow_ || phase_ == Phase::kStarting || phase_ == Phase::kStopping;
  if (window && reached(now.ms, nextProbeBaseMs_, nextProbeDelayMs_)) {
    startProbe(ProbeKind::kQuick, false, now);
  }
}

bool Controller::decidePress(const Now& now) {
  // Busy and cooldown are checked again: things may have changed while probing.
  if (inCooldown(now)) return publishAction(verdict_, phase_, Reason::kCooldown, now);
  if (relayBusy(now) || phase_ == Phase::kStopping) return publishAction(verdict_, phase_, Reason::kBusy, now);
  if (verdict_ == PcState::kOn) return publishAction(verdict_, phase_, Reason::kAlreadyOn, now);
  if (verdict_ == PcState::kUnknown) return publishAction(verdict_, phase_, Reason::kCantCheck, now);

  // Asleep or Off. Save the cooldown first: if the box dies mid-press, it
  // still won't press again within the cooldown. No save, no press.
  if (!port_.saveLastPress(now.unixTime)) return publishAction(verdict_, phase_, Reason::kBusy, now);
  setLastPress(now.unixTime);
  pressedThisBoot_ = true;
  lastPressMs_ = now.ms;
  if (!port_.press(kPressMs)) return publishAction(verdict_, phase_, Reason::kBusy, now);
  notePress(kPressMs, now);
  phase_ = Phase::kStarting;
  windowStartMs_ = now.ms;
  nextProbeBaseMs_ = now.ms;
  nextProbeDelayMs_ = kStartIntervalMs;
  return publishAction(verdict_, phase_, Reason::kNone, now);
}

bool Controller::checkWindowEnd(const Now& now) {
  if (probing_) return false;  // let the running probe finish first
  if (phase_ == Phase::kStarting && reached(now.ms, windowStartMs_, kStartWindowMs)) {
    phase_ = Phase::kIdle;
    return publishAction(verdict_, Phase::kFailed, Reason::kDidntStart, now);
  }
  if (phase_ == Phase::kStopping && reached(now.ms, windowStartMs_, kHoldMs + kStopWindowMs)) {
    phase_ = Phase::kIdle;
    return publishAction(verdict_, Phase::kFailed, Reason::kStillOn, now);
  }
  return false;
}

bool Controller::publishAction(PcState pc, Phase ph, Reason r, const Now& now) {
  if (!budget_.tryUse(PublishKind::kAction, now.unixTime)) return false;
  port_.publish(pc, ph, r);
  record(pc);
  return true;
}

bool Controller::publishStatus(const Now& now) {
  if (budget_.tryUse(PublishKind::kStatus, now.unixTime)) {
    port_.publish(verdict_, phase_, Reason::kNone);
    record(verdict_);
    return true;
  }
  if (budget_.tryUse(PublishKind::kLimit, now.unixTime)) {
    port_.publish(verdict_, phase_, Reason::kLimit);
    record(verdict_);
    return true;
  }
  return false;
}

void Controller::record(PcState pc) {
  // The phase recorded is the current one, so a `failed` message isn't followed
  // by a status-window "change" to idle.
  hasPublished_ = true;
  publishedPc_ = pc;
  publishedPhase_ = phase_;
}

}  // namespace rw
