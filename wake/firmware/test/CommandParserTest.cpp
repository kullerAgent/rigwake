#include <string>

#include "CommandParser.h"
#include "Signer.h"
#include "TestVectors.h"
#include "TinyTest.h"

using rw::Command;
using rw::ParseError;

namespace {

const std::string kSig(64, 'a');

// A command object built from five "key":value parts.
std::string commandWith(const std::string& v, const std::string& c, const std::string& t, const std::string& n,
                        const std::string& s) {
  return "{" + v + "," + c + "," + t + "," + n + "," + s + "}";
}

ParseError parse(const std::string& text) {
  Command command;
  return rw::parseCommand(text, command);
}

// A JSON \u escape: a backslash, "u", then the 4 hex digits. Built at run time
// so the source file stays plain ASCII.
std::string u(const char* hex4) { return std::string(1, '\\') + "u" + hex4; }

const std::string kV = "\"v\":1";
const std::string kC = "\"c\":\"on\"";
const std::string kT = "\"t\":1731530000";
const std::string kN = "\"n\":\"0011223344556677\"";
const std::string kS = "\"s\":\"" + kSig + "\"";

}  // namespace

TEST(command_parser_reads_vectors) {
  for (const auto& v : rw::vectors::kCommandVectors) {
    Command command;
    CHECK(rw::parseCommand(v.json, command) == ParseError::kNone);
    CHECK_EQ(rw::Signer::commandText(command.kind, command.t, command.nonce), std::string(v.text));
    CHECK_EQ(command.signature, std::string(v.sigHex));
  }
}

TEST(command_parser_reads_each_kind) {
  Command command;
  CHECK(rw::parseCommand(commandWith(kV, "\"c\":\"status\"", kT, kN, kS), command) == ParseError::kNone);
  CHECK(command.kind == rw::CommandKind::kStatus);
  CHECK(rw::parseCommand(commandWith(kV, "\"c\":\"on\"", kT, kN, kS), command) == ParseError::kNone);
  CHECK(command.kind == rw::CommandKind::kOn);
  CHECK(rw::parseCommand(commandWith(kV, "\"c\":\"off\"", kT, kN, kS), command) == ParseError::kNone);
  CHECK(command.kind == rw::CommandKind::kOff);
  CHECK_EQ(command.t, 1731530000);
  CHECK_EQ(command.nonce, "0011223344556677");
  CHECK_EQ(command.signature, kSig);
}

TEST(command_parser_ignores_extra_fields_and_order) {
  CHECK(parse("{" + kS + "," + kN + ",\"x\":[1,2]," + kT + "," + kC + "," + kV + "}") == ParseError::kNone);
}

TEST(command_parser_rejects_a_repeated_field) {
  // The second "c" is spelled with an escape; it is still the same key.
  CHECK(parse("{" + kV + "," + kC + ",\"" + u("0063") + "\":\"off\"," + kT + "," + kN + "," + kS + "}") ==
        ParseError::kNotJson);
}

TEST(command_parser_names_each_missing_field) {
  CHECK(parse("{" + kV + "," + kT + "," + kN + "," + kS + "}") == ParseError::kKind);
  CHECK(parse("{" + kV + "," + kC + "," + kN + "," + kS + "}") == ParseError::kTime);
  CHECK(parse("{" + kV + "," + kC + "," + kT + "," + kS + "}") == ParseError::kNonce);
  CHECK(parse("{" + kV + "," + kC + "," + kT + "," + kN + "}") == ParseError::kSignature);
}

TEST(command_parser_rejects_bad_version) {
  CHECK(parse(commandWith("\"v\":2", kC, kT, kN, kS)) == ParseError::kVersion);
  CHECK(parse(commandWith("\"v\":\"1\"", kC, kT, kN, kS)) == ParseError::kVersion);
  CHECK(parse("{" + kC + "," + kT + "," + kN + "," + kS + "}") == ParseError::kVersion);
}

TEST(command_parser_rejects_bad_kind) {
  CHECK(parse(commandWith(kV, "\"c\":\"reboot\"", kT, kN, kS)) == ParseError::kKind);
  CHECK(parse(commandWith(kV, "\"c\":\"ON\"", kT, kN, kS)) == ParseError::kKind);
  CHECK(parse(commandWith(kV, "\"c\":1", kT, kN, kS)) == ParseError::kKind);
}

TEST(command_parser_rejects_bad_time) {
  CHECK(parse(commandWith(kV, kC, "\"t\":0", kN, kS)) == ParseError::kTime);
  CHECK(parse(commandWith(kV, kC, "\"t\":-5", kN, kS)) == ParseError::kTime);
  CHECK(parse(commandWith(kV, kC, "\"t\":1.5", kN, kS)) == ParseError::kTime);
  CHECK(parse(commandWith(kV, kC, "\"t\":\"1731530000\"", kN, kS)) == ParseError::kTime);
}

TEST(command_parser_rejects_bad_nonce) {
  CHECK(parse(commandWith(kV, kC, kT, "\"n\":\"001122334455667\"", kS)) == ParseError::kNonce);
  CHECK(parse(commandWith(kV, kC, kT, "\"n\":\"0011223344556677a\"", kS)) == ParseError::kNonce);
  CHECK(parse(commandWith(kV, kC, kT, "\"n\":\"00112233445566FF\"", kS)) == ParseError::kNonce);
  CHECK(parse(commandWith(kV, kC, kT, "\"n\":7", kS)) == ParseError::kNonce);
}

TEST(command_parser_rejects_bad_signature_shape) {
  CHECK(parse(commandWith(kV, kC, kT, kN, "\"s\":\"" + std::string(63, 'a') + "\"")) == ParseError::kSignature);
  CHECK(parse(commandWith(kV, kC, kT, kN, "\"s\":\"" + std::string(64, 'A') + "\"")) == ParseError::kSignature);
  CHECK(parse(commandWith(kV, kC, kT, kN, "\"s\":null")) == ParseError::kSignature);
}

TEST(command_parser_rejects_non_json_and_long_text) {
  CHECK(parse("on") == ParseError::kNotJson);
  CHECK(parse("") == ParseError::kNotJson);
  // A valid command padded to exactly the limit, then one byte over it.
  const std::string head = "{" + kV + "," + kC + "," + kT + "," + kN + "," + kS + ",\"pad\":\"";
  const std::string tail = "\"}";
  const std::string atLimit = head + std::string(rw::kMaxCommandBytes - head.size() - tail.size(), 'x') + tail;
  CHECK_EQ(atLimit.size(), rw::kMaxCommandBytes);
  CHECK(parse(atLimit) == ParseError::kNone);
  CHECK(parse(head + std::string(rw::kMaxCommandBytes - head.size() - tail.size() + 1, 'x') + tail) ==
        ParseError::kTooLong);
}

TEST(command_parser_error_names) {
  CHECK_EQ(std::string(rw::parseErrorName(ParseError::kNone)), "none");
  CHECK_EQ(std::string(rw::parseErrorName(ParseError::kTooLong)), "too_long");
  CHECK_EQ(std::string(rw::parseErrorName(ParseError::kNotJson)), "not_json");
  CHECK_EQ(std::string(rw::parseErrorName(ParseError::kVersion)), "version");
  CHECK_EQ(std::string(rw::parseErrorName(ParseError::kKind)), "kind");
  CHECK_EQ(std::string(rw::parseErrorName(ParseError::kTime)), "time");
  CHECK_EQ(std::string(rw::parseErrorName(ParseError::kNonce)), "nonce");
  CHECK_EQ(std::string(rw::parseErrorName(ParseError::kSignature)), "signature");
}
