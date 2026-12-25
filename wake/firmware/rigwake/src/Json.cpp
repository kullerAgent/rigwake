#include "Json.h"

#include <utility>

namespace rw {
namespace {

// A strict reader for one JSON object (RFC 8259), keeping only what RigWake needs.
class Reader {
 public:
  explicit Reader(const std::string& text) : s_(text) {}

  bool readObject(std::vector<JsonField>& fields) {
    skipSpace();
    if (!take('{')) return false;
    skipSpace();
    if (take('}')) return atEndAfterSpace();
    while (true) {
      JsonField field;
      skipSpace();
      if (!readString(field.key)) return false;
      if (hasKey(fields, field.key)) return false;
      skipSpace();
      if (!take(':')) return false;
      skipSpace();
      if (!readValue(field, 1)) return false;
      if (fields.size() >= kJsonMaxFields) return false;
      fields.push_back(std::move(field));
      skipSpace();
      if (take(',')) continue;
      if (take('}')) return atEndAfterSpace();
      return false;
    }
  }

 private:
  // Compares whole std::strings, so a key can't be cut short at a NUL.
  static bool hasKey(const std::vector<JsonField>& fields, const std::string& key) {
    for (const JsonField& field : fields) {
      if (field.key == key) return true;
    }
    return false;
  }

  bool atEnd() const { return pos_ >= s_.size(); }
  char peek() const { return atEnd() ? '\0' : s_[pos_]; }

  bool take(char c) {
    if (atEnd() || s_[pos_] != c) return false;
    ++pos_;
    return true;
  }

  void skipSpace() {
    while (!atEnd() && (s_[pos_] == ' ' || s_[pos_] == '\t' || s_[pos_] == '\n' || s_[pos_] == '\r')) ++pos_;
  }

  bool atEndAfterSpace() {
    skipSpace();
    return atEnd();
  }

  bool takeWord(const char* word) {
    for (const char* p = word; *p != '\0'; ++p) {
      if (!take(*p)) return false;
    }
    return true;
  }

  bool readValue(JsonField& field, int depth) {
    const char c = peek();
    if (c == '{' || c == '[') {
      field.type = JsonType::kOther;
      return skipContainer(depth);
    }
    return readScalar(field);
  }

  bool readScalar(JsonField& field) {
    const char c = peek();
    if (c == '"') {
      field.type = JsonType::kString;
      return readString(field.text);
    }
    if (c == 't') {
      field.type = JsonType::kBool;
      field.boolean = true;
      return takeWord("true");
    }
    if (c == 'f') {
      field.type = JsonType::kBool;
      field.boolean = false;
      return takeWord("false");
    }
    if (c == 'n') {
      field.type = JsonType::kNull;
      return takeWord("null");
    }
    if (c == '-' || (c >= '0' && c <= '9')) return readNumber(field);
    return false;
  }

  // Skips a nested object or array that starts at pos_, checking its syntax.
  bool skipContainer(int depth) {
    if (depth > kJsonMaxDepth) return false;
    const bool object = take('{');
    if (!object && !take('[')) return false;
    const char close = object ? '}' : ']';
    skipSpace();
    if (take(close)) return true;
    while (true) {
      skipSpace();
      if (object) {
        std::string ignoredKey;
        if (!readString(ignoredKey)) return false;
        skipSpace();
        if (!take(':')) return false;
        skipSpace();
      }
      JsonField ignored;
      const char c = peek();
      if (c == '{' || c == '[') {
        if (!skipContainer(depth + 1)) return false;
      } else if (!readScalar(ignored)) {
        return false;
      }
      skipSpace();
      if (take(',')) continue;
      return take(close);
    }
  }

  bool readString(std::string& out) {
    out.clear();
    if (!take('"')) return false;
    while (!atEnd()) {
      const char c = s_[pos_++];
      if (c == '"') return true;
      if (static_cast<unsigned char>(c) < 0x20) return false;
      if (c != '\\') {
        out += c;
        continue;
      }
      if (atEnd()) return false;
      const char escape = s_[pos_++];
      switch (escape) {
        case '"': out += '"'; break;
        case '\\': out += '\\'; break;
        case '/': out += '/'; break;
        case 'b': out += '\b'; break;
        case 'f': out += '\f'; break;
        case 'n': out += '\n'; break;
        case 'r': out += '\r'; break;
        case 't': out += '\t'; break;
        case 'u':
          if (!readUnicodeEscape(out)) return false;
          break;
        default: return false;
      }
    }
    return false;  // no closing quote
  }

