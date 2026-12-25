#include "RelaySafety.h"

#include <Arduino.h>
#include <driver/gpio.h>
#include <esp_system.h>
#include <soc/gpio_reg.h>
#include <soc/soc.h>

#include "Pins.h"

namespace rw {
namespace {

static_assert(kRelayOff == LOW, "the hooks below drive the relay pin low");
static_assert(kRelayPin < 32, "GPIO_OUT_W1TC_REG covers GPIO0-31");

// Runs in the panic handler: IRAM only, no driver calls.
void IRAM_ATTR relayOffOnPanic(arduino_panic_info_t*, void*) { REG_WRITE(GPIO_OUT_W1TC_REG, BIT(kRelayPin)); }

void relayOffOnShutdown() { gpio_set_level(static_cast<gpio_num_t>(kRelayPin), 0); }

// Before setup(): clear the pin's output latch. Only a register write, so it is
// safe this early.
struct EarlyRelayOff {
  EarlyRelayOff() { REG_WRITE(GPIO_OUT_W1TC_REG, BIT(kRelayPin)); }
};
EarlyRelayOff earlyRelayOff;

}  // namespace

void installRelaySafety() {
  set_arduino_panic_handler(&relayOffOnPanic, nullptr);
  esp_register_shutdown_handler(&relayOffOnShutdown);
}

}  // namespace rw
