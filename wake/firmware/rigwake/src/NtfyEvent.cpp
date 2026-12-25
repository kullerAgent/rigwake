#include "NtfyEvent.h"

#include <vector>

#include "Json.h"

namespace rw {

bool parseNtfyEvent(const std::string& line, NtfyEvent& out) {
  std::vector<JsonField> fields;
  if (!parseJsonObject(line, fields)) return false;
  const JsonField* event = findJsonField(fields, "event");
  const JsonField* id = findJsonField(fields, "id");
  if (event == nullptr || event->type != JsonType::kString) return false;
  if (id == nullptr || id->type != JsonType::kString) return false;

  NtfyEvent parsed;
  if (event->text == "open") {
    parsed.type = NtfyEventType::kOpen;
  } else if (event->text == "keepalive") {
    parsed.type = NtfyEventType::kKeepalive;
  } else if (event->text == "message") {
    const JsonField* message = findJsonField(fields, "message");
    if (message == nullptr || message->type != JsonType::kString) return false;
    parsed.type = NtfyEventType::kMessage;
    // Only a message's id is kept, so only a message id can end up in "since=".
    parsed.id = id->text;
    parsed.message = message->text;
  } else {
    parsed.type = NtfyEventType::kOther;
  }
  out = parsed;
  return true;
}

}  // namespace rw
