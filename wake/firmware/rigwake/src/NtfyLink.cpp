#include "NtfyLink.h"

#include <WiFi.h>

#include <cstring>

#include "Log.h"
#include "NtfyEvent.h"
#include "NtfyWire.h"
#include "Text.h"

namespace rw {
namespace {

constexpr uint32_t kTaskStack = 12288;
constexpr UBaseType_t kTaskPriority = 1;
constexpr BaseType_t kTaskCore = 1;
constexpr UBaseType_t kQueueDepth = 4;

}  // namespace

const char* ntfyStateName(NtfyState state) {
  switch (state) {
    case NtfyState::kOff: return "off";
    case NtfyState::kWaitWifi: return "wait_wifi";
    case NtfyState::kConnecting: return "connecting";
    case NtfyState::kUp: return "up";
    case NtfyState::kBackoff: return "backoff";
    case NtfyState::kLimited: return "limited";
  }
  return "?";
}

bool NtfyLink::begin() {
  if (task_ != nullptr) return true;
  commands_ = xQueueCreate(kQueueDepth, sizeof(CommandSlot));
  statuses_ = xQueueCreate(kQueueDepth, sizeof(StatusSlot));
  mutex_ = xSemaphoreCreateMutex();
  if (commands_ == nullptr || statuses_ == nullptr || mutex_ == nullptr) return false;
  stream_.useBuiltinCACertBundle();
  publisher_.useBuiltinCACertBundle();
  stream_.setHandshakeTimeout(kTimeoutMs / 1000);
  publisher_.setHandshakeTimeout(kTimeoutMs / 1000);
  return xTaskCreatePinnedToCore(&NtfyLink::taskEntry, "ntfy", kTaskStack, this, kTaskPriority, &task_, kTaskCore) ==
         pdPASS;
}

void NtfyLink::setChannels(const std::string& commands, const std::string& status) {
  if (mutex_ == nullptr || commands_ == nullptr || statuses_ == nullptr) return;  // begin() failed
  xSemaphoreTake(mutex_, portMAX_DELAY);
  wantCommands_ = commands;
  wantStatus_ = status;
  ++wantGen_;
  gen_.store(wantGen_);
  xSemaphoreGive(mutex_);
  xQueueReset(commands_);
  xQueueReset(statuses_);
}

bool NtfyLink::takeCommand(std::string& out) {
  CommandSlot slot;
  if (commands_ == nullptr || xQueueReceive(commands_, &slot, 0) != pdTRUE) return false;
  out.assign(slot.text, slot.len);
  return true;
}

bool NtfyLink::publish(const std::string& body) {
  if (statuses_ == nullptr || body.empty() || body.size() > kMaxStatusBytes) return false;
  StatusSlot slot;
  slot.gen = gen_.load();
  slot.len = static_cast<uint16_t>(body.size());
  std::memcpy(slot.text, body.data(), body.size());
  return xQueueSend(statuses_, &slot, 0) == pdTRUE;
}

void NtfyLink::taskEntry(void* self) { static_cast<NtfyLink*>(self)->run(); }

void NtfyLink::run() {
  for (;;) {
    beat();
    if (takeChannels()) {
      closeStream();
      since_ = "30s";
      streamBackoff_.reset();
      publishBackoff_.reset();
    }
    if (commandsChannel_.empty()) {
      state_.store(NtfyState::kOff);
      closeStream();
      delay(500);
      continue;
    }
    if (WiFi.status() != WL_CONNECTED) {
      state_.store(NtfyState::kWaitWifi);
      closeStream();
      delay(500);
      continue;
    }
    publishOne();
    beat();
    if (!streamOpen_) {
      const uint32_t now = millis();
      if (!streamBackoff_.ready(now)) {
        state_.store(streamBackoff_.rateLimited(now) ? NtfyState::kLimited : NtfyState::kBackoff);
        delay(200);
        continue;
      }
      if (!openStream()) continue;
    }
    pumpStream();
  }
}

bool NtfyLink::takeChannels() {
  xSemaphoreTake(mutex_, portMAX_DELAY);
  const bool changed = wantGen_ != taskGen_;
  if (changed) {
    taskGen_ = wantGen_;
    commandsChannel_ = wantCommands_;
    statusChannel_ = wantStatus_;
  }
  xSemaphoreGive(mutex_);
  return changed;
}

bool NtfyLink::writeAll(NetworkClientSecure& client, const std::string& data) {
  return client.write(reinterpret_cast<const uint8_t*>(data.data()), data.size()) == data.size();
}

// Reads the status line and headers. Returns the status code, or -1.
int NtfyLink::readHead(NetworkClientSecure& client) {
  headLines_.reset();
  int code = -1;
  bool first = true;
  const uint32_t start = millis();
  while (millis() - start < kTimeoutMs) {
    if (client.available() <= 0) {
      if (!client.connected()) return -1;
      delay(10);
      continue;
    }
    const int c = client.read();
    if (c < 0 || !headLines_.feed(static_cast<char>(c))) continue;
    if (first) {
      code = httpStatusCode(headLines_.line());
      first = false;
    } else if (headLines_.line().empty()) {
      headLines_.done();
      return code;
    }
    headLines_.done();
  }
  return -1;
}

bool NtfyLink::openStream() {
  state_.store(NtfyState::kConnecting);
  const std::string request = subscribeRequest(commandsChannel_, since_);
  if (request.empty()) {
    since_ = "60s";
    return false;
  }
  if (!stream_.connect(kNtfyHost, 443, kTimeoutMs)) {
    logLine("ntfy connect failed");
    stream_.stop();
    streamBackoff_.failed(millis());
    return false;
  }
  beat();
  const int code = writeAll(stream_, request) ? readHead(stream_) : -1;
  beat();
  if (code != 200) {
    logLine("ntfy subscribe failed code=%d", code);
    stream_.stop();
    if (code == 429) {
      streamBackoff_.limited(millis());
    } else {
      streamBackoff_.failed(millis());
    }
    return false;
  }
  // After the first connect, resend only what came after the last message, or
  // the last minute if there was none yet.
  if (!isNtfyMessageId(since_)) since_ = "60s";
  streamLines_.reset();
  lastLineMs_ = millis();
  streamBackoff_.connected(lastLineMs_);
  streamOpen_ = true;
  state_.store(NtfyState::kUp);
  logLine("ntfy up");
  return true;
}

void NtfyLink::closeStream() {
  if (!streamOpen_) return;
  stream_.stop();
  streamLines_.reset();
  streamOpen_ = false;
}

void NtfyLink::pumpStream() {
  uint8_t buf[256];
  bool got = false;
  for (int round = 0; round < 8; ++round) {
    const int avail = stream_.available();
    if (avail <= 0) break;
    const int n = stream_.read(buf, avail < static_cast<int>(sizeof(buf)) ? avail : sizeof(buf));
    if (n <= 0) break;
    got = true;
    for (int i = 0; i < n; ++i) {
      if (!streamLines_.feed(static_cast<char>(buf[i]))) continue;
      lastLineMs_ = millis();
      handleLine(streamLines_.line());
      streamLines_.done();
    }
  }
  if (got) return;
  const uint32_t now = millis();
  if (!stream_.connected() || now - lastLineMs_ >= kDeadMs) {
    logLine(stream_.connected() ? "ntfy stream silent, reconnecting" : "ntfy stream closed");
    closeStream();
    streamBackoff_.failed(now);
    return;
  }
  delay(20);
}

void NtfyLink::handleLine(const std::string& line) {
  NtfyEvent event;
  if (!parseNtfyEvent(line, event) || event.type != NtfyEventType::kMessage) return;
  if (isNtfyMessageId(event.id)) since_ = event.id;
  if (event.message.size() > kMaxCommandBytes) {
    logLine("ntfy message too long, dropped");
    return;
  }
  commandSlot_.len = static_cast<uint16_t>(event.message.size());
  std::memcpy(commandSlot_.text, event.message.data(), event.message.size());
  if (xQueueSend(commands_, &commandSlot_, 0) != pdTRUE) logLine("ntfy command queue full, dropped");
}

void NtfyLink::publishOne() {
  if (xQueueReceive(statuses_, &statusSlot_, 0) != pdTRUE) return;
  if (statusSlot_.gen != taskGen_) return;  // queued before the channels changed
  const uint32_t now = millis();
  if (publishBackoff_.rateLimited(now)) {
    publishFailures_.fetch_add(1);
    logLine("ntfy publish skipped, rate limited");
    return;
  }
  const std::string request = publishRequest(statusChannel_, std::string(statusSlot_.text, statusSlot_.len));
  int code = -1;
  if (!request.empty() && publisher_.connect(kNtfyHost, 443, kTimeoutMs)) {
    beat();
    code = writeAll(publisher_, request) ? readHead(publisher_) : -1;
  }
  publisher_.stop();
  if (code == 429) publishBackoff_.limited(millis());
  if (code != 200) {
    publishFailures_.fetch_add(1);
    logLine("ntfy publish failed code=%d", code);
  }
}

}  // namespace rw
