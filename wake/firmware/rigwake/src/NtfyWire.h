#pragma once

#include <cstddef>
#include <string>

namespace rw {

constexpr char kNtfyHost[] = "ntfy.sh";
constexpr size_t kMaxPublishBytes = 4096;  // ntfy.sh's message size limit

// True for an id shaped like the ones ntfy.sh gives its messages: exactly
// kNtfyIdChars ASCII letters and digits, with at least one letter. Only such an
// id goes into `since=`. ntfy reads an all-digit `since` as a Unix time and the
// words "all" and "latest" as "resend", and any other character could change
// the request line. If ntfy ever changes its id length, the box falls back to
// `since=<duration>` (NtfyLink), which still works.
constexpr size_t kNtfyIdChars = 12;
bool isNtfyMessageId(const std::string& id);

// The status code of an HTTP response's first line, "HTTP/1.x NNN ...", or -1.
int httpStatusCode(const std::string& statusLine);

// The request that opens the commands stream:
//   GET /<channel>/json?since=<since> HTTP/1.0, then Host and User-Agent.
// HTTP/1.0, so ntfy streams plain lines and closes, with no chunked encoding.
// Returns "" unless `channel` passes isChannelName, and `since` is a message id
// (isNtfyMessageId) or a duration of 1 to 4 digits and an 's', like "30s".
std::string subscribeRequest(const std::string& channel, const std::string& since);

// The request that publishes `body` to `channel`:
//   POST /<channel> HTTP/1.1, then Host, User-Agent, Content-Type text/plain,
//   Content-Length and Connection: close, then `body`.
// Returns "" unless `channel` passes isChannelName and `body` is 1 to
// kMaxPublishBytes bytes.
std::string publishRequest(const std::string& channel, const std::string& body);

}  // namespace rw
