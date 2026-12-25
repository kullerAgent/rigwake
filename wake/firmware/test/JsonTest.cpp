#include <string>
#include <vector>

#include "Json.h"
#include "TinyTest.h"

using rw::JsonField;
using rw::JsonType;

namespace {

bool parses(const std::string& text) {
  std::vector<JsonField> fields;
  return rw::parseJsonObject(text, fields);
}

// The field called `key`. If it's missing, the check fails and an empty kOther
// field comes back, so the test carries on instead of crashing.
JsonField get(const std::vector<JsonField>& fields, const char* key) {
  const JsonField* field = rw::findJsonField(fields, key);
  CHECK(field != nullptr);
  return field != nullptr ? *field : JsonField{};
}

// A JSON \u escape: a backslash, "u", then the 4 hex digits. Built at run time
// so the source file stays plain ASCII.
std::string u(const char* hex4) { return std::string(1, '\\') + "u" + hex4; }

// {"k0":1,"k1":1,...} with `count` fields.
std::string objectWith(int count) {
  std::string text = "{";
  for (int i = 0; i < count; ++i) {
    if (i > 0) text += ",";
    text += "\"k" + std::to_string(i) + "\":1";
  }
  return text + "}";
}

}  // namespace

TEST(json_reads_flat_fields) {
  std::vector<JsonField> fields;
  CHECK(rw::parseJsonObject(R"({"s":"hi","i":-42,"t":true,"f":false,"z":null})", fields));
  CHECK_EQ(fields.size(), 5);
  const JsonField s = get(fields, "s");
  CHECK(s.type == JsonType::kString && s.text == "hi");
  const JsonField i = get(fields, "i");
  CHECK(i.type == JsonType::kInteger && i.integer == -42);
  const JsonField t = get(fields, "t");
  CHECK(t.type == JsonType::kBool && t.boolean);
  const JsonField f = get(fields, "f");
  CHECK(f.type == JsonType::kBool && !f.boolean);
  CHECK(get(fields, "z").type == JsonType::kNull);
  CHECK(rw::findJsonField(fields, "missing") == nullptr);
}

TEST(json_allows_whitespace_and_empty_object) {
  std::vector<JsonField> fields;
  CHECK(rw::parseJsonObject(" \r\n\t{ \"a\" : 1 , \"b\" : \"x\" }\n", fields));
  CHECK_EQ(fields.size(), 2);
  CHECK(rw::parseJsonObject("{}", fields));
  CHECK_EQ(fields.size(), 0);
}

TEST(json_skips_nested_values) {
  std::vector<JsonField> fields;
  CHECK(rw::parseJsonObject(R"({"tags":["a",{"b":[1,2.5,null]}],"o":{"x":{"y":true}},"after":7})", fields));
  CHECK_EQ(fields.size(), 3);
  CHECK(get(fields, "tags").type == JsonType::kOther);
  CHECK(get(fields, "o").type == JsonType::kOther);
  CHECK_EQ(get(fields, "after").integer, 7);
  CHECK(rw::parseJsonObject(R"({"a":[],"b":{}})", fields));
}

TEST(json_decodes_escapes) {
  std::vector<JsonField> fields;
  // \u escapes give 1-, 2-, 3- and 4-byte UTF-8 (the last from a surrogate pair),
  // with hex digits in both cases.
  const std::string text = R"({"s":"q\" b\\ s\/ \b\f\n\r\t e)" + u("0041") + u("00e9") + u("20AC") +
                           " g" + u("D83D") + u("de00") + "\"}";
  CHECK(rw::parseJsonObject(text, fields));
  CHECK_EQ(get(fields, "s").text, "q\" b\\ s/ \b\f\n\r\t eA\xc3\xa9\xe2\x82\xac g\xf0\x9f\x98\x80");
  // Raw UTF-8 bytes pass through as they are.
  CHECK(rw::parseJsonObject("{\"s\":\"\xc3\xa9\"}", fields));
  CHECK_EQ(get(fields, "s").text, "\xc3\xa9");
}

TEST(json_reads_integers_and_marks_other_numbers) {
  std::vector<JsonField> fields;
  CHECK(rw::parseJsonObject(R"({"a":0,"b":1731530000,"c":-0,"d":1.5,"e":2e3,"f":123456789012345678,"g":1234567890123456789})",
                            fields));
  CHECK(get(fields, "a").type == JsonType::kInteger);
  CHECK_EQ(get(fields, "b").integer, 1731530000);
  CHECK(get(fields, "c").type == JsonType::kInteger);
  CHECK_EQ(get(fields, "c").integer, 0);
  CHECK(get(fields, "d").type == JsonType::kOther);
  CHECK(get(fields, "e").type == JsonType::kOther);
  CHECK_EQ(get(fields, "f").integer, 123456789012345678);
  CHECK(get(fields, "g").type == JsonType::kOther);
}

TEST(json_rejects_malformed_text) {
  CHECK(!parses(""));
  CHECK(!parses("[]"));
  CHECK(!parses("{"));
  CHECK(!parses("{\"a\":1"));
  CHECK(!parses("{\"a\":1,}"));
  CHECK(!parses("{a:1}"));
  CHECK(!parses("{\"a\" 1}"));
  CHECK(!parses("{\"a\":1} x"));
  CHECK(!parses("{\"a\":01}"));
  CHECK(!parses("{\"a\":-}"));
  CHECK(!parses("{\"a\":1.}"));
  CHECK(!parses("{\"a\":1e}"));
  CHECK(!parses("{\"a\":tru}"));
  CHECK(!parses("{\"a\":\"x}"));
  CHECK(!parses("{\"a\":[1,]}"));
  CHECK(!parses("{\"a\":{\"b\"}}"));
}

TEST(json_rejects_bad_strings) {
  CHECK(!parses("{\"a\":\"tab\there\"}"));
  CHECK(!parses(R"({"a":"\x"})"));
  CHECK(!parses(R"({"a":"\u12"})"));
  CHECK(!parses("{\"a\":\"" + u("0000") + "\"}"));   // an escaped NUL
  CHECK(!parses("{\"a\":\"" + u("de00") + "\"}"));   // a low surrogate alone
  CHECK(!parses("{\"a\":\"" + u("d83d") + "\"}"));   // a high surrogate alone
  CHECK(!parses("{\"a\":\"" + u("d83d") + "A\"}"));  // a high surrogate, then not a low one
  // The text ends inside an escape.
  CHECK(!parses("{\"a\":\"" + u("12")));
  CHECK(!parses("{\"a\":\"" + u("D83D") + "\\"));
}

TEST(json_rejects_repeated_keys) {
  CHECK(!parses(R"({"a":1,"a":2})"));
  CHECK(!parses("{\"a\":1,\"" + u("0061") + "\":2}"));  // the second "a" spelled with an escape
}

TEST(json_limits_fields_and_depth) {
  CHECK(parses(objectWith(24)));
  CHECK(!parses(objectWith(25)));
  CHECK(parses(R"({"a":[[[[[[[[1]]]]]]]]})"));     // 8 levels below the top object
  CHECK(!parses(R"({"a":[[[[[[[[[1]]]]]]]]]})"));  // 9 levels
}

TEST(json_failure_leaves_fields_empty) {
  std::vector<JsonField> fields;
  CHECK(!rw::parseJsonObject(R"({"a":1,"b":})", fields));
  CHECK_EQ(fields.size(), 0);
}
