use super::*;
use std::process::Command;
use std::sync::mpsc;
use std::thread;

const SCENARIO: &str = "LYCORIS_SHUTDOWN_TEST";

// The signal slot is process-wide. Isolate each case so even a forced exit
// exercises the production path without terminating the parent test runner.
fn run_child(case: &str, code: i32, min: Duration, max: Duration) -> io::Result<()> {
    let mut child = Command::new(std::env::current_exe()?)
        .args([
            "--exact",
            "shutdown::tests::signal_exit_paths",
            "--nocapture",
        ])
        .env(SCENARIO, case)
        .spawn()?;
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            assert_eq!(status.code(), Some(code), "{case}");
            assert!(started.elapsed() >= min, "{case} exited too early");
            return Ok(());
        }
        if started.elapsed() > max {
            let _ = child.kill();
            child.wait()?;
            panic!("{case} failed to exit in {max:?}");
        }
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn signal_exit_paths() -> io::Result<()> {
    let Ok(case) = std::env::var(SCENARIO) else {
        run_child("finish", 0, Duration::ZERO, Duration::from_secs(4))?;
        run_child("repeat", 143, Duration::ZERO, Duration::from_secs(4))?;
        run_child(
            "console",
            129,
            Duration::from_secs(4),
            Duration::from_secs(7),
        )?;
        return run_child(
            "watchdog",
            130,
            Duration::from_secs(8),
            Duration::from_secs(12),
        );
    };
    let (wake, received) = mpsc::channel();
    install(move || {
        let _ = wake.send(());
    })?;
    let reason = if case == "console" {
        Reason::ConsoleClosed
    } else {
        Reason::Interrupt
    };
    // A different thread must own stderr since the lock is reentrant.
    let locked = io::stderr().lock();
    let requester = thread::spawn(move || {
        request(reason);
        if case == "repeat" {
            request(Reason::Terminate);
        }
        case
    });
    let woke = received.recv_timeout(Duration::from_secs(2)).is_ok();
    assert!(woke, "the first request blocked before waking the loop");
    assert_eq!(requested(), Some(reason));
    let case = requester
        .join()
        .map_err(|_| io::Error::other("request thread failed"))?;
    if case == "finish" {
        assert!(!wait_finished(Duration::ZERO));
        finished();
        finished();
        assert!(wait_finished(Duration::ZERO));
        drop(locked);
        return Ok(());
    }
    // Keep stderr unavailable until the watchdog or parent ends the process.
    thread::sleep(Duration::from_secs(15));
    drop(locked);
    panic!("shutdown deadline expired without a forced exit");
}
