#include <cstdint>

#include "Backoff.h"
#include "TinyTest.h"

using rw::Backoff;

namespace {

// Fails once at `now` and returns how long the backoff then waits.
uint32_t waitAfterFailure(Backoff& b, uint32_t now) {
  b.failed(now);
  uint32_t waited = 0;
  while (!b.ready(now + waited)) waited += 1000;
  return waited;
}

}  // namespace

TEST(backoff_is_ready_at_first) {
  Backoff b;
  CHECK(b.ready(0));
  CHECK(!b.rateLimited(0));
}

TEST(backoff_doubles_up_to_60_seconds) {
  Backoff b;
  CHECK_EQ(waitAfterFailure(b, 0), 2000u);
  CHECK_EQ(waitAfterFailure(b, 10000), 4000u);
  CHECK_EQ(waitAfterFailure(b, 20000), 8000u);
  CHECK_EQ(waitAfterFailure(b, 30000), 16000u);
  CHECK_EQ(waitAfterFailure(b, 50000), 32000u);
  CHECK_EQ(waitAfterFailure(b, 90000), 60000u);
  CHECK_EQ(waitAfterFailure(b, 200000), 60000u);
}

TEST(backoff_a_short_connection_does_not_reset_it) {
  Backoff b;
  waitAfterFailure(b, 0);
  waitAfterFailure(b, 10000);  // next wait would be 8 s
  b.connected(20000);
  CHECK(b.ready(20000));
  CHECK_EQ(waitAfterFailure(b, 20000 + Backoff::kStableMs - 1), 8000u);
}

TEST(backoff_a_stable_connection_resets_it) {
  Backoff b;
  waitAfterFailure(b, 0);
  waitAfterFailure(b, 10000);
  b.connected(20000);
  CHECK_EQ(waitAfterFailure(b, 20000 + Backoff::kStableMs), 2000u);
}

TEST(backoff_429_waits_10_minutes) {
  Backoff b;
  b.limited(1000);
  CHECK(!b.ready(1000));
  CHECK(b.rateLimited(1000));
  CHECK(!b.ready(1000 + Backoff::kRateLimitedMs - 1));
  CHECK(b.ready(1000 + Backoff::kRateLimitedMs));
  CHECK(!b.rateLimited(1000 + Backoff::kRateLimitedMs));
}

TEST(backoff_survives_millis_wrapping) {
  Backoff b;
  const uint32_t nearWrap = 0xFFFFFFFFu - 500;
  b.failed(nearWrap);
  CHECK(!b.ready(nearWrap + 1999));  // wraps past zero
  CHECK(b.ready(nearWrap + 2000));
}

TEST(backoff_reset_allows_a_try_at_once) {
  Backoff b;
  b.limited(0);
  b.reset();
  CHECK(b.ready(1));
  CHECK_EQ(waitAfterFailure(b, 5), 2000u);
}
