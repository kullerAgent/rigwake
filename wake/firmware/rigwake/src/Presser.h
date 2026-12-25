#pragma once

#include <Arduino.h>
#include <esp_timer.h>

#include <atomic>

namespace rw {

// Drives the relay wired across the PC's power-switch pins.
// Every press ends on its own: an esp_timer one-shot releases the relay after
// the requested time, whatever the main loop is doing. The main loop's
// backstop() and RelaySafety's hooks are further layers on top.
class Presser {
 public:
  static constexpr uint32_t kPressMs = 300;
  static constexpr uint32_t kHoldMs = 5000;
  static constexpr uint32_t kMaxMs = 6000;
  static constexpr uint32_t kBackstopMs = kMaxMs + 500;

  Presser() = default;
  Presser(const Presser&) = delete;
  Presser& operator=(const Presser&) = delete;

  // Drives the relay to its inactive level and creates the release timer.
  // Call this first in setup(), before anything else.
  void begin();

  // Starts a press of `ms` milliseconds. Returns false, and does nothing, if a
  // press is running, `ms` is 0 or over kMaxMs, or begin() wasn't called.
  bool press(uint32_t ms);

  bool active() const { return active_.load(); }

  // Call on every main-loop pass: forces the relay off if a press has lasted
  // kBackstopMs, which only a broken release timer could cause. True if it did.
  bool backstop();

 private:
  static void onRelease(void* self);
  void release();

  esp_timer_handle_t timer_ = nullptr;
  std::atomic<bool> active_{false};
  std::atomic<uint32_t> startMs_{0};
};

}  // namespace rw
