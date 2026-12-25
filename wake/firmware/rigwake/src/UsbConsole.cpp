#include "UsbConsole.h"

namespace rw {

void UsbConsole::begin(unsigned long baud) { Serial.begin(baud); }

void UsbConsole::poll(Handler handler) {
  // A bounded number of bytes per pass, so a flood can't starve the loop.
  for (int budget = 512; budget > 0 && Serial.available() > 0; --budget) {
    const int c = Serial.read();
    if (c < 0) return;
    if (!reader_.feed(static_cast<char>(c))) continue;
    handler(reader_.line());
    reader_.done();
  }
}

}  // namespace rw
