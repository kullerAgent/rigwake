#include <cstddef>
#include <cstdint>
#include <string>
#include <vector>

#include "ProbePlan.h"
#include "TinyTest.h"

using rw::checkPcIp;
using rw::PcIpProblem;
using rw::SweepPlan;

namespace {

constexpr uint32_t ip(uint32_t a, uint32_t b, uint32_t c, uint32_t d) {
  return a << 24 | b << 16 | c << 8 | d;
}

constexpr uint32_t kBox = ip(192, 0, 2, 50);
constexpr uint32_t kMask24 = 0xFFFFFF00u;

// Runs the whole sweep in batches of `batch` and returns every address.
std::vector<uint32_t> drain(SweepPlan& plan, size_t batch) {
  std::vector<uint32_t> all;
  std::vector<uint32_t> buf(batch);
  for (;;) {
    const size_t n = plan.next(buf.data(), batch);
    if (n == 0) break;
    all.insert(all.end(), buf.begin(), buf.begin() + static_cast<std::ptrdiff_t>(n));
  }
  return all;
}

}  // namespace

TEST(ipv4_bytes_round_trip) {
  const uint8_t bytes[4] = {192, 0, 2, 7};
  CHECK_EQ(rw::ipv4FromBytes(bytes), ip(192, 0, 2, 7));
  uint8_t back[4] = {0, 0, 0, 0};
  rw::ipv4ToBytes(ip(192, 0, 2, 7), back);
  CHECK(back[0] == 192 && back[1] == 0 && back[2] == 2 && back[3] == 7);
}

TEST(netmask_accepts_contiguous_masks_only) {
  CHECK(rw::isNetmask(0xFFFFFF00u));
  CHECK(rw::isNetmask(0xFFFFFFFFu));
  CHECK(rw::isNetmask(0));
  CHECK(rw::isNetmask(0xFFFF0000u));
  CHECK(!rw::isNetmask(0xFF00FF00u));
  CHECK(!rw::isNetmask(0x00FFFFFFu));
}

TEST(sweep_a_24_covers_every_host_but_the_box) {
  SweepPlan plan(kBox, kMask24);
  CHECK_EQ(plan.size(), 253u);
  const std::vector<uint32_t> all = drain(plan, 8);
  CHECK_EQ(all.size(), 253u);
  if (all.size() == 253) {
    CHECK_EQ(all.front(), ip(192, 0, 2, 1));
    CHECK_EQ(all.back(), ip(192, 0, 2, 254));
  }
  bool hasBox = false;
  bool ascending = true;
  for (size_t i = 0; i < all.size(); ++i) {
    hasBox = hasBox || all[i] == kBox;
    if (i > 0) ascending = ascending && all[i] > all[i - 1];
  }
  CHECK(!hasBox);
  CHECK(ascending);
}

TEST(sweep_batches_are_full_until_the_last) {
  SweepPlan plan(kBox, kMask24);
  uint32_t buf[8];
  size_t batches = 0;
  size_t last = 0;
  for (size_t n; (n = plan.next(buf, 8)) > 0;) {
    if (last != 0) CHECK_EQ(last, 8u);  // every batch before this one was full
    last = n;
    ++batches;
  }
  CHECK_EQ(batches, 32u);  // 253 = 31 * 8 + 5
  CHECK_EQ(last, 5u);
}

TEST(sweep_restart_starts_over) {
  SweepPlan plan(kBox, kMask24);
  drain(plan, 8);
  uint32_t buf[8];
  CHECK_EQ(plan.next(buf, 8), 0u);
  plan.restart();
  CHECK_EQ(plan.next(buf, 8), 8u);
  CHECK_EQ(buf[0], ip(192, 0, 2, 1));
}

TEST(sweep_a_bigger_subnet_is_cut_to_the_boxs_24) {
  SweepPlan plan(ip(192, 0, 2, 50), 0xFFFF0000u);
  CHECK_EQ(plan.size(), 253u);
  const std::vector<uint32_t> all = drain(plan, 16);
  CHECK_EQ(all.size(), 253u);
  if (!all.empty()) {
    CHECK_EQ(all.front(), ip(192, 0, 2, 1));
    CHECK_EQ(all.back(), ip(192, 0, 2, 254));
  }
}

