#include "App.h"

#include <Arduino.h>
#include <esp_task_wdt.h>

#include "Box.h"
#include "Log.h"
#include "Presser.h"
#include "RelaySafety.h"
#include "UsbConsole.h"
#include "Version.h"

namespace rw {
namespace {

Presser presser;
UsbConsole console;
Box box(presser);

void onLine(const std::string& line) { box.onConsoleLine(line); }

}  // namespace

void appSetup() {
  presser.begin();  // First: drive the relay off before anything else runs.
  installRelaySafety();
  console.begin(115200);

  // The task watchdog restarts the box if the main loop stalls for 30 s
  // (spec "Robustness"). The core resets it on every loop() pass.
  esp_task_wdt_config_t watchdog = {};
  watchdog.timeout_ms = 30000;
  watchdog.idle_core_mask = 1 << 0;
  watchdog.trigger_panic = true;
  esp_task_wdt_reconfigure(&watchdog);
  enableLoopWDT();

  box.setup();
  reply("RigWake ready %s reset=%s", kVersion, resetReasonName());
}

void appLoop() {
  console.poll(onLine);
  box.loop();
  delay(5);
}

}  // namespace rw
