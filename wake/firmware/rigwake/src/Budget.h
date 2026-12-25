#pragma once

#include <cstdint>

namespace rw {

enum class PublishKind : uint8_t {
  kStatus,  // a reply to `status`, or a change seen in a status window
  kAction,  // anything about on or off: busy, cooldown, starting, a result, ...
  kLimit,   // the once-a-day "status budget used up" message; the Controller sends it
            // only once canUse(kStatus) is false, which Budget itself doesn't check
};

// Counts published messages per UTC day (spec "Budget"): at most kStatusMax
// status replies, and at most kTotalMax messages in all. It lives in RAM.
class Budget {
 public:
  static constexpr int kStatusMax = 90;
  static constexpr int kTotalMax = 120;
  static constexpr int64_t kDaySeconds = 86400;

  // True if a message of `kind` may go out now. `now` is synced Unix seconds.
  bool canUse(PublishKind kind, int64_t now);

  // Like canUse, and counts the message when it may go. kLimit goes once a day.
  bool tryUse(PublishKind kind, int64_t now);

  // Before the first clock sync the day is unknown, so nothing is counted; the
  // box may send one no_clock per boot. True the first time only.
  bool tryNoClock();

  // The counts for the day canUse or tryUse last saw. They don't change any
  // state, so they don't move to a new day: call canUse first for that.
  int statusUsed() const { return status_; }
  int totalUsed() const { return total_; }

 private:
  void roll(int64_t now);

  int64_t day_ = -1;
  int status_ = 0;
  int total_ = 0;
  bool limitSent_ = false;
  bool noClockSent_ = false;
};

}  // namespace rw
