use super::*;

#[test]
fn original_usa_passive_terrain_never_contains_a_live_owners_mutations() -> io::Result<()> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        return Ok(());
    };
    let (mut assets, _, _) = SourceAssets::open(std::path::Path::new(&path))?;
    assets.prepare_map_load(328)?;
    let resource = lycoris_engine::world::MapResource {
        map: 328,
        serial: 901,
        disk: None,
    };
    assets.select_field_landscape(resource, None)?;
    let authored = assets.landscapes[&328].as_ref().unwrap().states[0];
    let state = &mut assets
        .landscapes
        .get_mut(&328)
        .unwrap()
        .as_mut()
        .unwrap()
        .states[0];
    state.flags ^= 0x8000;
    state.origin[1] += 81.0;
    let mut runtime = lycoris_engine::world::field_landscape::Runtime::new(resource);
    assets.capture_field_landscape(&mut runtime)?;
    let passive = PreparedMapBundle::snapshot(&assets, 328);
    let copied = passive.landscapes[&328].as_ref().unwrap();
    assert_eq!(copied.states[0].flags, authored.flags);
    assert_eq!(copied.states[0].origin, authored.origin);
    assert!(copied.runtime_owner.is_none());
    for cold in [false, true] {
        if cold {
            assets.landscapes.remove(&328);
            passive.clone().install(&mut assets)?;
        }
        assets.reset_map_preparation();
        assets.select_field_landscape(resource, Some(&runtime))?;
        let restored = assets.landscapes[&328].as_ref().unwrap();
        assert_eq!(restored.states[0].flags, runtime.groups[0].flags);
        assert_eq!(restored.states[0].origin, runtime.groups[0].origin);
        let next = lycoris_engine::world::MapResource {
            serial: 902,
            ..resource
        };
        assets.select_field_landscape(next, None)?;
        assert_eq!(
            assets.landscapes[&328].as_ref().unwrap().states[0].origin,
            authored.origin
        );
    }
    Ok(())
}

#[test]
fn prepared_scene_light_writes_keep_raw_fields_boolean_order_and_last_record() -> io::Result<()> {
    use crate::background_globals::PhaseConsumers;
    use lycoris_engine::world::background_environment::LightState;
    let flare = [
        0x9a, 0x99, 0x99, 0x3e, 0, 0, 0, 0x3f, 0x8c, 0x8c, 0x8c, 0, 4, 0, 0, 1, 1, 0, 0, 0,
    ];
    let mut final_glare = [0xcc; 20];
    final_glare[..4].copy_from_slice(&0x8000_0000u32.to_le_bytes());
    final_glare[4..8].copy_from_slice(&0x7fc0_1234u32.to_le_bytes());
    final_glare[8..12].copy_from_slice(&0x8040_2010u32.to_le_bytes());
    final_glare[12] = 7;
    final_glare[13] = 8;
    final_glare[15] = 0;
    final_glare[16] = 3;
    let mut payload = Vec::new();
    for (opcode, record) in [(8u32, flare), (9, flare), (8, final_glare)] {
        payload.extend_from_slice(&opcode.to_le_bytes());
        payload.extend_from_slice(&record);
    }
    payload.extend_from_slice(&1u32.to_le_bytes());
    let mut scene = b"FSS\0".to_vec();
    for word in [payload.len() as u32, 0, 0] {
        scene.extend_from_slice(&word.to_le_bytes());
    }
    scene.extend(payload);
    let prepared = PhaseConsumers::prepare(Some(&scene), None)?.environment();
    assert_eq!(prepared.seed_rgb, None);
    assert!(!prepared.ambient_writer);
    assert!(!prepared.light_writer);
    assert_eq!(
        prepared.flare_write,
        Some(LightState {
            strength_a0: 0x3e99_999a,
            falloff_a4: 0x3f00_0000,
            colour_a8: 0x008c_8c8c,
            bytes_ac_af: [4, 0, 1, 1],
        })
    );
    assert_eq!(
        prepared.glare_write,
        Some(LightState {
            strength_a0: 0x8000_0000,
            falloff_a4: 0x7fc0_1234,
            colour_a8: 0x8040_2010,
            bytes_ac_af: [7, 8, 1, 0],
        })
    );
    let absent = PhaseConsumers::prepare(None, None)?.environment();
    assert_eq!(absent.glare_write, None);
    assert_eq!(absent.flare_write, None);
    Ok(())
}
