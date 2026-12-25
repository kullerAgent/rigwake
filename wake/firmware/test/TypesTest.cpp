#include <string>

#include "Types.h"
#include "TinyTest.h"

TEST(types_command_names) {
  CHECK_EQ(std::string(rw::commandName(rw::CommandKind::kStatus)), "status");
  CHECK_EQ(std::string(rw::commandName(rw::CommandKind::kOn)), "on");
  CHECK_EQ(std::string(rw::commandName(rw::CommandKind::kOff)), "off");
}

TEST(types_pc_names) {
  CHECK_EQ(std::string(rw::pcName(rw::PcState::kUnknown)), "unknown");
  CHECK_EQ(std::string(rw::pcName(rw::PcState::kOn)), "on");
  CHECK_EQ(std::string(rw::pcName(rw::PcState::kAsleep)), "asleep");
  CHECK_EQ(std::string(rw::pcName(rw::PcState::kOff)), "off");
}

TEST(types_phase_names) {
  CHECK_EQ(std::string(rw::phaseName(rw::Phase::kIdle)), "idle");
  CHECK_EQ(std::string(rw::phaseName(rw::Phase::kStarting)), "starting");
  CHECK_EQ(std::string(rw::phaseName(rw::Phase::kStopping)), "stopping");
  CHECK_EQ(std::string(rw::phaseName(rw::Phase::kFailed)), "failed");
}

TEST(types_reason_names) {
  CHECK_EQ(std::string(rw::reasonName(rw::Reason::kNone)), "");
  CHECK_EQ(std::string(rw::reasonName(rw::Reason::kAlreadyOn)), "already_on");
  CHECK_EQ(std::string(rw::reasonName(rw::Reason::kCantCheck)), "cant_check");
  CHECK_EQ(std::string(rw::reasonName(rw::Reason::kNoClock)), "no_clock");
  CHECK_EQ(std::string(rw::reasonName(rw::Reason::kBusy)), "busy");
  CHECK_EQ(std::string(rw::reasonName(rw::Reason::kCooldown)), "cooldown");
  CHECK_EQ(std::string(rw::reasonName(rw::Reason::kDidntStart)), "didnt_start");
  CHECK_EQ(std::string(rw::reasonName(rw::Reason::kStillOn)), "still_on");
  CHECK_EQ(std::string(rw::reasonName(rw::Reason::kLimit)), "limit");
}
