#pragma once

#include <atomic>
#include <cstdint>

namespace rw {

// SNTP time from pool.ntp.org and time.google.com. lwIP re-syncs on its own
// (every 3 hours in this core). SNTP isn't authenticated: whoever controls the
// network can move the clock, which the spec's threat model accepts.
class Clock {
 public:
  // Starts SNTP. Call once; it works whether or not Wi-Fi is up yet.
  void begin();

  bool synced() const { return firstSync_.load() != 0; }

  // Unix seconds now. Only meaningful once synced().
  int64_t now() const;

  // Unix seconds of the first sync after this boot; 0 before it.
  int64_t firstSync() const { return firstSync_.load(); }

  // millis() of the latest sync, for `info`.
  uint32_t lastSyncMs() const { return lastSyncMs_.load(); }

 private:
  static void onSync(struct timeval* tv);

  // Unix seconds fit in 32 bits until 2106, and 32-bit atomics are lock-free.
  static std::atomic<uint32_t> firstSync_;
  static std::atomic<uint32_t> lastSyncMs_;
};

}  // namespace rw
