//! Process-wide shutdown requests, one policy for every platform.
//!
//! Every external way of asking the game to stop (SIGINT, SIGTERM, SIGHUP on
//! Unix; Ctrl+C, Ctrl+Break and a closing console on Windows) does exactly one
//! thing here: record a [`Reason`] and wake the event loop. Nothing is torn
//! down on the signal thread. The application observes [`requested`] on its
//! main thread, leaves its event loop normally and runs the same teardown a
//! window close runs.
//!
//! * A second request while the first is still being honoured exits at once
//!   (the "I really mean it" escape hatch).
//! * [`begin_teardown`] starts a watchdog; if [`finished`] is not called within
//!   [`TEARDOWN_BUDGET`] the process exits with the reason's code.
//! * iOS and Android have no signal path worth handling; their lifecycle
//!   callbacks drive the same teardown in the application.

use std::{
    io::{self, Write as _},
    sync::{
        Condvar, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    time::Duration,
};

/// How long teardown may take after the main loop has noticed the request
/// before the watchdog forces the exit. Joins, a GPU idle wait of up to 2 s,
/// the playtest report and the cadence-trace flush all sit inside this.
pub const TEARDOWN_BUDGET: Duration = Duration::from_secs(8);

/// How long a Windows console-close handler blocks for teardown. Windows ends
/// the process roughly five seconds after `CTRL_CLOSE_EVENT` whatever we do,
/// so waiting longer gains nothing.
pub const CONSOLE_CLOSE_WAIT: Duration = Duration::from_secs(4);

/// Why the process was asked to stop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Reason {
    /// SIGINT, Ctrl+C.
    Interrupt = 1,
    /// SIGTERM.
    Terminate = 2,
    /// SIGHUP: the controlling terminal went away.
    Hangup = 3,
    /// Windows Ctrl+Break.
    Break = 4,
    /// Windows: the console this process is attached to is closing.
    ConsoleClosed = 5,
}

impl Reason {
    fn from_u8(value: u8) -> Option<Self> {
        Some(match value {
            1 => Self::Interrupt,
            2 => Self::Terminate,
            3 => Self::Hangup,
            4 => Self::Break,
            5 => Self::ConsoleClosed,
            _ => return None,
        })
    }

    /// The conventional shell exit status, 128 + signal number.
    pub fn exit_code(self) -> u8 {
        match self {
            Self::Interrupt | Self::Break => 130,
            Self::Terminate => 143,
            Self::Hangup | Self::ConsoleClosed => 129,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Interrupt => "interrupt (Ctrl+C / SIGINT)",
            Self::Terminate => "terminate (SIGTERM)",
            Self::Hangup => "hangup (SIGHUP)",
            Self::Break => "break (Ctrl+Break)",
            Self::ConsoleClosed => "console closed",
        }
    }
}

type Wake = Box<dyn Fn() + Send + Sync>;

static REQUESTED: AtomicU8 = AtomicU8::new(0);
static WAKE: OnceLock<Wake> = OnceLock::new();
static WATCHDOG: AtomicBool = AtomicBool::new(false);
static FINISHED: Finished = Finished {
    done: Mutex::new(false),
    signal: Condvar::new(),
};

struct Finished {
    done: Mutex<bool>,
    signal: Condvar,
}

fn log(message: &str) {
    // Never panic from a signal thread because stderr is gone.
    let _ = writeln!(io::stderr(), "{message}");
}

/// Install the platform's handlers. `wake` runs on a signal/handler thread
/// after a request is recorded; it must be cheap and thread-safe (send a
/// winit user event). Call once, after `console::init`.
pub fn install(wake: impl Fn() + Send + Sync + 'static) -> io::Result<()> {
    if WAKE.set(Box::new(wake)).is_err() {
        return Ok(());
    }
    os::install()
}

/// The pending request, if any. Cheap; poll it from the main loop.
pub fn requested() -> Option<Reason> {
    Reason::from_u8(REQUESTED.load(Ordering::Acquire))
}

