#pragma once

#include <cstddef>
#include <cstdint>

namespace rw {

// IPv4 addresses here are 32-bit numbers in host order: a.b.c.d is
// a << 24 | b << 16 | c << 8 | d.
uint32_t ipv4FromBytes(const uint8_t* b4);
void ipv4ToBytes(uint32_t ip, uint8_t* b4);

// True for a netmask whose one-bits are contiguous from the top, /0 to /32.
bool isNetmask(uint32_t mask);

// The addresses an ARP sweep asks about (spec "Checking the PC"): every host
// address of the box's subnet except the box's own, in ascending order. A
// subnet bigger than /24 is cut to the /24 that holds the box, so a sweep stays
// within its time budget. Empty for a bad mask, a /31 or /32, or a box address
// that is its subnet's network or broadcast address.
class SweepPlan {
 public:
  SweepPlan(uint32_t boxIp, uint32_t netmask);

  // How many addresses the sweep covers.
  size_t size() const { return count_; }

  // Puts the next up to `max` addresses into `out`, and returns how many.
  // 0 once the sweep is done.
  size_t next(uint32_t* out, size_t max);

  // Starts the sweep over.
  void restart() { cursor_ = first_; }

 private:
  uint32_t box_ = 0;
  uint32_t first_ = 0;
  uint32_t last_ = 0;  // inclusive
  uint32_t cursor_ = 1;
  size_t count_ = 0;
};

enum class PcIpProblem : uint8_t {
  kNone,
  kNoSubnet,            // the box isn't on Wi-Fi, so its subnet is unknown
  kReserved,            // 0.0.0.0/8, 127.0.0.0/8, or 224.0.0.0 and above
  kNotInSubnet,         // not on the box's subnet
  kNetworkOrBroadcast,  // the subnet's network or broadcast address
  kBoxItself,           // the box's own address
};

// "ok", "no_wifi", "reserved", "not_in_subnet", "network_or_broadcast" or "box_itself".
const char* pcIpProblemName(PcIpProblem problem);

// Whether `ip` can be the PC's fixed address (`set pcip`), given the box's
// address and netmask (0 and 0 when it isn't on Wi-Fi).
PcIpProblem checkPcIp(uint32_t ip, uint32_t boxIp, uint32_t netmask);

}  // namespace rw