TEST(sweep_a_small_subnet_covers_only_its_hosts) {
  // 192.0.2.48/29: hosts .49 to .54; the box is .50.
  SweepPlan plan(kBox, 0xFFFFFFF8u);
  CHECK_EQ(plan.size(), 5u);
  const std::vector<uint32_t> all = drain(plan, 8);
  CHECK_EQ(all.size(), 5u);
  if (all.size() == 5) {
    CHECK_EQ(all[0], ip(192, 0, 2, 49));
    CHECK_EQ(all[1], ip(192, 0, 2, 51));
    CHECK_EQ(all[4], ip(192, 0, 2, 54));
  }
}

TEST(sweep_is_empty_when_it_makes_no_sense) {
  uint32_t buf[8];
  SweepPlan badMask(kBox, 0xFF00FF00u);
  CHECK_EQ(badMask.size(), 0u);
  CHECK_EQ(badMask.next(buf, 8), 0u);
  SweepPlan slash31(kBox, 0xFFFFFFFEu);
  CHECK_EQ(slash31.size(), 0u);
  SweepPlan slash32(kBox, 0xFFFFFFFFu);
  CHECK_EQ(slash32.size(), 0u);
  SweepPlan onNetwork(ip(192, 0, 2, 0), kMask24);
  CHECK_EQ(onNetwork.size(), 0u);
  CHECK_EQ(onNetwork.next(buf, 8), 0u);
  SweepPlan onBroadcast(ip(192, 0, 2, 255), kMask24);
  CHECK_EQ(onBroadcast.size(), 0u);
}

TEST(sweep_ends_cleanly_at_the_top_of_the_address_space) {
  // 223.255.255.0/24 with the box at .1: the last host is 223.255.255.254.
  SweepPlan plan(ip(223, 255, 255, 1), kMask24);
  const std::vector<uint32_t> all = drain(plan, 8);
  CHECK_EQ(all.size(), 253u);
  if (!all.empty()) CHECK_EQ(all.back(), ip(223, 255, 255, 254));
}

TEST(pc_ip_on_the_boxs_subnet_is_ok) {
  CHECK(checkPcIp(ip(192, 0, 2, 10), kBox, kMask24) == PcIpProblem::kNone);
}

TEST(pc_ip_problems_are_named) {
  CHECK(checkPcIp(ip(192, 0, 2, 10), 0, 0) == PcIpProblem::kNoSubnet);
  CHECK(checkPcIp(ip(0, 0, 0, 0), kBox, kMask24) == PcIpProblem::kReserved);
  CHECK(checkPcIp(ip(127, 0, 0, 1), kBox, kMask24) == PcIpProblem::kReserved);
  CHECK(checkPcIp(ip(224, 0, 0, 1), kBox, kMask24) == PcIpProblem::kReserved);
  CHECK(checkPcIp(ip(255, 255, 255, 255), kBox, kMask24) == PcIpProblem::kReserved);
  CHECK(checkPcIp(ip(198, 51, 100, 10), kBox, kMask24) == PcIpProblem::kNotInSubnet);
  CHECK(checkPcIp(ip(192, 0, 2, 0), kBox, kMask24) == PcIpProblem::kNetworkOrBroadcast);
  CHECK(checkPcIp(ip(192, 0, 2, 255), kBox, kMask24) == PcIpProblem::kNetworkOrBroadcast);
  CHECK(checkPcIp(kBox, kBox, kMask24) == PcIpProblem::kBoxItself);
  CHECK_EQ(std::string(rw::pcIpProblemName(PcIpProblem::kNone)), "ok");
  CHECK_EQ(std::string(rw::pcIpProblemName(PcIpProblem::kNotInSubnet)), "not_in_subnet");
  CHECK_EQ(std::string(rw::pcIpProblemName(PcIpProblem::kNoSubnet)), "no_wifi");
}

TEST(pc_ip_a_bad_box_mask_counts_as_no_subnet) {
  CHECK(checkPcIp(ip(192, 0, 2, 10), kBox, 0xFF00FF00u) == PcIpProblem::kNoSubnet);
}
