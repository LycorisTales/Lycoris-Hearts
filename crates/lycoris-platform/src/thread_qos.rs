//! Thread scheduling classes. Apple platforms schedule by quality of service,
//! and a thread that never sets one runs below the main thread's
//! user-interactive class. A 30-minute M1 trace (2026-11-02) found about 130
//! lone 33 ms frames where the simulation and picture workers woke a tick
//! late together; both now ask for the main thread's class. Elsewhere this
//! does nothing.

/// Give the calling thread the user-interactive quality of service, the class
/// AppKit and UIKit give the main thread. Call it first thing on a worker the
/// frame waits for. Best effort: a refusal leaves the thread where it was.
pub fn user_interactive() {
    #[cfg(target_vendor = "apple")]
    {
        // SAFETY: changes only the calling thread's own class; no pointers.
        unsafe {
            libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE, 0);
        }
    }
}
