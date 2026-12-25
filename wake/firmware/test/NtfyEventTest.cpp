#include <string>

#include "CommandParser.h"
#include "NtfyEvent.h"
#include "TinyTest.h"

using rw::NtfyEvent;
using rw::NtfyEventType;

TEST(ntfy_reads_open_and_keepalive) {
  // Their ids are dropped: only a message id may be stored for "since=".
  NtfyEvent event;
  event.id = "old";
  CHECK(rw::parseNtfyEvent(R"({"id":"aB3dE5gH7j","time":1731530000,"event":"open","topic":"rw-x"})", event));
  CHECK(event.type == NtfyEventType::kOpen);
  CHECK_EQ(event.id, "");
  event.id = "old";
  CHECK(rw::parseNtfyEvent(R"({"id":"kL9mN1pQ3r","time":1731530045,"event":"keepalive","topic":"rw-x"})", event));
  CHECK(event.type == NtfyEventType::kKeepalive);
  CHECK_EQ(event.id, "");
}

TEST(ntfy_reads_a_message_with_a_command_inside) {
  const std::string line =
      R"({"id":"sT5uV7wX9y","time":1731530060,"expires":1731573260,"event":"message","topic":"rw-x",)"
      R"("message":"{\"v\":1,\"c\":\"on\",\"t\":1731530060,\"n\":\"0011223344556677\",\"s\":\")" +
      std::string(64, 'a') + R"(\"}","tags":["x"],"priority":3})";
  NtfyEvent event;
  CHECK(rw::parseNtfyEvent(line, event));
  CHECK(event.type == NtfyEventType::kMessage);
  CHECK_EQ(event.id, "sT5uV7wX9y");
  rw::Command command;
  CHECK(rw::parseCommand(event.message, command) == rw::ParseError::kNone);
  CHECK(command.kind == rw::CommandKind::kOn);
  CHECK_EQ(command.t, 1731530060);
}

TEST(ntfy_marks_other_events) {
  NtfyEvent event;
  event.id = "old";
  CHECK(rw::parseNtfyEvent(R"({"id":"zZ1","time":1,"event":"poll_request","topic":"rw-x"})", event));
  CHECK(event.type == NtfyEventType::kOther);
  CHECK_EQ(event.id, "");
}

TEST(ntfy_rejects_bad_lines) {
  NtfyEvent event;
  CHECK(!rw::parseNtfyEvent("", event));
  CHECK(!rw::parseNtfyEvent("not json", event));
  CHECK(!rw::parseNtfyEvent(R"({"event":"open"})", event));
  CHECK(!rw::parseNtfyEvent(R"({"id":"a1"})", event));
  CHECK(!rw::parseNtfyEvent(R"({"id":7,"event":"open"})", event));
  CHECK(!rw::parseNtfyEvent(R"({"id":"a1","event":"message"})", event));
  CHECK(!rw::parseNtfyEvent(R"({"id":"a1","event":"message","message":5})", event));
}

TEST(ntfy_failure_leaves_the_event_alone) {
  NtfyEvent event;
  // Neither the default type nor the one the bad line names.
  event.type = NtfyEventType::kKeepalive;
  event.id = "keep";
  event.message = "kept";
  CHECK(!rw::parseNtfyEvent(R"({"id":"a1","event":"message"})", event));
  CHECK(event.type == NtfyEventType::kKeepalive);
  CHECK_EQ(event.id, "keep");
  CHECK_EQ(event.message, "kept");
}
