#pragma once

#include <array>
#include <cstddef>
#include <string>

namespace rw {

// Remembers the nonces of the last kCapacity accepted commands. It lives in RAM,
// so it is empty after a restart; CommandGate's first-sync rule covers that.
class NonceCache {
 public:
  static constexpr size_t kCapacity = 64;

  bool contains(const std::string& nonce) const;

  // Adds `nonce`. When the cache is full, the oldest nonce is forgotten.
  void remember(const std::string& nonce);

  size_t size() const { return count_; }

 private:
  std::array<std::string, kCapacity> items_;
  size_t next_ = 0;
  size_t count_ = 0;
};

}  // namespace rw
