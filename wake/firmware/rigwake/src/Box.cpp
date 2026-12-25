#include "Box.h"

#include <Arduino.h>
#include <esp_random.h>
#include <esp_system.h>

#include <cstring>

#include "HmacMbedtls.h"
#include "Log.h"
#include "PairingCode.h"
#include "Pins.h"
#include "ProbePlan.h"
#include "ProbeVerdict.h"
#include "SelfTest.h"
#include "StatusMessage.h"
#include "Text.h"
#include "Version.h"

namespace rw {
namespace {

// True once more than `limitMs` has passed since `sinceMs`. A `sinceMs` a
// moment ahead (another task read millis() just after us) counts as no time
// at all, not as a wrap-around to about 49 days.
bool elapsedOver(uint32_t nowMs, uint32_t sinceMs, uint32_t limitMs) {
  const uint32_t elapsed = nowMs - sinceMs;
  return elapsed < 0x80000000u && elapsed > limitMs;
}

}  // namespace

const char* resetReasonName() {
  switch (esp_reset_reason()) {
    case ESP_RST_POWERON: return "poweron";
    case ESP_RST_EXT: return "external";
    case ESP_RST_SW: return "software";
    case ESP_RST_PANIC: return "panic";
    case ESP_RST_INT_WDT: return "int_wdt";
    case ESP_RST_TASK_WDT: return "task_wdt";
    case ESP_RST_WDT: return "wdt";
    case ESP_RST_DEEPSLEEP: return "deepsleep";
    case ESP_RST_BROWNOUT: return "brownout";
    case ESP_RST_SDIO: return "sdio";
    default: return "other";
  }
}

Box::Box(Presser& presser)
    : presser_(presser), signer_(hmacMbedtls), gate_(signer_, nonces_), controller_(*this, budget_) {}

Now Box::now() const {
  Now n;
  n.ms = millis();
  n.unixTime = clock_.synced() ? clock_.now() : 0;
  return n;
}

void Box::setup() {
  pinMode(kLedPin, OUTPUT);
  if (!settings_.begin()) logLine("settings: NVS did not open");
  clock_.begin();
  loadSettings();
  if (!ntfy_.begin()) logLine("ntfy task did not start");
  if (!probe_.begin()) logLine("probe task did not start");
  if (signer_.hasKey()) ntfy_.setChannels(commandsChannel_, statusChannel_);
}

void Box::loadSettings() {
  std::string ssid;
  std::string password;
  hasWifi_ = settings_.loadWifi(ssid, password);
  wifi_.begin(ssid, password);
  wipe(password);

  macSet_ = settings_.loadPcMac(mac_);
  fixedIp_ = settings_.loadPcIp();
  lastSeenIp_ = settings_.loadLastIp();
  pingFlag_ = settings_.loadPingFlag();

  uint8_t key[kKeyBytes];
  std::string commands;
  std::string status;
  if (settings_.loadPairing(key, commands, status)) useChannels(key, commands, status, false);
  wipeBytes(key, sizeof(key));

  int64_t lastPress = 0;
  if (settings_.loadLastPress(lastPress)) controller_.setLastPress(lastPress);
  hasBootMaxT_ = settings_.loadMaxT(bootMaxT_);
  hasMaxT_ = hasBootMaxT_;
  maxT_ = bootMaxT_;
}

void Box::useChannels(const uint8_t* key, const std::string& commands, const std::string& status, bool bench) {
  signer_.setKey(key);
  commandsChannel_ = commands;
  statusChannel_ = status;
  bench_ = bench;
}

void Box::loop() {
  if (presser_.backstop()) logLine("relay backstop forced the relay off");
  handleCommands();
  handleProbeResults();
  controller_.tick(now());
  selfHeal();
  updateLed();
}

// --- Commands from the phone -------------------------------------------------

void Box::handleCommands() {
  std::string text;
  while (ntfy_.takeCommand(text)) {
    Command command;
    const ParseError error = parseCommand(text, command);
    if (error != ParseError::kNone) {
      logLine("command rejected %s", parseErrorName(error));
      continue;
    }
    GateClock clock;
    clock.synced = clock_.synced();
    clock.now = clock_.now();
    if (clock.synced && !hasNotBefore_) {
      // Fixed once per boot, from the time saved before it (CommandGate.h).
      notBefore_ = notBeforeMark(clock_.firstSync(), hasBootMaxT_, bootMaxT_);
      hasNotBefore_ = true;
    }
    clock.notBefore = notBefore_;
    const GateResult result = gate_.check(command, clock);
    if (result == GateResult::kNoClock) {
      logLine("command %s before the clock synced", commandName(command.kind));
      controller_.onNoClock();
      continue;
    }
    if (result != GateResult::kAccept) {
      logLine("command rejected %s", gateResultName(result));
      continue;
    }
    if (!hasMaxT_ || command.t > maxT_) {
      maxT_ = command.t;
      hasMaxT_ = true;
      if (!settings_.saveMaxT(maxT_)) logLine("settings: saving the command time failed");
    }
    logLine("command %s accepted", commandName(command.kind));
    controller_.onCommand(command.kind, now());
  }
}

// --- The PC probe ------------------------------------------------------------

void Box::startProbe(uint32_t id, ProbeKind kind) {
  // On failure the Controller's own probe timeout ends the wait.
  if (!queueProbe(id, kind)) logLine("probe queue full");
}

bool Box::queueProbe(uint32_t id, ProbeKind kind) {
  ProbeRequest request;
  request.id = id;
  request.kind = kind;
  request.targetGen = targetGen_;
  request.macSet = macSet_;
  std::memcpy(request.mac, mac_, sizeof(mac_));
  request.fixedIp = fixedIp_;
  request.lastSeenIp = lastSeenIp_;
  return probe_.start(request);
}

void Box::handleProbeResults() {
  ProbeResult result;
  while (probe_.takeResult(result)) {
    const bool current = result.targetGen == targetGen_;
    if (!current) result.facts.failed = true;  // about a PC that has since been changed
    const Verdict verdict = decideVerdict(result.facts, pingFlag_);
    if (verdict.flag != PingFlagChange::kKeep) {
      pingFlag_ = verdict.flag == PingFlagChange::kSet;
      if (!settings_.savePingFlag(pingFlag_)) logLine("settings: saving the ping flag failed");
    }
    if (current && result.facts.found && fixedIp_ == 0 && result.foundIp != lastSeenIp_) {
      lastSeenIp_ = result.foundIp;
      if (!settings_.saveLastIp(lastSeenIp_)) logLine("settings: saving the last IP failed");
    }
    lastVerdict_ = verdict.pc;
    const ProbeFacts& f = result.facts;
    char facts[112];
    snprintf(facts, sizeof(facts), "wifi=%d mac=%d found=%d ping=%d port=%d failed=%d sweeps=%u ms=%lu verdict=%s",
             f.wifiUp, f.macKnown, f.found, f.pingAnswered, f.portAnswered, f.failed, static_cast<unsigned>(result.sweeps),
             static_cast<unsigned long>(result.ms), pcName(verdict.pc));
    if (result.id == 0) {
      consoleProbe_ = false;
      reply("probe %s", facts);
    } else {
      logLine("probe id=%lu %s", static_cast<unsigned long>(result.id), facts);
      controller_.onProbeResult(result.id, verdict.pc, now());
    }
  }
}

// --- ControllerPort ----------------------------------------------------------

bool Box::saveLastPress(int64_t unixTime) {
  const bool ok = settings_.saveLastPress(unixTime);
  if (!ok) logLine("settings: saving the press time failed, no press");
  return ok;
}

bool Box::press(uint32_t ms) {
  const bool ok = presser_.press(ms);
  logLine("relay %s %lu ms", ok ? "pressed" : "busy", static_cast<unsigned long>(ms));
  return ok;
}

void Box::publish(PcState pc, Phase ph, Reason r) {
  uint8_t random[kNonceBytes];
  esp_fill_random(random, sizeof(random));
  const std::string nonce = toHex(random, sizeof(random));
  // Before the first sync only no_clock goes out; the app accepts it with any t.
  const int64_t t = clock_.synced() ? clock_.now() : static_cast<int64_t>(millis() / 1000);
  const std::string body = buildStatus(signer_, pc, ph, r, t, nonce);
  if (body.empty()) {
    logLine("publish %s %s %s not signed, dropped", pcName(pc), phaseName(ph), reasonName(r));
    return;
  }
  if (!ntfy_.publish(body)) {
    logLine("publish %s %s %s dropped, queue full", pcName(pc), phaseName(ph), reasonName(r));
    return;
  }
  logLine("publish %s %s %s", pcName(pc), phaseName(ph), reasonName(r));
}

// --- Keeping the box alive ---------------------------------------------------

void Box::selfHeal() {
  // The heartbeat before millis(): the ntfy task may beat in between.
  const uint32_t beat = ntfy_.heartbeatMs();
  const uint32_t ms = millis();
  if (hasWifi_ && !wifi_.connected()) {
    if (!wifiDown_) {
      wifiDown_ = true;
      wifiDownSinceMs_ = ms;
    }
  } else {
    wifiDown_ = false;
  }
  // Never restart with the relay on: a software restart keeps the pin's level.
  if (presser_.active()) return;
  if (beat != 0 && elapsedOver(ms, beat, kNtfyStuckMs)) restart("ntfy task stuck");
  if (wifiDown_ && elapsedOver(ms, wifiDownSinceMs_, kWifiDownMs)) restart("wifi down for 10 minutes");
}

void Box::restart(const char* why) {
  logLine("restarting: %s", why);
  Serial.flush();
  ESP.restart();
}

void Box::updateLed() {
  const uint32_t ms = millis();
  bool on = true;  // steady: ready
  if (!hasWifi_ || !signer_.hasKey()) {
    on = (ms / 100) % 2 == 0;  // fast: not set up
  } else if (ntfy_.state() != NtfyState::kUp) {
    on = (ms / 500) % 2 == 0;  // slow: connecting
  }
  digitalWrite(kLedPin, on ? HIGH : LOW);
}

// --- USB console -------------------------------------------------------------

void Box::onConsoleLine(const std::string& line) {
  parseConsoleLine(line, request_);
  switch (request_.kind) {
    case ConsoleKind::kEmpty:
      break;
    case ConsoleKind::kUnknown:
      reply("unknown command");  // never echo what was received
      break;
    case ConsoleKind::kInfo:
      info();
      break;
    case ConsoleKind::kSelfTest: {
      const SelfTestResult result = runSelfTest(hmacMbedtls);
      if (result.ok()) {
        reply("selftest pass %u/%u", static_cast<unsigned>(result.passed), static_cast<unsigned>(result.total));
      } else {
        reply("selftest fail %s %u/%u", result.firstFailure == nullptr ? "?" : result.firstFailure,
              static_cast<unsigned>(result.passed), static_cast<unsigned>(result.total));
      }
      break;
    }
    case ConsoleKind::kProbe:
      consoleProbe();
      break;
    case ConsoleKind::kClick:
      if (presser_.press(Presser::kPressMs)) {
        controller_.notePress(Presser::kPressMs, now());
        reply("click ok");
      } else {
        reply("click busy");
      }
      break;
    case ConsoleKind::kPanicCheck:
      // Desk test, owner present: hold, then crash. The panic hook must end the hold.
      if (!presser_.press(Presser::kHoldMs)) {
        reply("paniccheck busy");
        break;
      }
      reply("paniccheck holding");
      Serial.flush();
      delay(1000);
      abort();
    case ConsoleKind::kSetPcMac:
      setPcMac();
      break;
    case ConsoleKind::kSetPcIp:
      setPcIp(false);
      break;
    case ConsoleKind::kSetPcIpAuto:
      setPcIp(true);
      break;
    case ConsoleKind::kWifiScan:
      // A scan blocks this loop for seconds, and with it the relay backstop.
      if (presser_.active()) {
        reply("wifi error busy");
        break;
      }
      wifi_.scan();
      break;
    case ConsoleKind::kWifiSet:
      wifiSet();
      break;
    case ConsoleKind::kPairNew:
      pairNew();
      break;
    case ConsoleKind::kPingFlagClear:
      pingFlag_ = false;
      reply(settings_.savePingFlag(false) ? "pingflag ok" : "pingflag error save_failed");
      break;
    case ConsoleKind::kBench:
      if (!request_.ok()) {
        reply("bench error %s", request_.error);
        break;
      }
      useChannels(request_.key, request_.commands, request_.status, true);
      ntfy_.setChannels(commandsChannel_, statusChannel_);
      reply("bench ok");
      break;
  }
  request_.clear();
}

void Box::info() {
  reply("version %s", kVersion);
  reply("uptime_ms %lu", static_cast<unsigned long>(millis()));
  reply("reset_reason %s", resetReasonName());
  reply("relay %s", presser_.active() ? "on" : "off");
  reply("wifi %s rssi=%d", wifi_.connected() ? "up" : (hasWifi_ ? "down" : "not_set"), wifi_.rssi());
  reply("clock %s", clock_.synced() ? "synced" : "not_synced");
  reply("ntfy %s publish_failures=%lu", ntfyStateName(ntfy_.state()),
        static_cast<unsigned long>(ntfy_.publishFailures()));
  if (signer_.hasKey()) {
    // Only the first 6 characters of each channel name.
    reply("pairing %s commands=%.6s status=%.6s", bench_ ? "bench" : "paired", commandsChannel_.c_str(),
          statusChannel_.c_str());
  } else {
    reply("pairing none");
  }
  reply("pc_mac %s", macSet_ ? "set" : "not_set");
  reply("pc_ip %s", fixedIp_ != 0 ? "fixed" : "auto");
  reply("ping_flag %s", pingFlag_ ? "set" : "not_set");
  reply("verdict %s phase %s", pcName(lastVerdict_), phaseName(controller_.phase()));
  reply("budget status=%d total=%d", budget_.statusUsed(), budget_.totalUsed());
  reply("heap free=%lu min=%lu", static_cast<unsigned long>(ESP.getFreeHeap()),
        static_cast<unsigned long>(ESP.getMinFreeHeap()));
  reply("end");
}

void Box::consoleProbe() {
  if (consoleProbe_) {
    reply("probe busy");
    return;
  }
  if (!queueProbe(0, ProbeKind::kQuick)) {
    reply("probe error failed");
    return;
  }
  consoleProbe_ = true;
}

void Box::changedTarget() {
  ++targetGen_;
  pingFlag_ = false;
  lastSeenIp_ = 0;
  if (!settings_.savePingFlag(false) || !settings_.saveLastIp(0)) logLine("settings: clearing the PC's state failed");
}

void Box::setPcMac() {
  if (!request_.ok()) {
    reply("set error %s", request_.error);
    return;
  }
  if (macSet_ && std::memcmp(mac_, request_.mac, sizeof(mac_)) == 0) {
    reply("set ok");
    return;
  }
  if (!settings_.savePcMac(request_.mac)) {
    reply("set error save_failed");
    return;
  }
  std::memcpy(mac_, request_.mac, sizeof(mac_));
  macSet_ = true;
  changedTarget();
  reply("set ok");
}

void Box::setPcIp(bool automatic) {
  uint32_t ip = 0;
  if (!automatic) {
    if (!request_.ok()) {
      reply("set error %s", request_.error);
      return;
    }
    ip = ipv4FromBytes(request_.ip);
    const PcIpProblem problem = checkPcIp(ip, wifi_.ip(), wifi_.netmask());
    if (problem != PcIpProblem::kNone) {
      reply("set error %s", pcIpProblemName(problem));
      return;
    }
  }
  if (ip == fixedIp_) {
    reply("set ok");
    return;
  }
  if (!settings_.savePcIp(ip)) {
    reply("set error save_failed");
    return;
  }
  fixedIp_ = ip;
  changedTarget();
  reply("set ok");
}

void Box::wifiSet() {
  if (!request_.ok()) {
    reply("wifi error %s", request_.error);
    return;
  }
  // The trial join blocks this loop for up to 20 s, and with it the relay backstop.
  if (presser_.active()) {
    reply("wifi error busy");
    return;
  }
  std::string oldSsid;
  std::string oldPassword;
  const bool hadOld = settings_.loadWifi(oldSsid, oldPassword);
  const char* result = wifi_.tryJoin(request_.ssid, request_.password, oldSsid, oldPassword);
  bool saved = false;
  if (std::strcmp(result, "ok") == 0) {
    saved = settings_.saveWifi(request_.ssid, request_.password);
    // Never leave the new name with the old password: put the old pair back.
    if (!saved && hadOld) settings_.saveWifi(oldSsid, oldPassword);
  }
  wipe(oldPassword);
  if (std::strcmp(result, "ok") != 0) {
    reply("wifi error %s", result);
    return;
  }
  if (!saved) {
    reply("wifi error save_failed");
    return;
  }
  hasWifi_ = true;
  reply("wifi ok");
}

void Box::pairNew() {
  // The hardware random source is only truly random with the radio on.
  if (!wifi_.connected()) {
    reply("pair error no_wifi");
    return;
  }
  uint8_t key[kKeyBytes];
  uint8_t commandsRandom[kChannelRandomBytes];
  uint8_t statusRandom[kChannelRandomBytes];
  esp_fill_random(key, sizeof(key));
  esp_fill_random(commandsRandom, sizeof(commandsRandom));
  esp_fill_random(statusRandom, sizeof(statusRandom));
  const std::string commands = makeChannelName(commandsRandom);
  const std::string status = makeChannelName(statusRandom);
  std::string code = makePairingCode(key, commands, status);
  if (code.empty()) {
    reply("pair error failed");
  } else if (!settings_.savePairing(key, commands, status)) {
    reply("pair error save_failed");
  } else {
    useChannels(key, commands, status, false);
    ntfy_.setChannels(commandsChannel_, statusChannel_);
    reply("pair ok %s", code.c_str());
  }
  wipe(code);
  wipeBytes(key, sizeof(key));
  wipeBytes(commandsRandom, sizeof(commandsRandom));
  wipeBytes(statusRandom, sizeof(statusRandom));
}

}  // namespace rw