/// Ask for shutdown from inside the process (tests, or a platform lifecycle
/// callback that wants the same path). Same semantics as a signal.
pub fn request(reason: Reason) {
    if REQUESTED
        .compare_exchange(0, reason as u8, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
    {
        log(&format!("shutdown: {} requested", reason.label()));
        if let Some(wake) = WAKE.get() {
            wake();
        }
    } else {
        log(&format!(
            "shutdown: {} while already closing; exiting now",
            reason.label()
        ));
        std::process::exit(i32::from(reason.exit_code()));
    }
}

/// The main loop has seen the request and teardown starts now. Starts the
/// watchdog once.
pub fn begin_teardown() {
    if WATCHDOG.swap(true, Ordering::AcqRel) {
        return;
    }
    let code = requested().map_or(1, |reason| i32::from(reason.exit_code()));
    let _ = std::thread::Builder::new()
        .name("lycoris-shutdown-watchdog".to_owned())
        .spawn(move || {
            if !wait_finished(TEARDOWN_BUDGET) {
                log("shutdown: teardown did not finish in time; exiting now");
                std::process::exit(code);
            }
        });
}

/// Teardown is complete (or there was nothing to tear down). Releases the
/// watchdog and any console-close handler waiting to return.
pub fn finished() {
    if let Ok(mut done) = FINISHED.done.lock() {
        *done = true;
    }
    FINISHED.signal.notify_all();
}

/// Wait for [`finished`]. True when it was called within `timeout`.
pub fn wait_finished(timeout: Duration) -> bool {
    let Ok(done) = FINISHED.done.lock() else {
        return false;
    };
    FINISHED
        .signal
        .wait_timeout_while(done, timeout, |done| !*done)
        .is_ok_and(|(done, _)| *done)
}

#[cfg(all(unix, not(any(target_os = "ios", target_os = "android"))))]
mod os {
    use super::{Reason, request};
    use signal_hook::{
        consts::{SIGHUP, SIGINT, SIGTERM},
        iterator::Signals,
    };
    use std::io;

    /// A dedicated thread receives the signals; the handler itself does only
    /// what signal-hook allows, so `request` runs in ordinary thread context.
    pub(super) fn install() -> io::Result<()> {
        let mut signals = Signals::new([SIGINT, SIGTERM, SIGHUP])?;
        std::thread::Builder::new()
            .name("lycoris-signals".to_owned())
            .spawn(move || {
                for signal in signals.forever() {
                    request(match signal {
                        SIGINT => Reason::Interrupt,
                        SIGTERM => Reason::Terminate,
                        _ => Reason::Hangup,
                    });
                }
            })?;
        Ok(())
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod os {
    use super::{CONSOLE_CLOSE_WAIT, Reason, request, wait_finished};
    use std::io;
    // `BOOL` lives in `windows::core` from windows 0.60 and in
    // `windows::Win32::Foundation` before; use whichever your version has.
    use windows::{
        Win32::System::Console::{
            CTRL_BREAK_EVENT, CTRL_C_EVENT, CTRL_CLOSE_EVENT, SetConsoleCtrlHandler,
        },
        core::BOOL,
    };

    /// Runs on a thread Windows creates for the event. It records the request
    /// and returns TRUE, which stops the default `ExitProcess`. A closing
    /// console gives about five seconds, so that handler waits for teardown
    /// before returning; the process ends as soon as it does.
    unsafe extern "system" fn handler(kind: u32) -> BOOL {
        let reason = match kind {
            CTRL_C_EVENT => Reason::Interrupt,
            CTRL_BREAK_EVENT => Reason::Break,
            CTRL_CLOSE_EVENT => Reason::ConsoleClosed,
            _ => return BOOL::from(false),
        };
        request(reason);
        if reason == Reason::ConsoleClosed {
            wait_finished(CONSOLE_CLOSE_WAIT);
        }
        BOOL::from(true)
    }

    pub(super) fn install() -> io::Result<()> {
        // SAFETY: `handler` is a 'static function that only touches atomics,
        // a mutex/condvar and the wake callback, all safe from any thread.
        unsafe { SetConsoleCtrlHandler(Some(handler), true) }.map_err(io::Error::other)
    }
}

#[cfg(not(any(windows, all(unix, not(any(target_os = "ios", target_os = "android"))))))]
mod os {
    use std::io;

    pub(super) fn install() -> io::Result<()> {
        Ok(())
    }
}
