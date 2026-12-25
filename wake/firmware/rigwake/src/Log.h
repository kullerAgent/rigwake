#pragma once

namespace rw {

// Writes one console line in a single Serial write, so lines from the ntfy and
// probe tasks never mix with replies. Lines over 200 bytes are cut.
// - reply(): an answer to a console command, such as "set ok".
// - logLine(): an event, printed as "log <text>". Tools skip these lines.
// Neither may ever carry a secret, an IP address or a MAC address.
void reply(const char* format, ...) __attribute__((format(printf, 1, 2)));
void logLine(const char* format, ...) __attribute__((format(printf, 1, 2)));

}  // namespace rw
