#pragma once

#include <cstdint>
#include <string>

namespace rw {

enum class NtfyEventType : uint8_t { kOpen, kKeepalive, kMessage, kOther };

// One line of ntfy's JSON stream (GET /<topic>/json).
struct NtfyEvent {
  NtfyEventType type = NtfyEventType::kOther;
  std::string id;       // kMessage only, for "since=<id>"; empty for every other event
  std::string message;  // kMessage: the published text, decoded
};

// Parses one stream line. Returns false unless the line is a JSON object with
// string "event" and "id" fields, plus a string "message" for message events.
// `id` is filled for message events only, so a caller can't store an open or
// keepalive id for "since=". On failure `out` is left untouched.
bool parseNtfyEvent(const std::string& line, NtfyEvent& out);

}  // namespace rw
