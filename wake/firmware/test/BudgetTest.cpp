#include "Budget.h"
#include "TinyTest.h"

using rw::Budget;
using rw::PublishKind;

namespace {

constexpr int64_t kDay = 20040;  // a UTC day number
constexpr int64_t kNoon = kDay * Budget::kDaySeconds + 43200;

}  // namespace

TEST(budget_allows_90_status_replies) {
  Budget budget;
  for (int i = 0; i < 90; ++i) CHECK(budget.tryUse(PublishKind::kStatus, kNoon));
  CHECK(!budget.canUse(PublishKind::kStatus, kNoon));
  CHECK(!budget.tryUse(PublishKind::kStatus, kNoon));
  CHECK_EQ(budget.statusUsed(), 90);
  CHECK_EQ(budget.totalUsed(), 90);
}

TEST(budget_keeps_30_for_actions_after_status) {
  Budget budget;
  for (int i = 0; i < 90; ++i) budget.tryUse(PublishKind::kStatus, kNoon);
  for (int i = 0; i < 30; ++i) CHECK(budget.tryUse(PublishKind::kAction, kNoon));
  CHECK(!budget.tryUse(PublishKind::kAction, kNoon));
  CHECK_EQ(budget.totalUsed(), 120);
}

TEST(budget_total_cap_stops_status_too) {
  Budget budget;
  for (int i = 0; i < 120; ++i) CHECK(budget.tryUse(PublishKind::kAction, kNoon));
  CHECK(!budget.canUse(PublishKind::kStatus, kNoon));
  CHECK(!budget.canUse(PublishKind::kLimit, kNoon));
}

TEST(budget_limit_goes_once_a_day_and_counts) {
  Budget budget;
  CHECK(budget.tryUse(PublishKind::kLimit, kNoon));
  CHECK(!budget.tryUse(PublishKind::kLimit, kNoon));
  CHECK_EQ(budget.totalUsed(), 1);
  CHECK_EQ(budget.statusUsed(), 0);
}

TEST(budget_can_use_does_not_count) {
  Budget budget;
  CHECK(budget.canUse(PublishKind::kStatus, kNoon));
  CHECK(budget.canUse(PublishKind::kLimit, kNoon));
  CHECK_EQ(budget.totalUsed(), 0);
}

TEST(budget_resets_at_utc_midnight) {
  Budget budget;
  const int64_t lastSecond = (kDay + 1) * Budget::kDaySeconds - 1;
  // Day D: the status budget and the day's limit message are both used up.
  for (int i = 0; i < 90; ++i) CHECK(budget.tryUse(PublishKind::kStatus, lastSecond));
  CHECK(budget.tryUse(PublishKind::kLimit, lastSecond));
  CHECK(!budget.canUse(PublishKind::kStatus, lastSecond));
  CHECK(!budget.canUse(PublishKind::kLimit, lastSecond));
  const int64_t midnight = lastSecond + 1;
  CHECK_EQ(budget.statusUsed(), 90);  // the getters show day D until a call sees the next day
  CHECK(budget.tryUse(PublishKind::kStatus, midnight));
  CHECK(budget.tryUse(PublishKind::kLimit, midnight));
  CHECK_EQ(budget.statusUsed(), 1);
  CHECK_EQ(budget.totalUsed(), 2);
}

TEST(budget_ignores_a_small_step_back_across_midnight) {
  Budget budget;
  const int64_t midnight = (kDay + 1) * Budget::kDaySeconds;
  CHECK(budget.tryUse(PublishKind::kStatus, midnight + 5));
  CHECK(budget.tryUse(PublishKind::kLimit, midnight + 5));
  // A clock re-sync moves the time 10 s back, into the day before.
  const int64_t back = midnight + 5 - 10;
  CHECK(!budget.canUse(PublishKind::kLimit, back));
  CHECK_EQ(budget.statusUsed(), 1);
  CHECK_EQ(budget.totalUsed(), 2);
  // A large jump back still resets.
  CHECK(budget.canUse(PublishKind::kLimit, midnight - 2 * Budget::kDaySeconds));
  CHECK_EQ(budget.statusUsed(), 0);
  CHECK_EQ(budget.totalUsed(), 0);
}

TEST(budget_no_clock_once_per_boot) {
  Budget budget;
  CHECK(budget.tryNoClock());
  CHECK(!budget.tryNoClock());
}
