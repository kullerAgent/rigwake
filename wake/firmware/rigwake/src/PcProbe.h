#pragma once

#include <freertos/FreeRTOS.h>
#include <freertos/queue.h>
#include <freertos/semphr.h>

#include <atomic>
#include <cstdint>

#include "Controller.h"
#include "ProbeVerdict.h"

namespace rw {

// One probe to run. IPs are host-order numbers (ProbePlan.h); 0 means none.
struct ProbeRequest {
  uint32_t id = 0;         // echoed in the result; the console uses 0
  ProbeKind kind = ProbeKind::kQuick;
  uint32_t targetGen = 0;  // echoed, so a result about a PC since changed can be told apart
  bool macSet = false;
  uint8_t mac[6] = {};
  uint32_t fixedIp = 0;     // `set pcip`: check only this address
  uint32_t lastSeenIp = 0;  // where the PC was last found
};

struct ProbeResult {
  uint32_t id = 0;
  uint32_t targetGen = 0;
  ProbeFacts facts;
  uint32_t foundIp = 0;
  uint8_t sweeps = 0;
  uint32_t ms = 0;
};

// Collects the raw facts about the PC (spec "Checking the PC") on its own
// FreeRTOS task, one probe at a time, in the order requested:
// 1. drop the ARP cache, so every answer is fresh;
// 2. a fixed IP is checked alone; otherwise the last-seen IP first, then whole
//    subnet sweeps (quick: one, full: two) only if it didn't answer;
// 3. for the address found: 3 pings, and port 8045 only if no ping answered.
// Every request gets exactly one result with its id, even one the Controller
// has given up on.
class PcProbe {
 public:
  static constexpr uint16_t kRigDeckPort = 8045;

  bool begin();

  // Queues a probe. False if the queue is full.
  bool start(const ProbeRequest& request);

  // The next finished probe. Main loop only.
  bool takeResult(ProbeResult& out);

 private:
  static void taskEntry(void* self);
  void run();
  void probe(const ProbeRequest& request, ProbeResult& result);
  bool ping(uint32_t ip, bool& failed);

  QueueHandle_t requests_ = nullptr;
  QueueHandle_t results_ = nullptr;
  SemaphoreHandle_t pingDone_ = nullptr;
  std::atomic<uint32_t> pingReplies_{0};
};

}  // namespace rw
