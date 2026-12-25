#include "Presser.h"

#include <driver/gpio.h>

#include "Pins.h"

namespace rw {
namespace {

constexpr gpio_num_t kRelayGpio = static_cast<gpio_num_t>(kRelayPin);

}  // namespace

void Presser::begin() {
  // Write the output latch low before enabling the output. After a software or
  // watchdog restart the latch can still be high, and pinMode(OUTPUT) alone would
  // then keep the relay on for a moment.
  gpio_set_level(kRelayGpio, kRelayOff);
  pinMode(kRelayPin, OUTPUT);
  gpio_set_level(kRelayGpio, kRelayOff);

  if (timer_ != nullptr) return;  // Already set up.

  esp_timer_create_args_t args = {};
  args.callback = &Presser::onRelease;
  args.arg = this;
  args.dispatch_method = ESP_TIMER_TASK;
  args.name = "relay_release";
  ESP_ERROR_CHECK(esp_timer_create(&args, &timer_));
}

bool Presser::press(uint32_t ms) {
  if (ms == 0 || ms > kMaxMs || timer_ == nullptr) return false;
  bool expected = false;
  if (!active_.compare_exchange_strong(expected, true)) return false;
  startMs_.store(millis());
  // gpio_set_level, not digitalWrite: digitalWrite silently does nothing if the
  // pin ever leaves the GPIO bus.
  gpio_set_level(kRelayGpio, kRelayOn);
  if (esp_timer_start_once(timer_, static_cast<uint64_t>(ms) * 1000ULL) != ESP_OK) {
    release();
    return false;
  }
  return true;
}

bool Presser::backstop() {
  if (!active_.load() || millis() - startMs_.load() < kBackstopMs) return false;
  esp_timer_stop(timer_);
  release();
  return true;
}

void Presser::onRelease(void* self) { static_cast<Presser*>(self)->release(); }

void Presser::release() {
  gpio_set_level(kRelayGpio, kRelayOff);
  active_.store(false);
}

}  // namespace rw
