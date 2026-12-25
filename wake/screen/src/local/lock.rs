#![cfg(feature = "inject")]
// Lock PC's one call: Windows locks this session, as Win+L does at the PC. Design: "Limits" (Win+L
// isn't sent as keys) and `lock_pc` in "The grant", in
// docs/superpowers/specs/2026-12-11-rigwake-screen-stage2-design.md.
//
// Built only with the inject feature. It holds no test and no doc comment: no test program may
// hold it, and the owner's checklist is its only test. It decides nothing: the face calls it, as
// the user, when the core says to lock (tray.rs's `hear`, full access, build step 2, Part I), and
// the core reads 2 s later whether the PC locked. Stage 3, step 2, Part F: `--lock` calls it too,
// once, when the service starts it as the user because the core stays down with a lock owed.

use windows::Win32::System::Shutdown::LockWorkStation;

// Locks Windows now. True when Windows took the call; the lock itself follows a moment later.
pub fn lock_pc() -> bool {
    // SAFETY: the call takes nothing and only asks Windows to lock this session.
    unsafe { LockWorkStation() }.is_ok()
}
