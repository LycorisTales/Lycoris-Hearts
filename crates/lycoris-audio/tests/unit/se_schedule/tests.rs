use super::*;
use crate::sequencer::SeParams;
use std::io;

fn play(tick: u64, id: u32, order: usize) -> ScheduledRequest {
    ScheduledRequest {
        tick,
        order,
        request: AudioRequest::PlaySe(PlaySe {
            bank: 9,
            id,
            packed: 0,
            positional: false,
            spatial: None,
            params: SeParams::default(),
        }),
    }
}

#[test]
fn ticks_map_to_samples_without_drift() -> io::Result<()> {
    let schedule = SeSchedule::try_new(48_000, ENGINE_TICK_RATE, 1)
        .map_err(|error| io::Error::other(error.to_string()))?;
    assert_eq!(schedule.sample_of_tick(0).ok(), Some(0));
    assert_eq!(schedule.sample_of_tick(1).ok(), Some(800));
    assert_eq!(schedule.sample_of_tick(300).ok(), Some(240_000));
    assert_eq!(schedule.frames_in_tick(299).ok(), Some(800));

    // NTSC field timing keeps integer positions and no cumulative error.
    let ntsc = SeSchedule::try_new(48_000, 60_000, 1001)
        .map_err(|error| io::Error::other(error.to_string()))?;
    assert_eq!(ntsc.sample_of_tick(1000).ok(), Some(800_800));
    let sum: u64 = (0..1000)
        .map(|tick| ntsc.frames_in_tick(tick).unwrap_or_default())
        .sum();
    assert_eq!(sum, 800_800);
    Ok(())
}

#[test]
fn requests_come_due_at_their_tick_in_submission_order() -> io::Result<()> {
    let mut schedule = SeSchedule::try_new(48_000, ENGINE_TICK_RATE, 1)
        .map_err(|error| io::Error::other(error.to_string()))?;
    assert!(schedule.submit(play(18, 15, 1)).is_none());
    assert!(schedule.submit(play(17, 169, 0)).is_none());
    assert!(schedule.submit(play(18, 171, 2)).is_none());
    assert!(schedule.due(16).is_empty());
    let due: Vec<usize> = schedule.due(17).iter().map(|entry| entry.order).collect();
    assert_eq!(due, vec![0]);
    let due: Vec<usize> = schedule.due(18).iter().map(|entry| entry.order).collect();
    assert_eq!(due, vec![1, 2]);
    assert!(schedule.due(19).is_empty());
    Ok(())
}

#[test]
fn a_request_for_a_rendered_tick_is_reported_late_and_kept() -> io::Result<()> {
    let mut schedule = SeSchedule::try_new(48_000, ENGINE_TICK_RATE, 1)
        .map_err(|error| io::Error::other(error.to_string()))?;
    schedule.due(40);
    let late = schedule.submit(play(30, 15, 0));
    let late = late.ok_or_else(|| io::Error::other("late request was not reported"))?;
    assert_eq!(late.behind, 10);
    assert_eq!(late.reached, 40);
    assert_eq!(schedule.late().len(), 1);
    // It is still played, at the tick the schedule had reached.
    let due: Vec<u32> = schedule
        .due(40)
        .iter()
        .filter_map(|entry| match &entry.request {
            AudioRequest::PlaySe(request) => Some(request.id),
            _ => None,
        })
        .collect();
    assert_eq!(due, vec![15]);
    // A request for a tick still ahead is not late.
    assert!(schedule.submit(play(41, 15, 1)).is_none());
    assert_eq!(schedule.late().len(), 1);
    Ok(())
}

#[test]
fn handed_out_requests_and_old_late_reports_are_released() -> io::Result<()> {
    let mut schedule = SeSchedule::try_new(48_000, ENGINE_TICK_RATE, 1)
        .map_err(|error| io::Error::other(error.to_string()))?;
    // A long session: two requests per tick, submitted two ticks ahead.
    for tick in 0..20_000u64 {
        assert!(schedule.submit(play(tick + 2, 1, 0)).is_none());
        assert!(schedule.submit(play(tick + 2, 2, 1)).is_none());
        let due: Vec<(u64, usize)> = schedule
            .due(tick)
            .iter()
            .map(|entry| (entry.tick, entry.order))
            .collect();
        let expected = if tick >= 2 {
            vec![(tick, 0), (tick, 1)]
        } else {
            Vec::new()
        };
        assert_eq!(due, expected);
    }
    // Only what is still pending, plus the tick just handed out, is held.
    assert_eq!(schedule.pending().len(), 4);
    assert!(schedule.queue.len() <= 6, "{}", schedule.queue.len());
    // Every late request is still reported and played; the inspection list
    // keeps a bounded window of the newest reports.
    for order in 0..5_000 {
        let late = schedule.submit(play(10, 3, order));
        assert_eq!(late.map(|late| late.behind), Some(19_989));
    }
    assert!(schedule.late().len() > LATE_REPORTS_KEPT);
    assert!(schedule.late().len() <= 2 * LATE_REPORTS_KEPT);
    assert_eq!(
        schedule.late().last().map(|late| late.request.order),
        Some(4_999)
    );
    assert_eq!(schedule.due(19_999).len(), 5_000);
    Ok(())
}

#[test]
fn only_play_and_stop_are_rendered_here() -> io::Result<()> {
    assert!(
        AudioRequest::StopSe {
            key: 0x4000_0000,
            mask: 0x7000_0000,
            fade: 0
        }
        .rendered_here()
    );
    let bgm = AudioRequest::Bgm {
        opcode: 0x70,
        operands: vec![1_638_400_000, 0],
    };
    assert!(!bgm.rendered_here());
    assert_eq!(bgm.opcode(), 0x70);
    let listener = AudioRequest::Positional {
        opcode: 0x79,
        operands: Vec::new(),
    };
    assert!(!listener.rendered_here());
    Ok(())
}
