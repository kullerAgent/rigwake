#include "CommandParser.h"

#include <vector>

#include "Json.h"
#include "Text.h"

namespace rw {

const char* parseErrorName(ParseError error) {
  switch (error) {
    case ParseError::kNone: return "none";
    case ParseError::kTooLong: return "too_long";
    case ParseError::kNotJson: return "not_json";
    case ParseError::kVersion: return "version";
    case ParseError::kKind: return "kind";
    case ParseError::kTime: return "time";
    case ParseError::kNonce: return "nonce";
    case ParseError::kSignature: return "signature";
  }
  return "?";
}

ParseError parseCommand(const std::string& text, Command& out) {
  if (text.size() > kMaxCommandBytes) return ParseError::kTooLong;
  std::vector<JsonField> fields;
  if (!parseJsonObject(text, fields)) return ParseError::kNotJson;

  const JsonField* v = findJsonField(fields, "v");
  if (v == nullptr || v->type != JsonType::kInteger || v->integer != 1) return ParseError::kVersion;

  const JsonField* c = findJsonField(fields, "c");
  if (c == nullptr || c->type != JsonType::kString) return ParseError::kKind;
  CommandKind kind = CommandKind::kStatus;
  if (c->text == "status") {
    kind = CommandKind::kStatus;
  } else if (c->text == "on") {
    kind = CommandKind::kOn;
  } else if (c->text == "off") {
    kind = CommandKind::kOff;
  } else {
    return ParseError::kKind;
  }

  const JsonField* t = findJsonField(fields, "t");
  if (t == nullptr || t->type != JsonType::kInteger || t->integer <= 0) return ParseError::kTime;

  const JsonField* n = findJsonField(fields, "n");
  if (n == nullptr || n->type != JsonType::kString || !isLowerHex(n->text, kNonceHexChars)) {
    return ParseError::kNonce;
  }

  const JsonField* s = findJsonField(fields, "s");
  if (s == nullptr || s->type != JsonType::kString || !isLowerHex(s->text, kSignatureHexChars)) {
    return ParseError::kSignature;
  }

  out.kind = kind;
  out.t = t->integer;
  out.nonce = n->text;
  out.signature = s->text;
  return ParseError::kNone;
}

}  // namespace rw
