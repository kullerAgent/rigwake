//! Keeps the PC and its display awake while a session is live, and lets them sleep again
//! after. The helper never restarts or shuts down the PC. It sleeps and wakes it only by the timer
//! the owner set (`timer.rs`), and nothing here does.
//!
//! After such a wake it also keeps the PC awake for a while, its display not: Windows would put a PC
//! that a timer woke and nobody touches back to sleep in about two minutes.
//!
//! Windows keeps the request per thread: only the session thread calls this, so its "on"
//! and "off" meet, and the two who ask share one request.

use windows::Win32::System::Power::{ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, EXECUTION_STATE, SetThreadExecutionState};

/// Who wants the PC awake now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Awake {
    /// A phone session: the system and the display.
    pub session: bool,
    /// The Timer, for a while after a wake: the system alone.
    pub timer: bool,
}

impl Awake {
    fn flags(self) -> EXECUTION_STATE {
        match self {
            Awake { session: true, .. } => ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED,
            Awake { timer: true, .. } => ES_CONTINUOUS | ES_SYSTEM_REQUIRED,
            _ => ES_CONTINUOUS,
        }
    }

    /// Asks Windows for what is wanted now. It holds until this thread asks anew, or ends. With
    /// neither, back to Windows' own timers.
    pub fn ask(self) {
        // SAFETY: the call takes flags by value and touches no memory of ours. It only changes
        // what this thread asks of the power manager, which ends with the thread anyway. Its
        // answer (the flags before, or 0 when refused) isn't needed.
        unsafe { SetThreadExecutionState(self.flags()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each of the two may end while the other goes on, so neither takes the other's request back.
    #[test]
    fn a_session_and_a_wake_share_one_request() {
        let flags = |session, timer| Awake { session, timer }.flags();
        assert_eq!(flags(false, false), ES_CONTINUOUS);
        assert_eq!(flags(true, false), ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED);
        assert_eq!(flags(true, true), flags(true, false));
        // Nobody may be there, so the display may stay dark.
        assert_eq!(flags(false, true), ES_CONTINUOUS | ES_SYSTEM_REQUIRED);
    }
}