  bool readHex4(uint32_t& value) {
    if (s_.size() - pos_ < 4) return false;
    value = 0;
    for (int i = 0; i < 4; ++i) {
      const char c = s_[pos_++];
      uint32_t digit = 0;
      if (c >= '0' && c <= '9') {
        digit = static_cast<uint32_t>(c - '0');
      } else if (c >= 'a' && c <= 'f') {
        digit = static_cast<uint32_t>(c - 'a' + 10);
      } else if (c >= 'A' && c <= 'F') {
        digit = static_cast<uint32_t>(c - 'A' + 10);
      } else {
        return false;
      }
      value = (value << 4) | digit;
    }
    return true;
  }

  // After "\u": one escape, or a surrogate pair of two. Appends UTF-8.
  bool readUnicodeEscape(std::string& out) {
    uint32_t code = 0;
    if (!readHex4(code)) return false;
    if (code >= 0xDC00 && code <= 0xDFFF) return false;  // a lone low surrogate
    if (code >= 0xD800 && code <= 0xDBFF) {
      uint32_t low = 0;
      if (!take('\\') || !take('u') || !readHex4(low)) return false;
      if (low < 0xDC00 || low > 0xDFFF) return false;
      code = 0x10000 + ((code - 0xD800) << 10) + (low - 0xDC00);
    }
    if (code == 0) return false;
    if (code < 0x80) {
      out += static_cast<char>(code);
    } else if (code < 0x800) {
      out += static_cast<char>(0xC0 | (code >> 6));
      out += static_cast<char>(0x80 | (code & 0x3F));
    } else if (code < 0x10000) {
      out += static_cast<char>(0xE0 | (code >> 12));
      out += static_cast<char>(0x80 | ((code >> 6) & 0x3F));
      out += static_cast<char>(0x80 | (code & 0x3F));
    } else {
      out += static_cast<char>(0xF0 | (code >> 18));
      out += static_cast<char>(0x80 | ((code >> 12) & 0x3F));
      out += static_cast<char>(0x80 | ((code >> 6) & 0x3F));
      out += static_cast<char>(0x80 | (code & 0x3F));
    }
    return true;
  }

  bool readDigits() {
    const size_t start = pos_;
    while (peek() >= '0' && peek() <= '9') ++pos_;
    return pos_ > start;
  }

  bool readNumber(JsonField& field) {
    const bool negative = take('-');
    const size_t digitsStart = pos_;
    if (peek() == '0') {
      ++pos_;
    } else if (peek() >= '1' && peek() <= '9') {
      readDigits();
    } else {
      return false;
    }
    const size_t digitsEnd = pos_;
    bool integer = true;
    if (take('.')) {
      integer = false;
      if (!readDigits()) return false;
    }
    if (peek() == 'e' || peek() == 'E') {
      integer = false;
      ++pos_;
      if (peek() == '+' || peek() == '-') ++pos_;
      if (!readDigits()) return false;
    }
    if (!integer || digitsEnd - digitsStart > 18) {
      field.type = JsonType::kOther;
      return true;
    }
    int64_t value = 0;
    for (size_t i = digitsStart; i < digitsEnd; ++i) value = value * 10 + (s_[i] - '0');
    field.type = JsonType::kInteger;
    field.integer = negative ? -value : value;
    return true;
  }

  const std::string& s_;
  size_t pos_ = 0;
};

}  // namespace

bool parseJsonObject(const std::string& text, std::vector<JsonField>& fields) {
  fields.clear();
  Reader reader(text);
  if (reader.readObject(fields)) return true;
  fields.clear();
  return false;
}

const JsonField* findJsonField(const std::vector<JsonField>& fields, const char* key) {
  for (const JsonField& field : fields) {
    if (field.key == key) return &field;
  }
  return nullptr;
}

}  // namespace rw
