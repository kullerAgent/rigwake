#pragma once

#include <cstdint>

namespace rw {

// When the ntfy link may try again (spec "ntfy link"):
// - after a failure it waits 2 s, then 4, 8, ... up to 60 s;
// - a connection that stayed up for 60 s or more starts that over at 2 s;
// - an HTTP 429 waits 10 minutes.
// Times are millis(), which wraps; every wait here is far below 2^31 ms.
class Backoff {
 public:
  static constexpr uint32_t kFirstMs = 2000;
  static constexpr uint32_t kMaxMs = 60000;
  static constexpr uint32_t kStableMs = 60000;
  static constexpr uint32_t kRateLimitedMs = 600000;

  // True if a new try may start now.
  bool ready(uint32_t nowMs) const;

  // True while waiting out a 429.
  bool rateLimited(uint32_t nowMs) const;

  // A connection is up.
  void connected(uint32_t nowMs);

  // A try failed, or a connection dropped.
  void failed(uint32_t nowMs);

  // ntfy answered 429.
  void limited(uint32_t nowMs);

  // Forget everything: the next try may start at once (new channels).
  void reset();

 private:
  bool waited(uint32_t nowMs) const;

  uint32_t nextMs_ = kFirstMs;
  bool waiting_ = false;
  bool limited_ = false;
  uint32_t waitStartMs_ = 0;
  uint32_t waitMs_ = 0;
  bool up_ = false;
  uint32_t upSinceMs_ = 0;
};

}  // namespace rw
