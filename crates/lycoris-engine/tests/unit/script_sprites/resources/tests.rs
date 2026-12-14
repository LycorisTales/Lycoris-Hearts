use super::*;
fn block(time: u16, x: i16, relative: bool) -> paf::FrameBlock {
    paf::FrameBlock {
        offset: 0,
        timestamp: time,
        record_count: 1,
        back_words: 0,
        forward_words: 0,
        consumed: 24,
        records: vec![paf::Record {
            offset: 0,
            primitive: 0,
            unknown: 0,
            mask: 16,
            bytes: 12,
            commands: vec![paf::Command {
                slot: 2,
                field: paf::Field::Position,
                kind: if relative {
                    paf::CommandKind::Relative(2)
                } else {
                    paf::CommandKind::Absolute
                },
                operand: [x.to_le_bytes(), 0i16.to_le_bytes()].concat(),
            }],
        }],
    }
}
fn playback(attribute: u16) -> Playback {
    Playback {
        order: 0,
        slot: 5,
        archive: Arc::new(paf::PafArchive {
            id: 7,
            span: 0..0,
            bytes: vec![],
        }),
        member: 1,
        paf: Arc::new(paf::Paf {
            offset: 0,
            attribute,
            unknown: 0,
            duration: 2,
            primitive_count: 1,
            last_block_words: 0,
            blocks: vec![block(0, 10, false), block(1, 3, true), block(2, 20, false)],
            end: 0,
        }),
        group: 0,
        first: 0,
        base: 5,
        offset: [2, 4],
        clock: 0.0,
        next: Some(0),
        backwards: false,
        finished: false,
    }
}
#[test]
fn paf_final_frame_relative_edits_and_checkpoint() -> io::Result<()> {
    let mut state = State::default();
    state.sequences.push(playback(0));
    state.run(1.0)?;
    assert_eq!(state.sprites[0][0].position, [12, 4]);
    state.sprites[0][0].position[0] = 100; // An intervening EVD write must be the relative base.
    let checkpoint = state.clone();
    state.run(1.0)?;
    assert_eq!(state.sprites[0][0].position, [103, 4]);
    assert_eq!(state.sequences.len(), 1);
    state.run(1.0)?;
    assert_eq!(state.sprites[0][0].position, [22, 4]);
    assert!(state.sequences.is_empty());
    let mut replay = checkpoint;
    replay.run(1.0)?;
    replay.run(1.0)?;
    assert_eq!(state, replay);
    Ok(())
}

#[test]
fn admitting_the_same_animation_keeps_the_playback_clock() -> io::Result<()> {
    let mut state = State::default();
    let sequence = playback(0);
    let mut archive = (*sequence.archive).clone();
    state.admit_prepared_paf(5, sequence.archive.clone())?;
    state.sequences.push(sequence);
    state.run(1.)?;
    let clock = state.sequences[0].clock;
    state.admit_prepared_paf(5, Arc::new(archive.clone()))?;
    assert_eq!(state.sequences[0].clock, clock);
    archive.span = 8..24;
    state.admit_prepared_paf(5, Arc::new(archive))?;
    assert!(state.sequences.is_empty());
    Ok(())
}
