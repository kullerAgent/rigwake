#pragma once

#include <NetworkClientSecure.h>
#include <freertos/FreeRTOS.h>
#include <freertos/queue.h>
#include <freertos/semphr.h>
#include <freertos/task.h>

#include <atomic>
#include <cstdint>
#include <string>

#include "Backoff.h"
#include "CommandParser.h"
#include "LineReader.h"

namespace rw {

enum class NtfyState : uint8_t { kOff, kWaitWifi, kConnecting, kUp, kBackoff, kLimited };

// "off", "wait_wifi", "connecting", "up", "backoff" or "limited", for `info`.
const char* ntfyStateName(NtfyState state);

// The link to ntfy.sh (spec "ntfy link"). It runs on its own FreeRTOS task, so
// TLS never blocks the main loop:
// - it keeps the commands stream open (HTTP/1.0 GET, TLS with the core's
//   certificate bundle) and queues each message for the main loop;
// - it publishes queued statuses, each on a short second TLS connection.
class NtfyLink {
 public:
  static constexpr size_t kMaxLine = 1024;        // longer stream lines are dropped
  static constexpr uint32_t kDeadMs = 90000;      // no line for this long: reconnect
  static constexpr size_t kMaxStatusBytes = 255;  // a signed status is about 160
  static constexpr uint32_t kTimeoutMs = 10000;   // connect, handshake and response

  NtfyLink() : streamLines_(kMaxLine), headLines_(kMaxLine) {}
  NtfyLink(const NtfyLink&) = delete;
  NtfyLink& operator=(const NtfyLink&) = delete;

  // Creates the queues and starts the task. Call once, after Wi-Fi has begun.
  bool begin();

  // New channels (pairing or bench), or empty ones to stop. Queued commands
  // and statuses are dropped. Main loop only.
  void setChannels(const std::string& commands, const std::string& status);

  // The next command message from the stream. Main loop only.
  bool takeCommand(std::string& out);

  // Queues a status for publishing. False if the body is empty or too long, or
  // the queue is full. Main loop only.
  bool publish(const std::string& body);

  NtfyState state() const { return state_.load(); }

  // millis() when the task last passed a checkpoint, for the main loop's
  // watchdog. 0 until the task runs.
  uint32_t heartbeatMs() const { return heartbeatMs_.load(); }

  uint32_t publishFailures() const { return publishFailures_.load(); }

 private:
  struct CommandSlot {
    uint16_t len;
    char text[kMaxCommandBytes];
  };
  struct StatusSlot {
    uint32_t gen;
    uint16_t len;
    char text[kMaxStatusBytes];
  };

  static void taskEntry(void* self);
  void run();
  void beat() { heartbeatMs_.store(millis() | 1); }
  bool takeChannels();
  bool openStream();
  void closeStream();
  void pumpStream();
  void handleLine(const std::string& line);
  void publishOne();
  int readHead(NetworkClientSecure& client);
  bool writeAll(NetworkClientSecure& client, const std::string& data);

  QueueHandle_t commands_ = nullptr;
  QueueHandle_t statuses_ = nullptr;
  SemaphoreHandle_t mutex_ = nullptr;
  TaskHandle_t task_ = nullptr;

  // Shared, under mutex_.
  std::string wantCommands_;
  std::string wantStatus_;
  uint32_t wantGen_ = 0;
  std::atomic<uint32_t> gen_{0};  // the generation publish() tags statuses with

  std::atomic<NtfyState> state_{NtfyState::kOff};
  std::atomic<uint32_t> heartbeatMs_{0};
  std::atomic<uint32_t> publishFailures_{0};

  // The task's own.
  uint32_t taskGen_ = 0;
  std::string commandsChannel_;
  std::string statusChannel_;
  std::string since_ = "30s";
  bool streamOpen_ = false;
  uint32_t lastLineMs_ = 0;
  Backoff streamBackoff_;
  Backoff publishBackoff_;
  NetworkClientSecure stream_;
  NetworkClientSecure publisher_;
  LineReader streamLines_;
  LineReader headLines_;
  CommandSlot commandSlot_ = {};
  StatusSlot statusSlot_ = {};
};

}  // namespace rw
