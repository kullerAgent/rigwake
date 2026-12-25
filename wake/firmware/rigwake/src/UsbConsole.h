#pragma once

#include <Arduino.h>

#include <string>

#include "ConsoleCommand.h"
#include "LineReader.h"

namespace rw {

// Reads newline-terminated commands from USB serial. Never echoes input.
// A line longer than kConsoleMaxLine is dropped whole. The line buffer is
// wiped after each line, because `wifi set` carries the Wi-Fi password. The
// UART driver's own receive buffer is outside this class's reach.
class UsbConsole {
 public:
  using Handler = void (*)(const std::string& line);

  UsbConsole() : reader_(kConsoleMaxLine) {}

  void begin(unsigned long baud);

  // Calls `handler` once for each complete line.
  void poll(Handler handler);

 private:
  LineReader reader_;
};

}  // namespace rw
