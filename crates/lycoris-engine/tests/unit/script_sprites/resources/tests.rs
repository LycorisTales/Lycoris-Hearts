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
fn paf_restart_publishes_endpoint_then_replays_start() -> io::Result<()> {
    let mut state = State::default();
    state.sequences.push(playback(0x4000));
    state.run(1.0)?;
    state.run(1.0)?;
    assert_eq!(state.sprites[0][0].position, [22, 4]);
    assert_eq!(state.sequences[0].clock, 0.0);
    state.run(1.0)?;
    assert_eq!(state.sprites[0][0].position, [12, 4]);
    Ok(())
}
#[test]
fn paf_and_move_share_creation_order() -> io::Result<()> {
    let mut state = State::default();
    state.sequences.push(playback(0));
    state.moves.push(Move {
        order: 1,
        group: 0,
        slot: 0,
        kind: 8,
        property: Property::Position(0),
        duration: 2.0,
        elapsed: 0.0,
        starts: [90.0; 4],
        delta: 1.0,
        quantization: 1,
    });
    state.run(1.0)?;
    assert_eq!(state.sprites[0][0].position[0], 90);
    let mut reversed = State::default();
    let mut sequence = playback(0);
    sequence.order = 2;
    reversed.sequences.push(sequence);
    reversed.moves = state.moves.clone();
    reversed.run(1.0)?;
    assert_eq!(reversed.sprites[0][0].position[0], 12);
    Ok(())
}

#[test]
fn common_ui_page_admission_is_retained_and_preserves_explicit_slot_replacement() -> io::Result<()>
{
    struct SharedPage {
        image: Arc<paf::TexturePageImage>,
        requests: Vec<(u8, i16)>,
    }
    impl crate::world::EventAssets for SharedPage {
        fn script_texture(
            &mut self,
            index: u8,
            id: i16,
        ) -> io::Result<Option<Arc<paf::TexturePageImage>>> {
            self.requests.push((index, id));
            assert_eq!((index, id), (1, 0));
            Ok(Some(self.image.clone()))
        }
    }
    let mut bytes = vec![0; 0xf0];
    bytes[..4].copy_from_slice(b"FIS\0");
    bytes[0x10..0x12].copy_from_slice(&0x1004u16.to_le_bytes());
    bytes[0x1c..0x20].copy_from_slice(&0x30u32.to_le_bytes());
    bytes[0x40..0x44].copy_from_slice(&[2, 0, 2, 0]);
    bytes[0x44..0x48].copy_from_slice(&16u32.to_le_bytes());
    bytes[0x48..0x4c].copy_from_slice(&0x50u32.to_le_bytes());
    let image = Arc::new(paf::TexturePageImage::new(bytes, 0, 16)?);
    let mut assets = SharedPage {
        image: image.clone(),
        requests: vec![],
    };
    let mut state = State::default();
    state.prepare_common_ui_texture(&mut assets)?;
    state.prepare_common_ui_texture(&mut assets)?;
    assert_eq!(assets.requests, [(1, 0)]);
    assert!(Arc::ptr_eq(&state.prepared_texture(1).unwrap(), &image));
    assert_eq!(state.prepared_texture_identity(1), Some(0x1_0000));
    let checkpoint = state.clone();
    state.admit_prepared_texture(1, 6, 2, image.clone())?;
    state.prepare_common_ui_texture(&mut assets)?;
    assert_eq!(state.prepared_texture_identity(1), Some(0x6_0002));
    state = checkpoint;
    assert_eq!(state.prepared_texture_identity(1), Some(0x1_0000));
    state.release_resource(0x60, 1)?;
    state.prepare_common_ui_texture(&mut assets)?;
    assert_eq!(assets.requests, [(1, 0), (1, 0)]);
    Ok(())
}
