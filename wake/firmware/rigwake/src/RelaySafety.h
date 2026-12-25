#pragma once

namespace rw {

// Drives the relay off on the ways out the release timer can't cover:
// - a panic or watchdog crash (the core's panic hook, before the core dump);
// - esp_restart() (a shutdown handler).
// The relay pin is also driven low by a global constructor in RelaySafety.cpp,
// before setup() runs, because a software restart keeps the pin's level.
// A brownout restarts the CPU without either hook; that constructor then ends
// any press within about a second.
void installRelaySafety();

}  // namespace rw
