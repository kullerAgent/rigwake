#include "Budget.h"

namespace rw {

void Budget::roll(int64_t now) {
  // Synced time is never negative, so plain division gives the UTC day.
  const int64_t day = now / kDaySeconds;
  // A step back of exactly one day is ignored: a clock re-sync can move the
  // time a few seconds back across UTC midnight, and that mustn't hand out a
  // fresh day's budget. A larger jump back still resets.
  if (day == day_ || day == day_ - 1) return;
  day_ = day;
  status_ = 0;
  total_ = 0;
  limitSent_ = false;
}

bool Budget::canUse(PublishKind kind, int64_t now) {
  roll(now);
  if (total_ >= kTotalMax) return false;
  switch (kind) {
    case PublishKind::kStatus: return status_ < kStatusMax;
    case PublishKind::kAction: return true;
    case PublishKind::kLimit: return !limitSent_;
  }
  return false;
}

bool Budget::tryUse(PublishKind kind, int64_t now) {
  if (!canUse(kind, now)) return false;
  ++total_;
  if (kind == PublishKind::kStatus) ++status_;
  if (kind == PublishKind::kLimit) limitSent_ = true;
  return true;
}

bool Budget::tryNoClock() {
  if (noClockSent_) return false;
  noClockSent_ = true;
  return true;
}

}  // namespace rw
