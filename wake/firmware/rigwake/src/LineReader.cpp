#include "LineReader.h"

#include "Text.h"

namespace rw {

LineReader::LineReader(size_t maxLine) : maxLine_(maxLine) { buffer_.reserve(maxLine); }

LineReader::~LineReader() { wipe(buffer_); }

bool LineReader::feed(char c) {
  if (ready_) done();
  if (c == '\r') return false;
  if (c == '\n') {
    if (overflow_) {
      overflow_ = false;  // the end of a dropped line
      return false;
    }
    ready_ = true;
    return true;
  }
  if (overflow_) return false;
  if (buffer_.size() >= maxLine_) {
    overflow_ = true;
    wipe(buffer_);
    return false;
  }
  buffer_ += c;
  return false;
}

void LineReader::done() {
  wipe(buffer_);
  ready_ = false;
}

void LineReader::reset() {
  wipe(buffer_);
  ready_ = false;
  overflow_ = false;
}

}  // namespace rw
