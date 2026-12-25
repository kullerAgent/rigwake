//! The picture link: str0m, its sockets, the addresses it offers, and the rules that steer it.
pub mod addresses;
// The forwarded socket's exclusive bind: the development build's only in step 1. The file's own
// first line keeps it out of every other build.
pub mod forward;
// The forwarded socket's gate: pure, in every build, so its tests run (stage 3, build step 1).
pub mod gate;
// The PC's outside address: the request's body, the strict read of the answer, the kept address.
// Pure, in every build, so its tests run (stage 3, build step 1).
pub mod outside;
pub mod policy;
pub mod rtc;
