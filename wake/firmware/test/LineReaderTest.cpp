#include <string>
#include <vector>

#include "LineReader.h"
#include "TinyTest.h"

namespace {

// Feeds `bytes` and returns every complete line.
std::vector<std::string> feedAll(rw::LineReader& reader, const std::string& bytes) {
  std::vector<std::string> lines;
  for (char c : bytes) {
    if (reader.feed(c)) {
      lines.push_back(reader.line());
      reader.done();
    }
  }
  return lines;
}

}  // namespace

TEST(line_reader_splits_lines_and_drops_cr) {
  rw::LineReader reader(16);
  const std::vector<std::string> lines = feedAll(reader, "info\r\nprobe\n\nclick");
  CHECK_EQ(lines.size(), 3u);
  if (lines.size() == 3) {
    CHECK_EQ(lines[0], "info");
    CHECK_EQ(lines[1], "probe");
    CHECK_EQ(lines[2], "");
  }
  CHECK_EQ(reader.line(), "click");  // not finished yet
}

TEST(line_reader_keeps_a_line_of_exactly_max) {
  rw::LineReader reader(4);
  const std::vector<std::string> lines = feedAll(reader, "abcd\n");
  CHECK_EQ(lines.size(), 1u);
  if (!lines.empty()) CHECK_EQ(lines[0], "abcd");
}

TEST(line_reader_drops_a_long_line_whole) {
  rw::LineReader reader(4);
  const std::vector<std::string> lines = feedAll(reader, "abcde\nok\n");
  CHECK_EQ(lines.size(), 1u);
  if (!lines.empty()) CHECK_EQ(lines[0], "ok");
}

TEST(line_reader_drops_a_long_line_that_never_ends_until_its_newline) {
  rw::LineReader reader(4);
  const std::vector<std::string> lines = feedAll(reader, std::string(1000, 'x') + "\r\nnext\n");
  CHECK_EQ(lines.size(), 1u);
  if (!lines.empty()) CHECK_EQ(lines[0], "next");
}

TEST(line_reader_done_wipes_the_line) {
  rw::LineReader reader(32);
  for (char c : std::string("wifi set 6869 7365637265743132\n")) reader.feed(c);
  CHECK_EQ(reader.line(), "wifi set 6869 7365637265743132");
  const char* data = reader.line().data();
  reader.done();
  CHECK(reader.line().empty());
  // The buffer is reserved once, so it is the same memory, now all zeros.
  CHECK(reader.line().data() == data);
  bool zero = true;
  for (size_t i = 0; i < 31; ++i) zero = zero && data[i] == 0;
  CHECK(zero);
}

TEST(line_reader_a_byte_after_a_ready_line_starts_the_next) {
  rw::LineReader reader(8);
  CHECK(!reader.feed('a'));
  CHECK(reader.feed('\n'));
  CHECK(!reader.feed('b'));  // done() wasn't called: the reader calls it
  CHECK_EQ(reader.line(), "b");
}

TEST(line_reader_reset_drops_a_partial_line) {
  rw::LineReader reader(4);
  feedAll(reader, "abcdef");  // overflowing, no newline yet
  reader.reset();
  const std::vector<std::string> lines = feedAll(reader, "ok\n");
  CHECK_EQ(lines.size(), 1u);
  if (!lines.empty()) CHECK_EQ(lines[0], "ok");
}
