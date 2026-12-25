#pragma once

#include <cstdint>
#include <string>

#include "Budget.h"
#include "Clock.h"
#include "CommandGate.h"
#include "ConsoleCommand.h"
#include "Controller.h"
#include "NonceCache.h"
#include "NtfyLink.h"
#include "PcProbe.h"
#include "Presser.h"
#include "Settings.h"
#include "Signer.h"
#include "WifiLink.h"

namespace rw {

// Why the box last started: "poweron", "external", "software", "panic",
// "task_wdt", "brownout", ... For the boot banner and `info`.
const char* resetReasonName();

// The wake box: wires the pure units (Controller, CommandGate, Budget, ...) to
// the platform ones (NVS, Wi-Fi, ntfy, the probe task, the relay), and answers
// the USB console. Everything here runs on the Arduino loop task.
class Box : public ControllerPort {
 public:
  explicit Box(Presser& presser);
  Box(const Box&) = delete;
  Box& operator=(const Box&) = delete;

  void setup();
  void loop();
  void onConsoleLine(const std::string& line);

  // ControllerPort
  void startProbe(uint32_t id, ProbeKind kind) override;
  bool saveLastPress(int64_t unixTime) override;
  bool press(uint32_t ms) override;
  void publish(PcState pc, Phase ph, Reason r) override;

 private:
  static constexpr uint32_t kNtfyStuckMs = 180000;
  static constexpr uint32_t kWifiDownMs = 600000;

  Now now() const;
  void loadSettings();
  void useChannels(const uint8_t* key, const std::string& commands, const std::string& status, bool bench);
  void handleCommands();
  void handleProbeResults();
  void selfHeal();
  void updateLed();
  void restart(const char* why);
  void changedTarget();
  bool queueProbe(uint32_t id, ProbeKind kind);

  void info();
  void setPcMac();
  void setPcIp(bool automatic);
  void wifiSet();
  void pairNew();
  void consoleProbe();

  Presser& presser_;
  Settings settings_;
  Clock clock_;
  WifiLink wifi_;
  NtfyLink ntfy_;
  PcProbe probe_;
  Signer signer_;
  NonceCache nonces_;
  CommandGate gate_;
  Budget budget_;
  Controller controller_;
  ConsoleRequest request_;

  // Pairing, from NVS or the RAM-only bench key.
  bool bench_ = false;
  std::string commandsChannel_;
  std::string statusChannel_;
  bool hasWifi_ = false;

  // The PC.
  bool macSet_ = false;
  uint8_t mac_[6] = {};
  uint32_t fixedIp_ = 0;
  uint32_t lastSeenIp_ = 0;
  bool pingFlag_ = false;
  uint32_t targetGen_ = 0;
  bool consoleProbe_ = false;
  PcState lastVerdict_ = PcState::kUnknown;

  // Replays across a restart (CommandGate's notBefore).
  bool hasBootMaxT_ = false;
  int64_t bootMaxT_ = 0;
  bool hasMaxT_ = false;
  int64_t maxT_ = 0;
  bool hasNotBefore_ = false;
  int64_t notBefore_ = 0;

  bool wifiDown_ = false;
  uint32_t wifiDownSinceMs_ = 0;
};

}  // namespace rw
