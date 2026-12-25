#include "ProbePlan.h"

namespace rw {

uint32_t ipv4FromBytes(const uint8_t* b4) {
  return static_cast<uint32_t>(b4[0]) << 24 | static_cast<uint32_t>(b4[1]) << 16 |
         static_cast<uint32_t>(b4[2]) << 8 | b4[3];
}

void ipv4ToBytes(uint32_t ip, uint8_t* b4) {
  b4[0] = static_cast<uint8_t>(ip >> 24);
  b4[1] = static_cast<uint8_t>(ip >> 16);
  b4[2] = static_cast<uint8_t>(ip >> 8);
  b4[3] = static_cast<uint8_t>(ip);
}

bool isNetmask(uint32_t mask) {
  // The inverted mask must be of the form 0...01...1, so adding 1 makes a power of two.
  const uint32_t inverted = ~mask;
  return (inverted & (inverted + 1)) == 0;
}

SweepPlan::SweepPlan(uint32_t boxIp, uint32_t netmask) : box_(boxIp) {
  if (!isNetmask(netmask)) return;
  const uint32_t mask = netmask < 0xFFFFFF00u ? 0xFFFFFF00u : netmask;  // at most a /24
  if (mask == 0xFFFFFFFFu || mask == 0xFFFFFFFEu) return;               // no room for hosts
  const uint32_t network = boxIp & mask;
  const uint32_t broadcast = network | ~mask;
  if (boxIp == network || boxIp == broadcast) return;
  first_ = network + 1;
  last_ = broadcast - 1;
  cursor_ = first_;
  count_ = last_ - first_;  // all hosts but the box: (last - first + 1) - 1
}

size_t SweepPlan::next(uint32_t* out, size_t max) {
  size_t n = 0;
  while (count_ > 0 && n < max && cursor_ <= last_ && cursor_ >= first_) {
    const uint32_t ip = cursor_;
    // Stop cleanly at the end, even when last_ is the highest address.
    cursor_ = ip == last_ ? 0 : ip + 1;
    if (ip != box_) out[n++] = ip;
  }
  return n;
}

const char* pcIpProblemName(PcIpProblem problem) {
  switch (problem) {
    case PcIpProblem::kNone: return "ok";
    case PcIpProblem::kNoSubnet: return "no_wifi";
    case PcIpProblem::kReserved: return "reserved";
    case PcIpProblem::kNotInSubnet: return "not_in_subnet";
    case PcIpProblem::kNetworkOrBroadcast: return "network_or_broadcast";
    case PcIpProblem::kBoxItself: return "box_itself";
  }
  return "?";
}

PcIpProblem checkPcIp(uint32_t ip, uint32_t boxIp, uint32_t netmask) {
  const uint32_t top = ip >> 24;
  if (top == 0 || top == 127 || top >= 224) return PcIpProblem::kReserved;
  if (boxIp == 0 || !isNetmask(netmask) || netmask == 0) return PcIpProblem::kNoSubnet;
  if ((ip & netmask) != (boxIp & netmask)) return PcIpProblem::kNotInSubnet;
  if ((ip & ~netmask) == 0 || (ip | netmask) == 0xFFFFFFFFu) return PcIpProblem::kNetworkOrBroadcast;
  if (ip == boxIp) return PcIpProblem::kBoxItself;
  return PcIpProblem::kNone;
}

}  // namespace rw
