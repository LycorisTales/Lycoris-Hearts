use lycoris_engine::world::EventAssets;
use lycoris_session_assets::SourceAssets;
use std::{io, path::PathBuf};

#[test]
fn usa_adjacency_excludes_a_proven_missing_contact_but_keeps_uncertain_house_doors()
-> io::Result<()> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        return Ok(());
    };
    let (mut assets, _, _) = SourceAssets::open(&PathBuf::from(path))?;
    for map in [754, 740, 560] {
        assert!(assets.prepare_map_load(map)?);
    }
    assert_eq!(assets.prepared_adjacent_map_candidates(754), [740]);
    assert_eq!(
        assets.prepared_adjacent_map_candidates(740),
        [
            501, 560, 749, 750, 751, 752, 753, 748, 747, 746, 745, 742, 507, 754
        ]
    );
    assert!(
        assets
            .map_exit_records(560)?
            .iter()
            .any(|exit| exit.destination == 160)
    );
    assert!(!assets.prepared_adjacent_map_candidates(560).contains(&160));
    // A per-connection exclusion has no power over independently demanded IO.
    assert!(assets.prepare_map_load(160)?);
    Ok(())
}
