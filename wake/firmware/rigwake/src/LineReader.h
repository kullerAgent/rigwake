#pragma once

#include <cstddef>
#include <string>

namespace rw {

// Splits a byte stream into lines, for the USB console and the ntfy stream.
// - A line ends at '\n'. Every '\r' is dropped.
// - A line longer than maxLine bytes is dropped whole, up to and including its
//   '\n', so a huge or endless line can't use up memory.
// - The buffer is reserved once and never grows, and done() wipes it, so a
//   secret line (such as `wifi set`) leaves no copy behind in this reader.
class LineReader {
 public:
  explicit LineReader(size_t maxLine);
  ~LineReader();
  LineReader(const LineReader&) = delete;
  LineReader& operator=(const LineReader&) = delete;

  // Adds one byte. True when line() holds a complete line; call done() after
  // using it. A byte fed while a line is waiting first calls done().
  bool feed(char c);

  std::string& line() { return buffer_; }

  // Wipes the current line and starts the next one.
  void done();

  // Drops a partial line, for example when the stream closes.
  void reset();

  size_t maxLine() const { return maxLine_; }

 private:
  std::string buffer_;
  size_t maxLine_;
  bool overflow_ = false;
  bool ready_ = false;
};

}  // namespace rw
