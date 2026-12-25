#include "Log.h"

#include <Arduino.h>

#include <cstdarg>
#include <cstdio>

#include "Text.h"

namespace rw {
namespace {

void writeLine(const char* prefix, const char* format, va_list args) {
  char buf[208];
  const int p = snprintf(buf, sizeof(buf), "%s", prefix);
  const size_t start = p < 0 ? 0 : static_cast<size_t>(p);
  const size_t room = sizeof(buf) - start - 1;  // keep one byte for '\n'
  const int n = vsnprintf(buf + start, room, format, args);
  size_t len = start;
  if (n > 0) len += static_cast<size_t>(n) < room ? static_cast<size_t>(n) : room - 1;
  buf[len++] = '\n';
  Serial.write(reinterpret_cast<const uint8_t*>(buf), len);
  wipeBytes(buf, sizeof(buf));  // `pair ok` carries the pairing code, which holds the key
}

}  // namespace

void reply(const char* format, ...) {
  va_list args;
  va_start(args, format);
  writeLine("", format, args);
  va_end(args);
}

void logLine(const char* format, ...) {
  va_list args;
  va_start(args, format);
  writeLine("log ", format, args);
  va_end(args);
}

}  // namespace rw
