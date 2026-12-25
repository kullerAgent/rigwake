#include "Clock.h"

#include <Arduino.h>
#include <esp_sntp.h>
#include <sys/time.h>

#include <ctime>

namespace rw {

std::atomic<uint32_t> Clock::firstSync_{0};
std::atomic<uint32_t> Clock::lastSyncMs_{0};

void Clock::begin() {
  sntp_set_time_sync_notification_cb(&Clock::onSync);
  configTime(0, 0, "pool.ntp.org", "time.google.com");  // UTC; takes the lwIP lock itself
}

int64_t Clock::now() const { return static_cast<int64_t>(time(nullptr)); }

void Clock::onSync(struct timeval* tv) {
  // Runs on the lwIP thread. A time before 2024 can't be a real sync.
  if (tv == nullptr || tv->tv_sec < 1704067200) return;
  lastSyncMs_.store(millis());
  uint32_t expected = 0;
  firstSync_.compare_exchange_strong(expected, static_cast<uint32_t>(tv->tv_sec));
}

}  // namespace rw
