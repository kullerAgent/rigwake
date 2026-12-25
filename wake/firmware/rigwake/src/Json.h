#pragma once

#include <cstddef>
#include <cstdint>
#include <string>
#include <vector>

namespace rw {

enum class JsonType : uint8_t { kString, kInteger, kBool, kNull, kOther };

// One top-level field of a JSON object.
struct JsonField {
  std::string key;
  JsonType type = JsonType::kOther;
  std::string text;      // kString: the decoded string
  int64_t integer = 0;   // kInteger
  bool boolean = false;  // kBool
};

constexpr size_t kJsonMaxFields = 24;
constexpr int kJsonMaxDepth = 8;

// Parses text that is exactly one JSON object, with optional whitespace around
// it, into its top-level fields. Nested objects and arrays, and numbers that
// aren't integers of at most 18 digits, are syntax-checked and reported as
// kOther. Returns false, with `fields` empty, for malformed JSON, a repeated
// top-level key, more than kJsonMaxFields fields, nesting deeper than
// kJsonMaxDepth (the top-level object is level 0), an escaped NUL (\u then
// 0000) or a lone surrogate. Repeats inside nested values aren't checked,
// because nested values are never read. The NUL ban also keeps key matching
// sound: findJsonField takes a C string, which would stop at a NUL.
//
// It does NOT check that strings are valid UTF-8, and escapes like \n (or \u
// then 0001) can put control characters into decoded strings. It has no length limit of
// its own: callers cap the input's length first.
bool parseJsonObject(const std::string& text, std::vector<JsonField>& fields);

// The field called `key`, or nullptr.
const JsonField* findJsonField(const std::vector<JsonField>& fields, const char* key);

}  // namespace rw
