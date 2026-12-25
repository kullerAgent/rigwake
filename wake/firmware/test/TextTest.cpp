#include <cstdint>
#include <string>

#include "Text.h"
#include "TinyTest.h"

TEST(text_to_hex_is_lowercase) {
  const uint8_t bytes[] = {0x00, 0x0f, 0xa5, 0xff};
  CHECK_EQ(rw::toHex(bytes, 4), "000fa5ff");
  CHECK_EQ(rw::toHex(bytes, 0), "");
}

TEST(text_is_lower_hex_needs_exact_length) {
  CHECK(rw::isLowerHex("0123456789abcdef", 16));
  CHECK(!rw::isLowerHex("0123456789abcdef", 15));
  CHECK(!rw::isLowerHex("0123456789ABCDEF", 16));
  CHECK(!rw::isLowerHex("0123456789abcdeg", 16));
  CHECK(rw::isLowerHex("", 0));
}

TEST(text_hex_to_bytes_accepts_both_cases) {
  uint8_t out[3] = {};
  CHECK(rw::hexToBytes("0aFf10", out, 3));
  CHECK_EQ(out[0], 0x0a);
  CHECK_EQ(out[1], 0xff);
  CHECK_EQ(out[2], 0x10);
}

TEST(text_hex_to_bytes_rejects_bad_input) {
  uint8_t out[2] = {};
  CHECK(!rw::hexToBytes("0a", out, 2));
  CHECK(!rw::hexToBytes("0a0b0c", out, 2));
  CHECK(!rw::hexToBytes("0x0b", out, 2));
  CHECK(!rw::hexToBytes("0a 0", out, 2));
}

TEST(text_hex_to_bytes_zeroes_out_on_failure) {
  // Two good bytes are decoded before the bad digit; none of them may stay.
  uint8_t out[3] = {0x11, 0x22, 0x33};
  CHECK(!rw::hexToBytes("0a0bzz", out, 3));
  CHECK_EQ(rw::toHex(out, 3), "000000");
  uint8_t wrongLength[2] = {0x44, 0x55};
  CHECK(!rw::hexToBytes("0a", wrongLength, 2));
  CHECK_EQ(rw::toHex(wrongLength, 2), "0000");
}

TEST(text_hex_to_text_decodes) {
  std::string out;
  CHECK(rw::hexToText("486f6d65", out, 32));
  CHECK_EQ(out, "Home");
  CHECK(rw::hexToText("", out, 32));
  CHECK_EQ(out, "");
}

TEST(text_hex_to_text_rejects_bad_input) {
  std::string out = "old";
  CHECK(!rw::hexToText("486", out, 32));
  CHECK_EQ(out, "");
  CHECK(!rw::hexToText("48zz", out, 32));
  CHECK_EQ(out, "");
  CHECK(!rw::hexToText("414243", out, 2));
  CHECK(rw::hexToText("4142", out, 2));
  CHECK_EQ(out, "AB");
  // wipe() leaves the string empty (the zeroing itself can't be seen from here).
  rw::wipe(out);
  CHECK_EQ(out, "");
}

TEST(text_wipe_empties_a_shortened_string) {
  // The old bytes past size() get zeroed too; that can't be seen from here.
  std::string secret(40, 'p');
  secret.resize(3);
  rw::wipe(secret);
  CHECK_EQ(secret, "");
  std::string empty;
  rw::wipe(empty);
  CHECK_EQ(empty, "");
}

TEST(text_append_decimal) {
  std::string out = "t=";
  rw::appendDecimal(out, 1731530000);
  CHECK_EQ(out, "t=1731530000");
  out.clear();
  rw::appendDecimal(out, 0);
  CHECK_EQ(out, "0");
  out.clear();
  rw::appendDecimal(out, -5);
  CHECK_EQ(out, "-5");
  out.clear();
  rw::appendDecimal(out, INT64_MAX);
  CHECK_EQ(out, "9223372036854775807");
  out.clear();
  rw::appendDecimal(out, INT64_MIN);
  CHECK_EQ(out, "-9223372036854775808");
}
