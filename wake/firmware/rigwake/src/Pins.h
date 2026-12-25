#pragma once

#include <Arduino.h>

namespace rw {

// D4 (GPIO4) drives the relay module's IN pin. GPIO4 has an internal pull-down
// after every external reset (EN, power-on, USB plug-in, upload), so a
// high-trigger relay stays off while the board restarts or is reflashed. It is
// not a strapping pin. Software, watchdog and brownout restarts keep the output
// level, so the firmware must never restart itself while the relay is on.
constexpr uint8_t kRelayPin = 4;

// D2 (GPIO2) is the board's blue LED.
constexpr uint8_t kLedPin = 2;

// The relay module is high-trigger: an optocoupler module with its H/L jumper
// on H. There is deliberately no low-trigger option.
constexpr uint8_t kRelayOn = HIGH;
constexpr uint8_t kRelayOff = LOW;

}  // namespace rw
