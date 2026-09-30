use super::*;
#[test]
fn world_wind_run_001cbdac_rotates_negative_y_without_translation_or_normalization() {
    let m = [
        [1., 2., 3., 100.],
        [4., 5., 6., 200.],
        [7., 8., 9., 300.],
        [0., 0., 0., 1.],
    ];
    assert_eq!(direction(&m), [-2., -5., -8.]);
    assert_eq!(
        direction(&lycoris_engine::particles::math::IDENTITY).map(f32::to_bits),
        [0.0f32, -1.0, 0.0].map(f32::to_bits),
        "VU multiply/add retains its signed-zero order"
    );
}

#[test]
fn map_force_preparation_00252a34_installs_wind_without_requiring_particles() -> io::Result<()> {
    use lycoris_engine::world::EventAssets;
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        println!("skipped original-source WorldWind: LYCORIS_GAME_PATH unset");
        return Ok(());
    };
    let (mut assets, _, _) = crate::SourceAssets::open(std::path::Path::new(&path))?;
    assert_eq!(
        assets.map_wind_pack(86).err().map(|error| error.kind()),
        Some(io::ErrorKind::WouldBlock)
    );
    for map in [86, 284, 286] {
        let report = assets.prepare_map(map, &mut || false)?;
        assert!(
            !report
                .notes
                .iter()
                .any(|note| note.contains("world wind") || note.contains("effect attachment")),
            "{report:?}"
        );
        let pack = assets
            .map_wind_pack(map)?
            .ok_or_else(|| io::Error::other("original map wind absent"))?;
        assert_eq!(pack.winds.len(), 1);
        let mut winds = pack.winds.clone();
        let mut locals = Vec::new();
        let mut euler = [0.; 3];
        assets.sample_map_wind(
            &pack,
            Some(407.),
            34.29516,
            &mut locals,
            &mut euler,
            &mut winds,
        )?;
        let sampled = winds.clone();
        let saved_locals = locals.clone();
        let saved_euler = euler;
        assets.sample_map_wind(&pack, None, 34.29516, &mut locals, &mut euler, &mut winds)?;
        assert_eq!(
            winds, sampled,
            "SetValues halt retains magnitude/randomness"
        );
        for (index, (local, saved)) in locals.iter().zip(&saved_locals).enumerate() {
            // Non-hierarchy nodes may carry NaNs in unused authored lanes;
            // a halted writer must preserve their bits, not NaN==NaN.
            assert_eq!(
                local.rotation.map(f32::to_bits),
                saved.rotation.map(f32::to_bits),
                "node{index} rotation"
            );
            assert_eq!(
                local.position.map(f32::to_bits),
                saved.position.map(f32::to_bits),
                "node{index} position"
            );
            assert_eq!(
                local.scale.map(f32::to_bits),
                saved.scale.map(f32::to_bits),
                "node{index} scale"
            );
        }
        assert_eq!(euler, saved_euler);
        let animation = pack
            .animation
            .as_ref()
            .ok_or_else(|| io::Error::other("map wind SAF absent"))?;
        let mut direct = lycoris_assets::animation::Pose::prepare(animation.parsed.animation())?;
        let mut scratch = lycoris_assets::animation::Scratch::new();
        scratch.prepare(animation.parsed.animation())?;
        lycoris_assets::animation::sample_into(
            animation.parsed.animation(),
            407.,
            true,
            &mut direct,
            &mut scratch,
        )?;
        for scalar in direct.scalars() {
            if animation.bindings[scalar.track] != Some(winds[0].node) {
                continue;
            }
            match scalar.type_id {
                302 => assert_eq!(winds[0].magnitude, scalar.value, "SetValue0x0023C2CC"),
                304 => assert_eq!(winds[0].randomness, scalar.value, "SetValue0x0023C37C"),
                _ => {}
            }
        }
        let particle_count = assets
            .map_particles
            .get(&map)
            .and_then(Option::as_ref)
            .map_or(0, |pack| pack.tree.len());
        if map == 286 {
            assert_eq!(particle_count, 0, "original wind-only fixture");
        }
        println!(
            "map{map} wind{winds:?} particle_count{particle_count} bytes{}",
            pack.retained_bytes()
        );
    }
    let bytes = assets.counts().map_wind_bytes;
    assert!(bytes > 0 && bytes <= 64 * 1024 * 1024);
    // Verification maps, not production selectors: no WorldWind is authored
    // in the existing map1/map6 and 500/501 cutscene fixtures.
    for map in [1, 6, 500, 501] {
        assets.prepare_map(map, &mut || false)?;
        assert!(
            assets.map_wind_pack(map)?.is_none(),
            "unexpected wind in map{map}"
        );
    }
    Ok(())
}
