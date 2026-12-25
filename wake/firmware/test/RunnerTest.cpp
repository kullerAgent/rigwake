#include <cstddef>
#include <cstdint>
#include <string>

#include "TinyTest.h"

TEST(runner_checks_pass) {
  CHECK(true);
  CHECK_EQ(1 + 1, 2);
  CHECK_EQ(std::string("abc"), "abc");
  CHECK_EQ(std::size_t{3}, 3);
  CHECK_EQ(int64_t{-1}, -1);
}

TEST(runner_shows_nullptr) {
  // A failing CHECK_EQ(p, nullptr) prints this instead of throwing.
  CHECK_EQ(::tt::show(nullptr), std::string("nullptr"));
}

TEST(runner_compares_mixed_signs_by_value) {
  CHECK(!::tt::equal(-1, 4294967295u));
  CHECK(::tt::equal(7, std::size_t{7}));
  CHECK(::tt::equal(std::size_t{7}, 7));
}
