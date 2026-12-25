#pragma once

#include <cstdint>
#include <string>

#include "Signer.h"
#include "Types.h"

namespace rw {

// Builds the signed status message the box publishes, for example
//   {"v":1,"pc":"asleep","ph":"idle","r":"","t":1731530003,"n":"<16 hex>","s":"<64 hex>"}
// Returns "" if the signer has no key, `nonce` isn't 16 lowercase hex
// characters, or signing fails, so an unsigned status is never published.
std::string buildStatus(const Signer& signer, PcState pc, Phase ph, Reason r, int64_t t, const std::string& nonce);

}  // namespace rw
