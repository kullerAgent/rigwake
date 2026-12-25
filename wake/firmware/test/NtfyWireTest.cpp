#include <string>

#include "NtfyWire.h"
#include "TinyTest.h"

namespace {

// The commands channel from the pairing test vector.
const std::string kChannel = "rw-QEFCQ0RFRkdISUpLTE1OTw";

}  // namespace

TEST(ntfy_id_takes_12_letters_and_digits) {
  CHECK(rw::isNtfyMessageId("aB3dE5fG7hJ9"));  // made up, in the form ntfy.sh gives
  CHECK(rw::isNtfyMessageId("abcdefghijkl"));
  CHECK(rw::isNtfyMessageId("12345678901x"));
}

TEST(ntfy_id_refuses_anything_else) {
  CHECK(!rw::isNtfyMessageId(""));
  CHECK(!rw::isNtfyMessageId("173153000000"));  // all digits: ntfy would read a Unix time
  CHECK(!rw::isNtfyMessageId("all"));           // ntfy would resend everything
  CHECK(!rw::isNtfyMessageId("latest"));
  CHECK(!rw::isNtfyMessageId("aB3dE5fG7hJ"));    // 11 characters
  CHECK(!rw::isNtfyMessageId("aB3dE5fG7hJ9x"));  // 13 characters
  CHECK(!rw::isNtfyMessageId("abcdef ghijk"));
  CHECK(!rw::isNtfyMessageId("abcdef&x=1ab"));
  CHECK(!rw::isNtfyMessageId("abcd\r\nHost:x"));
  CHECK(!rw::isNtfyMessageId("abcdef-ghijk"));
}

TEST(http_status_code_reads_the_first_line) {
  CHECK_EQ(rw::httpStatusCode("HTTP/1.1 200 OK"), 200);
  CHECK_EQ(rw::httpStatusCode("HTTP/1.0 429 Too Many Requests"), 429);
  CHECK_EQ(rw::httpStatusCode("HTTP/1.1 404"), 404);
}

TEST(http_status_code_refuses_other_lines) {
  CHECK_EQ(rw::httpStatusCode(""), -1);
  CHECK_EQ(rw::httpStatusCode("HTTP/2 200 OK"), -1);
  CHECK_EQ(rw::httpStatusCode("HTTP/1.1 20 OK"), -1);
  CHECK_EQ(rw::httpStatusCode("HTTP/1.1 2000 OK"), -1);
  CHECK_EQ(rw::httpStatusCode("HTTP/1.1 2x0 OK"), -1);
  CHECK_EQ(rw::httpStatusCode("HTTP/1.1"), -1);
  CHECK_EQ(rw::httpStatusCode("{\"id\":\"x\"}"), -1);
}

TEST(subscribe_request_is_http_1_0) {
  CHECK_EQ(rw::subscribeRequest(kChannel, "30s"),
           "GET /rw-QEFCQ0RFRkdISUpLTE1OTw/json?since=30s HTTP/1.0\r\n"
           "Host: ntfy.sh\r\nUser-Agent: rigwake\r\n\r\n");
  CHECK_EQ(rw::subscribeRequest(kChannel, "aB3dE5fG7hJ9"),
           "GET /rw-QEFCQ0RFRkdISUpLTE1OTw/json?since=aB3dE5fG7hJ9 HTTP/1.0\r\n"
           "Host: ntfy.sh\r\nUser-Agent: rigwake\r\n\r\n");
}

TEST(subscribe_request_refuses_a_bad_channel_or_since) {
  CHECK_EQ(rw::subscribeRequest("rw-short", "30s"), "");
  CHECK_EQ(rw::subscribeRequest(kChannel + "/x", "30s"), "");
  CHECK_EQ(rw::subscribeRequest(kChannel, ""), "");
  CHECK_EQ(rw::subscribeRequest(kChannel, "1731530000"), "");
  CHECK_EQ(rw::subscribeRequest(kChannel, "s"), "");
  CHECK_EQ(rw::subscribeRequest(kChannel, "12345s"), "");
  CHECK_EQ(rw::subscribeRequest(kChannel, "30m"), "");
  CHECK_EQ(rw::subscribeRequest(kChannel, "30s HTTP/1.1\r\n"), "");
}

TEST(publish_request_carries_the_body) {
  CHECK_EQ(rw::publishRequest(kChannel, "{\"v\":1}"),
           "POST /rw-QEFCQ0RFRkdISUpLTE1OTw HTTP/1.1\r\n"
           "Host: ntfy.sh\r\nUser-Agent: rigwake\r\n"
           "Content-Type: text/plain\r\nContent-Length: 7\r\nConnection: close\r\n\r\n"
           "{\"v\":1}");
}

TEST(publish_request_refuses_a_bad_channel_or_body) {
  CHECK_EQ(rw::publishRequest("rw-short", "x"), "");
  CHECK_EQ(rw::publishRequest(kChannel, ""), "");
  CHECK_EQ(rw::publishRequest(kChannel, std::string(rw::kMaxPublishBytes + 1, 'x')), "");
  CHECK(!rw::publishRequest(kChannel, std::string(rw::kMaxPublishBytes, 'x')).empty());
}
