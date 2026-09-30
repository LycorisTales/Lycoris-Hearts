use super::*;
use std::io;

#[test]
fn a_page_voice_resolves_to_its_kind_3_alias() -> io::Result<()> {
    // Event 500 script 13's base, and the 757/2 trace's.
    assert_eq!(voice_alias(10_101, 1), Some(10_101_001));
    assert_eq!(voice_alias(10_101, 10), Some(10_101_010));
    assert_eq!(voice_alias(340_201, 2), Some(340_201_002));
    assert_eq!(voice_alias(u32::MAX, 0), None);
    let request =
        VoiceRequest::new(340_201, 1).ok_or_else(|| io::Error::other("voice alias overflowed"))?;
    assert_eq!(request.alias, 340_201_001);
    Ok(())
}

#[test]
fn the_engine_fixes_a_voices_level_and_pan() -> io::Result<()> {
    let request = voice_play_se(VOICE_BANK_SLOT);
    assert_eq!(request.bank, -1);
    assert_eq!(request.id, 0);
    assert_eq!(request.params.p6, 0x70);
    assert_eq!(request.params.p7, 0x40);
    assert_eq!(request.params.p8, 0);
    assert_eq!(request.params.p5, 0);
    Ok(())
}

#[test]
fn voice_requests_come_due_in_order_and_lateness_is_reported() -> io::Result<()> {
    let mut schedule = VoiceSchedule::try_new(48_000, 60, 1)
        .map_err(|error| io::Error::other(error.to_string()))?;
    let make = |tick: u64, page: u32, order: usize| -> io::Result<ScheduledVoice> {
        Ok(ScheduledVoice {
            tick,
            order,
            request: VoiceRequest::new(340_201, page)
                .ok_or_else(|| io::Error::other("alias overflow"))?,
        })
    };
    assert!(schedule.submit(make(30, 2, 1)?).is_none());
    assert!(schedule.submit(make(12, 1, 0)?).is_none());
    assert!(schedule.due(11).is_empty());
    assert_eq!(schedule.due(12).len(), 1);
    assert!(schedule.due(20).is_empty());
    let late = schedule.submit(make(15, 3, 2)?);
    let late = late.ok_or_else(|| io::Error::other("late voice was not reported"))?;
    assert_eq!(late.behind, 5);
    assert_eq!(late.reached, 20);
    assert_eq!(schedule.late().len(), 1);
    // The late one plays at tick 20 and the on-time one still plays at 30.
    let due: Vec<u32> = schedule
        .due(20)
        .iter()
        .map(|entry| entry.request.page_voice)
        .collect();
    assert_eq!(due, vec![3]);
    let due: Vec<u32> = schedule
        .due(30)
        .iter()
        .map(|entry| entry.request.page_voice)
        .collect();
    assert_eq!(due, vec![2]);
    Ok(())
}

#[test]
fn an_unparseable_container_is_refused_not_panicked() -> io::Result<()> {
    let mut stream = VoiceStream::new(64);
    let request =
        VoiceRequest::new(340_201, 1).ok_or_else(|| io::Error::other("alias overflow"))?;
    assert!(!stream.start(request, vec![0u8; 8])?);
    assert_eq!(stream.refusals().len(), 1);
    assert!(stream.current().is_none());
    let mut block = vec![7i16; 128];
    let stats = stream.render(&mut block);
    assert_eq!(stats.peak, 0);
    assert!(block.iter().all(|sample| *sample == 0));
    Ok(())
}
