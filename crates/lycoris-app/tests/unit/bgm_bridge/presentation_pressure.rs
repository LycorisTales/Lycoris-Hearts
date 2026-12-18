use super::*;
use crate::playback::{
    DevicePositionFilter, FRAME_BUFFER_SETS, PREPARED_SAMPLE_RATE, PictureSelector,
};
use crate::simulation_worker::{FixedStepClock, paced_control_due};

const RATE: u64 = PREPARED_SAMPLE_RATE as u64;
const BLOCK: u64 = RATE / 60;
// Six ordered mailbox positions plus the picture worker's two prepared ticks.
const WINDOW: u64 = 2 * FRAME_BUFFER_SETS as u64 + 2;

fn source(tick: u64, serial: u64) -> HeldServiceStatus {
    HeldServiceStatus {
        ee_tick: tick,
        attachment: 1,
        accepted_credit: serial,
        frozen: false,
        clock_paused: false,
    }
}

/// Feed the clock back into admission instead of assuming a Run arrives every
/// 16.7 ms. Script the callback phase and presentation interruptions only.
fn check_recovery(lead: u64, callback: u64, delay_us: u64, phase: u64, stall: u64) {
    let selector = PictureSelector::default();
    let filter = DevicePositionFilter::default();
    let mut simulation = FixedStepClock::new(selector.rate);
    let mut driver = HeldClock::default();
    let delay = delay_us * RATE / 1_000_000;
    let reserve = callback.max(BLOCK) + BLOCK;
    let max_lead = lycoris_audio::playback_service::DEFAULT_LEAD_BLOCKS as u64 * BLOCK;

    // At resume, the physical tail can contain sound submitted without a Run.
    // Seed only enough such blocks to keep the initial picture queue legal.
    let mut cursor = 64 * BLOCK;
    let consumed_at_resume = cursor - lead;
    let seed = (lead + callback / 2 + delay)
        .div_ceil(BLOCK)
        .saturating_sub(WINDOW);
    let mut holds: Vec<u64> = (1..=seed).map(|i| cursor - i * BLOCK).collect();
    simulation.rebase(cursor / BLOCK - seed);
    let mut rendered = simulation.executed();
    // Two split SAC credits (two spans + sound each) fit in eight slots.
    // A third waits for a render before its publisher can send a Run.
    let mut fixed = if seed > 1 { 2_u64 } else { 0 };
    let mut serial = cursor / BLOCK + fixed;
    let start = Instant::now();
    let mut previous = start;
    let mut last_driver_poll = start;
    let mut suspended = Duration::ZERO;
    let mut control = DriverControl::default();
    let mut settled = (0, 0);
    // Both callback sizes and the 800-frame Run divide into 32-frame steps. Derive
    // time from the total so no fractional nanoseconds accumulate.
    // Keep one case running for another three minutes after the last resume.
    let end = if phase == 0 && stall == 4000 && lead == 6624 {
        198
    } else {
        32
    };
    for frame in (0..=end * RATE).step_by(32) {
        // Two more interruptions with the existing queues and clock phase.
        // Pause and Play can both arrive between two driver observations.
        if frame == 8 * RATE || frame == 16 * RATE {
            control.change_activity(DriverActivity::Stopped);
            suspended += Duration::from_millis(if frame == 8 * RATE { 2570 } else { 39779 });
            filter.reset();
        }
        let now = start + suspended + Duration::from_nanos(frame * 1_000_000_000 / RATE);
        let delta = (now - previous).min(Duration::from_nanos(666_667));
        previous = now;
        let consumed = consumed_at_resume + (frame + phase) / callback * callback;
        assert!(consumed <= cursor, "device ran dry at frame {frame}");
        let audible = consumed - callback - delay;
        let held: u64 = holds
            .iter()
            .map(|&at| audible.saturating_sub(at).min(BLOCK))
            .sum();
        let position = filter.position(audible - held, callback, PREPARED_SAMPLE_RATE, now);
        let (eligible, _) = selector.eligible(Some((position, PREPARED_SAMPLE_RATE)), 0);
        let blocked = frame < stall
            || (8 * RATE..8 * RATE + 4000).contains(&frame)
            || (16 * RATE..16 * RATE + 8000).contains(&frame);
        let pressure = blocked || simulation.executed() >= eligible.0 + WINDOW;

        simulation.advance(delta);
        let due = paced_control_due(true, &mut simulation) != 0;
        if due && !pressure && fixed > 2 && cursor - consumed < max_lead {
            holds.push(cursor);
            cursor += BLOCK;
            fixed -= 1;
        }
        let waiting = due && !pressure && fixed > 2;
        if due && !pressure && !waiting {
            simulation.completed();
            serial += 1;
        }
        control.change_activity(if pressure {
            DriverActivity::WaitingForPicture
        } else {
            DriverActivity::Running
        });
        control.publication_pending = waiting;
        if waiting {
            control.delivery_wait += delta;
        }
        // Include the driver's full 4 ms sleep for one callback phase.
        if phase != 0 || frame % 192 == 0 {
            let allowed = driver.poll(
                now - last_driver_poll,
                control.sample(),
                source(simulation.executed(), serial),
                || cursor - consumed >= reserve,
            );
            last_driver_poll = now;
            if allowed && driver.due() {
                driver.accepted();
                serial += 1;
                fixed += 1;
            }
        }

        if rendered < simulation.executed() && cursor - consumed < max_lead {
            rendered += 1;
            cursor += BLOCK;
        } else if pressure && due && fixed > 0 && cursor - consumed < reserve {
            holds.push(cursor);
            cursor += BLOCK;
            fixed -= 1;
        }
        if [2, 10, 18].contains(&(frame / RATE)) && frame % RATE == 0 {
            settled = (simulation.executed(), holds.len());
        }
        if [8, 16, end].contains(&(frame / RATE)) && frame % RATE == 0 {
            let seconds = if frame == end * RATE { end - 18 } else { 6 };
            let runs = simulation.executed() - settled.0;
            assert!(
                runs.abs_diff(seconds * 60) <= 1,
                "{runs} Runs in {seconds} s: lead={lead} callback={callback} delay={delay_us} phase={phase} stall={stall}"
            );
            assert!(
                holds.len() <= settled.1 + 1,
                "presentation holds persisted after recovery"
            );
        }
    }
    assert_eq!(cursor / BLOCK, rendered + holds.len() as u64);
    assert_eq!(serial, simulation.executed() + holds.len() as u64 + fixed);
}

