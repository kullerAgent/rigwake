#include <string>

#include "NonceCache.h"
#include "TinyTest.h"

namespace {

std::string nonce(int i) {
  std::string n = std::to_string(i);
  return std::string(16 - n.size(), '0') + n;
}

}  // namespace

TEST(nonce_cache_starts_empty) {
  rw::NonceCache cache;
  CHECK_EQ(cache.size(), 0);
  CHECK(!cache.contains(nonce(1)));
}

TEST(nonce_cache_remembers) {
  rw::NonceCache cache;
  cache.remember(nonce(1));
  CHECK(cache.contains(nonce(1)));
  CHECK(!cache.contains(nonce(2)));
}

TEST(nonce_cache_keeps_the_last_64) {
  rw::NonceCache cache;
  for (int i = 0; i < 64; ++i) cache.remember(nonce(i));
  CHECK_EQ(cache.size(), 64);
  for (int i = 0; i < 64; ++i) CHECK(cache.contains(nonce(i)));
  cache.remember(nonce(64));
  CHECK_EQ(cache.size(), 64);
  CHECK(!cache.contains(nonce(0)));
  CHECK(cache.contains(nonce(1)));
  CHECK(cache.contains(nonce(64)));
}
