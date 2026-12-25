#include "NonceCache.h"

namespace rw {

bool NonceCache::contains(const std::string& nonce) const {
  for (size_t i = 0; i < count_; ++i) {
    if (items_[i] == nonce) return true;
  }
  return false;
}

void NonceCache::remember(const std::string& nonce) {
  items_[next_] = nonce;
  next_ = (next_ + 1) % kCapacity;
  if (count_ < kCapacity) ++count_;
}

}  // namespace rw