#[test]
fn pressure_reserves_one_deadline_until_the_run_commits_or_audio_needs_it() {
    let mut driver = HeldClock::default();
    let mut control = DriverControl::default();
    control.change_activity(DriverActivity::WaitingForPicture);
    driver.poll(Duration::ZERO, control.sample(), source(1, 1), || true);
    for _ in 0..15 {
        assert!(
            !driver.poll(
                Duration::from_millis(4),
                control.sample(),
                source(1, 1),
                || true
            ) || !driver.due()
        );
    }
    // A window opens, but its Run hasn't committed yet.
    control.change_activity(DriverActivity::Running);
    assert!(!driver.poll(
        Duration::from_millis(1),
        control.sample(),
        source(1, 1),
        || true
    ));
    // Low buffer: pay the single deadline now, not a 60 ms burst.
    assert!(driver.poll(
        Duration::from_millis(1),
        control.sample(),
        source(1, 1),
        || false
    ));
    assert!(driver.due());
    driver.accepted();
    assert!(!driver.due());
    control.change_activity(DriverActivity::WaitingForPicture);
    assert!(!driver.poll(
        Duration::from_millis(20),
        control.sample(),
        source(1, 2),
        || true
    ));
    control.change_activity(DriverActivity::Running);
    driver.poll(
        Duration::from_millis(1),
        control.sample(),
        source(2, 3),
        || false,
    );
    assert!(!driver.due(), "ordinary credit already paid this deadline");
}

#[test]
fn pause_play_between_driver_polls_cannot_replay_suspended_time() {
    let mut clock = HeldClock::default();
    let mut control = DriverControl::default();
    control.change_activity(DriverActivity::Running);
    let stale = control.sample();
    clock.poll(Duration::ZERO, stale, source(4, 5), || false);
    control.change_activity(DriverActivity::Stopped);
    control.change_activity(DriverActivity::Running);
    let resumed = control.sample();
    assert_ne!(resumed.revision, stale.revision);
    clock.poll(Duration::from_secs(40), resumed, source(4, 5), || false);
    assert!(!clock.due());
    // The device can still be paused when the driver receives Play.
    let mut paused = source(4, 5);
    paused.clock_paused = true;
    assert!(
        !clock.poll(Duration::from_millis(80), control.sample(), paused, || {
            false
        })
    );
    clock.poll(
        Duration::from_millis(80),
        control.sample(),
        source(4, 5),
        || false,
    );
    assert!(!clock.due());
    assert!(clock.poll(
        Duration::from_millis(17),
        control.sample(),
        source(4, 5),
        || false
    ));
    assert!(clock.due());
}

#[test]
fn ordered_presentation_recovers_after_a_stall_without_starving_sound() {
    for (lead, callback, delay_us, stall) in [
        (4352, 1024, 37_104, 0),
        (6624, 1024, 37_104, 4000),
        (6624, 1024, 37_104, 16_000),
        (6400, 512, 20_000, 4000),
        (6400, 1024, 50_000, 4000),
    ] {
        for phase in [0, callback / 2, callback - 32] {
            check_recovery(lead, callback, delay_us, phase, stall);
        }
    }
}

#[test]
fn explicit_holds_continue_at_sixty_hz_even_with_buffered_sound() {
    let mut driver = HeldClock::default();
    let mut control = DriverControl::default();
    control.change_activity(DriverActivity::Running);
    driver.poll(Duration::ZERO, control.sample(), source(1, 0), || true);
    for credit in 0..60 {
        control.change_activity(if credit < 30 {
            DriverActivity::Held
        } else {
            DriverActivity::RunningHeld
        });
        assert!(driver.poll(
            driver.until_next(),
            control.sample(),
            source(1, credit),
            || true
        ));
        assert!(driver.due());
        driver.accepted();
        assert!(!driver.due());
    }
}
