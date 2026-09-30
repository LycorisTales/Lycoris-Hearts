//! Original-source regression for authored ambient on maps without TGIL lights.
use crate::map_view::{EnvironmentControls, map_lights, prepare_map};
use lycoris_engine::world::EventAssets;
use lycoris_formats::source::{DEFAULT_READ_LIMIT, open_source};
use std::{io, path::PathBuf};

#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn sewer_maps_without_light_objects_preserve_authored_ambient() -> io::Result<()> {
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH USA source is required"))?;
    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    let expected = [91.0 / 255.0, 140.0 / 255.0, 160.0 / 255.0, 1.0];
    for map in [400, 401, 402, 404] {
        let prepared = prepare_map(
            source.as_ref(),
            map,
            &EnvironmentControls::default(),
            256 * 1024 * 1024,
        )?
        .ok_or_else(|| io::Error::other(format!("map {map} absent")))?;
        let (bindings, notes) = map_lights(&prepared, None);
        let bindings = bindings
            .ok_or_else(|| io::Error::other(format!("map {map}: no ambient manager: {notes:?}")))?;
        assert!(
            bindings.lights.is_empty(),
            "map {map}: fixture must contain no TGIL lights"
        );
        assert_eq!(
            bindings.ambient, expected,
            "map {map}: authored manager ambient"
        );
        let object = bindings.object_state(u32::MAX, [0.0; 3])?;
        assert!(object.rows.is_empty());
        assert_eq!(object.state.ambient[..3], expected[..3]);
        let lit = object
            .state
            .shade_block(true, &[[0.0, 1.0, 0.0]], &[[128; 4]])?;
        assert_eq!(
            lit[0][..3],
            [45, 70, 80],
            "map {map}: lit vertex RGB must receive ambient"
        );
        let unlit = object.state.shade_block(false, &[], &[[128; 4]])?;
        assert_eq!(
            unlit[0][..3],
            [128; 3],
            "map {map}: unlit vertex RGB must retain its colour"
        );
        println!(
            "SEWER_AMBIENT map={map} manager={:?} lit_rgb={:?}",
            bindings.ambient,
            &lit[0][..3]
        );
    }
    let (mut assets, _, _) = lycoris_session_assets::SourceAssets::open(&path)?;
    for index in 0..=10 {
        let pose = assets.map_stand_position(400, index)?;
        println!("SEWER_STAND map=400 index={index} pose={pose:?}");
    }
    Ok(())
}
