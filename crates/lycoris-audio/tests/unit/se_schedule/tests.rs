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
