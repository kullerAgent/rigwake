#include "Types.h"

namespace rw {

const char* commandName(CommandKind kind) {
  switch (kind) {
    case CommandKind::kStatus: return "status";
    case CommandKind::kOn: return "on";
    case CommandKind::kOff: return "off";
  }
  return "?";
}

const char* pcName(PcState pc) {
  switch (pc) {
    case PcState::kUnknown: return "unknown";
    case PcState::kOn: return "on";
    case PcState::kAsleep: return "asleep";
    case PcState::kOff: return "off";
  }
  return "?";
}

const char* phaseName(Phase phase) {
  switch (phase) {
    case Phase::kIdle: return "idle";
    case Phase::kStarting: return "starting";
    case Phase::kStopping: return "stopping";
    case Phase::kFailed: return "failed";
  }
  return "?";
}

const char* reasonName(Reason reason) {
  switch (reason) {
    case Reason::kNone: return "";
    case Reason::kAlreadyOn: return "already_on";
    case Reason::kCantCheck: return "cant_check";
    case Reason::kNoClock: return "no_clock";
    case Reason::kBusy: return "busy";
    case Reason::kCooldown: return "cooldown";
    case Reason::kDidntStart: return "didnt_start";
    case Reason::kStillOn: return "still_on";
    case Reason::kLimit: return "limit";
  }
  return "?";
}

}  // namespace rw
