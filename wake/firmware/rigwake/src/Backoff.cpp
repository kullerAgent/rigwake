#include "Backoff.h"

namespace rw {

bool Backoff::waited(uint32_t nowMs) const {
  // Unsigned subtraction survives millis() wrapping.
  return static_cast<uint32_t>(nowMs - waitStartMs_) >= waitMs_;
}

bool Backoff::ready(uint32_t nowMs) const { return !waiting_ || waited(nowMs); }

bool Backoff::rateLimited(uint32_t nowMs) const { return waiting_ && limited_ && !waited(nowMs); }

void Backoff::connected(uint32_t nowMs) {
  waiting_ = false;
  limited_ = false;
  up_ = true;
  upSinceMs_ = nowMs;
}

void Backoff::failed(uint32_t nowMs) {
  if (up_ && static_cast<uint32_t>(nowMs - upSinceMs_) >= kStableMs) nextMs_ = kFirstMs;
  up_ = false;
  waiting_ = true;
  limited_ = false;
  waitStartMs_ = nowMs;
  waitMs_ = nextMs_;
  nextMs_ = nextMs_ >= kMaxMs / 2 ? kMaxMs : nextMs_ * 2;
}

void Backoff::limited(uint32_t nowMs) {
  up_ = false;
  waiting_ = true;
  limited_ = true;
  waitStartMs_ = nowMs;
  waitMs_ = kRateLimitedMs;
}

void Backoff::reset() { *this = Backoff(); }

}  // namespace rw
