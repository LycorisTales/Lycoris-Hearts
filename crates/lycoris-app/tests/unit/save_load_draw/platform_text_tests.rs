use super::*;

#[test]
fn builtin_save_places_parse_as_each_release_rmf() -> io::Result<()> {
    use lycoris_formats::rmf::{GlyphTable, Limits, Options, PacketEnd, Rmf, TableBase};

    assert!(load_save_places(lycoris_core::GameBuild::Unknown).is_err());
    for (build, table_base) in [
        (lycoris_core::GameBuild::Usa, TableBase::English),
        (lycoris_core::GameBuild::Japan, TableBase::Japanese),
    ] {
        let places = load_save_places(build)?;
        assert!(places.starts_with(b"RMF1"));
        let parsed = Rmf::parse(
            &places,
            Options {
                table_base,
                packet_end: PacketEnd::LocalGlyphBlock,
            },
            Limits::default(),
            &GlyphTable::empty(),
        )?;
        assert!(!parsed.packets.is_empty());
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    }
    Ok(())
}
#[test]
fn zero_step_observation_does_not_run_or_complete_new_source_track() {
    let track = paf::Paf {
        offset: 0,
        attribute: 0,
        unknown: 0,
        duration: 8,
        primitive_count: 0,
        last_block_words: 0,
        blocks: Vec::new(),
        end: 0,
    };
    let start = advance_visual_track(&track, 0.0, 0.0);
    assert_eq!(start.clock, 0.0);
    assert!(!start.finished);
    let running = advance_visual_track(&track, 0.0, 1.0);
    assert_eq!(running.clock, 1.0);
    assert!(!running.finished);
    let end = advance_visual_track(&track, 7.0, 1.0);
    assert!(end.finished);
    assert!(advance_visual_track(&track, end.clock, 0.0).finished);
    let looping = paf::Paf {
        attribute: 0x4000,
        ..track
    };
    assert!(!advance_visual_track(&looping, 8.0, 0.0).finished);
}

#[test]
fn location_place_line_waits_for_its_read_and_keeps_the_save_point_without_a_name() {
    let names = BTreeMap::from([(12u32, Some(7u8)), (13, None)]);
    assert!(matches!(place_line(&names, 12), PlaceLine::Location(&7)));
    assert!(matches!(place_line(&names, 14), PlaceLine::Loading));
    assert!(matches!(place_line(&names, 13), PlaceLine::SavePoint));
    assert!(matches!(place_line(&names, 0), PlaceLine::SavePoint));
    assert!(matches!(place_line(&names, 1000), PlaceLine::SavePoint));
}
