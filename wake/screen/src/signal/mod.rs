//! Talking to ntfy: the channel the phone and the helper use to find each other, the
//! daily cap on what the helper publishes there, and the long-lived subscription.
pub mod ntfy;
pub mod budget;
pub mod listener;
// The one request for the PC's outside address: the development build's only in step 1. The
// file's own first line keeps it out of every other build.
pub mod ask;
