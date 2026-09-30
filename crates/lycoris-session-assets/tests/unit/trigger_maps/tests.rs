use super::*;

#[test]
fn the_checked_in_table_parses_completely() {
    let table = table();
    assert!(table.format_ok, "first line is not {TABLE_FORMAT}");
    assert!(
        table.skipped.is_empty(),
        "unparsed rows: {:?}",
        table.skipped
    );

    assert_eq!(table.len(), 421);
    assert_eq!(table.resolved(), 335);
    assert_eq!(table.without_own_map(), 193);
}

#[test]
fn direct_field_origins_survive_a_later_event_map() {
    let table = table();
    for (file, script, own) in [(757, 2, 303), (507, 1, 754)] {
        let row = table
            .get(file, script)
            .unwrap_or_else(|| panic!("{file}/{script} should have a row"));
        assert_eq!(row.own_map, Some(own), "{file}/{script}");
        assert!(row.requires_preload());
    }
    assert!(table.get(750, 1).is_none());
    // 500/13 and 501/1 are launched by no map script at all, so they have
    // no row for either reason.
    for (file, script) in [(500, 13), (501, 1)] {
        assert!(
            table.get(file, script).is_none(),
            "{file}/{script} is launched by no map script"
        );
    }
}

#[test]
fn the_row_660_3_is_the_case_the_own_map_column_exists_for() {
    // Map 393's contact script 100 launches 660/3 (line 42) under
    // flag 1685 set and flag 1660 clear, and the chain also read the
    // event's own script as loading map 393 — a load that is inside its
    // flag-8000 debug block, which the engine, not the table, discovers.
    let table = table();
    let row = table.get(660, 3).unwrap_or_else(|| unreachable!());
    assert_eq!(row.map, Some(393));
    assert_eq!(row.own_map, Some(393));
    assert_eq!(row.kinds, vec![TriggerKind::Contact]);
    assert_eq!(row.triggers, "393:100:42");
    assert_eq!(row.flags_set, vec![1685]);
    assert_eq!(row.flags_clear, vec![1660]);
}

#[test]
fn the_three_sampled_rows_carry_what_the_chain_says() {
    let table = table();
    // 419/1: map 170's init script launches it at line 12 under
    // flag 276 set and flag 4503 clear.
    let row = table.get(419, 1).unwrap_or_else(|| unreachable!());
    assert_eq!(row.map, Some(170));
    assert_eq!(row.kinds, vec![TriggerKind::Init]);
    assert_eq!(row.flags_set, vec![276]);
    assert_eq!(row.flags_clear, vec![4503]);
    assert_eq!(row.stand_source, StandSource::Default);
    // 504/10: map 206's contact script 100, and the dumped RBAD records
    // name exactly one entrance into 206, so the stand is that entrance.
    let row = table.get(504, 10).unwrap_or_else(|| unreachable!());
    assert_eq!(row.map, Some(206));
    assert_eq!(row.kinds, vec![TriggerKind::Contact]);
    assert_eq!(row.stand, 7);
    assert_eq!(row.stand_source, StandSource::RbadEntrance);
    // 513/15: map 424's contact script 100 under flag 476 set.
    let row = table.get(513, 15).unwrap_or_else(|| unreachable!());
    assert_eq!(row.map, Some(424));
    assert_eq!(row.flags_set, vec![476]);
}

#[test]
fn an_ambiguous_row_names_its_candidates_and_no_map() {
    // Both local and generic contact origins contribute source-valid maps;
    // the first sorted candidate is the automatic preview default.
    let table = table();
    let row = table.get(810, 7).unwrap_or_else(|| unreachable!());
    assert_eq!(row.map, None);
    assert!(row.preloadable());
    assert_eq!(
        row.candidates,
        vec![
            130, 131, 144, 168, 188, 201, 210, 311, 384, 521, 568, 572, 801
        ]
    );
}

#[test]
fn selected_map_uses_its_own_launch_context() {
    let table = table();
    let row = table.get(800, 3).unwrap_or_else(|| unreachable!());
    let map_208 = row.origin(208).unwrap_or_else(|| unreachable!());
    assert_eq!(map_208.flags_set, vec![1001]);
    assert_eq!(map_208.flags_clear, Vec::<u32>::new());
    assert_eq!(map_208.selected_trigger, "208:108:30");
    assert_eq!(map_208.alternative_count, 2);

    let map_314 = row.origin(314).unwrap_or_else(|| unreachable!());
    assert!(map_314.flags_set.is_empty());
    assert!(map_314.flags_clear.is_empty());
    assert_eq!(map_314.selected_trigger, "314:100:29");
    assert_eq!(map_314.alternative_count, 2);
}

#[test]
fn debug_preview_is_separate_from_retail_candidates() {
    let table = table();
    let row = table.get(802, 1).unwrap_or_else(|| unreachable!());
    assert_eq!(row.entry_source, EntrySource::DebugPreview);
    assert_eq!(row.candidates, vec![994]);
    assert_eq!(row.origin(994).map(|origin| origin.map), Some(994));
    assert!(
        table.get(802, 20).is_none(),
        "the empty debug stub has no row"
    );
}
