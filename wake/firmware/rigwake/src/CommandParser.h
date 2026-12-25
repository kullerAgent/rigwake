#pragma once

#include <cstddef>
#include <cstdint>
#include <string>

#include "Types.h"

namespace rw {

constexpr size_t kMaxCommandBytes = 512;

// A command message from the app, checked for shape only.
struct Command {
  CommandKind kind = CommandKind::kStatus;
  int64_t t = 0;          // Unix seconds
  std::string nonce;      // 16 lowercase hex characters
  std::string signature;  // 64 lowercase hex characters
};

enum class ParseError : uint8_t { kNone, kTooLong, kNotJson, kVersion, kKind, kTime, kNonce, kSignature };

// "none", "too_long", "not_json", "version", "kind", "time", "nonce" or
// "signature", for logs.
const char* parseErrorName(ParseError error);

// Parses one command message of at most kMaxCommandBytes bytes, for example
//   {"v":1,"c":"on","t":1731530000,"n":"9f2c4e1a0b7d3c58","s":"<64 hex>"}
// `v` and `t` must be JSON integers, `n` and `s` lowercase hex. Other fields are
// ignored. CommandGate checks the signature and the time.
ParseError parseCommand(const std::string& text, Command& out);

}  // namespace rw
