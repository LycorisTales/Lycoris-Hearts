use super::*;
use crate::{
    checkpoint::WorldState,
    message::window::{Overlay, message},
    world::{AudioRequestKind, PlaybackPolicy},
};
use lycoris_core::GameBuild;

#[test]
fn save_window_pause_publication_and_capture_survive_checkpoint_without_duplicates()
-> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.field_active = true;
    world.audio.bgm_playing_bank = Some(2);
    world.audio.bgm[2].staged_music = Some(73);
    world
        .messages
        .windows
        .set_overlay_running(Overlay::Field, true);
    assert!(world.window_send(19, message::START, None));
    let publication = world.take_audio_publication(1, 1.0);
    assert_eq!(
        publication
            .requests
            .iter()
            .map(|r| r.kind)
            .collect::<Vec<_>>(),
        vec![AudioRequestKind::BgmPause { bank: 2, fade: 60 }]
    );
    assert_eq!(world.native_save_bgm_state(), 2);
    let checkpoint = WorldState::capture(&world);
    let digest = world.seeded_digest("bgm-checkpoint".into());
    // Later soundtrack changes must not corrupt the pre-menu save bank.
    world.audio.bgm_playing_bank = Some(0);
    world.sync_save_load_audio();
    assert_eq!(world.native_save_bgm_state(), 2);
    assert!(world.take_audio_publication(1, 1.0).requests.is_empty());
    checkpoint.restore(&mut world)?;
    assert_eq!(world.seeded_digest("bgm-checkpoint".into()), digest);
    world.sync_save_load_audio();
    assert!(world.take_audio_publication(1, 1.0).requests.is_empty());
    assert_eq!(world.native_save_bgm_state(), 2);
    Ok(())
}

#[test]
fn japanese_world_capture_selects_native_layout_and_failed_export_preserves_random_state()
-> io::Result<()> {
    use crate::{
        actors::CreateOutcome,
        game_state::{PersistentGameState, SessionSeed},
        normal_save_native::NativeSaveTimestamp,
        playtime::PlayTime,
        world::application::ProcessTask,
    };
    use lycoris_formats::save::{JAPAN_LAYOUT, SaveEncoding, TitleSave};
    use std::sync::Arc;

    let mut world = World::new(GameBuild::Japan, PlaybackPolicy::default());
    let SessionSeed::Ready(mut seed) = SessionSeed::blank(
        GameBuild::Japan,
        "save-test".into(),
        Arc::from(vec![0u8; 28]),
    )?
    else {
        unreachable!()
    };
    seed.state.config.set_current_character(1);
    seed.state.config.set_party([1, 0, 0, 0, 0]);
    let person = seed.state.people.get_mut(1).unwrap();
    person.set_money(123_456);
    person.set_armor_model(9);
    person.inventory.second[99].0 = [0x03, 0x02, 7, 1];
    world.install_session_seed(*seed);
    world.field_active = true;
    world.application.installed = true;
    world.application.records[0] = ProcessTask {
        status: 7,
        number: 2,
        task_present: true,
        task_ready_byte: 1,
        flags: 0,
    };
    world.map.displayed = Some(366);
    world.playtime = Some(PlayTime::new(111));
    assert!(matches!(
        world.actors.create(1, 0, None, 0)?,
        CreateOutcome::Created(_)
    ));
    world.audio.bgm[2].staged_music = Some(517);
    let fast = FastRandom::from_seed(0x1234_5678);
    world.particles.random_mut().set_fast_state(fast);
    world.faces.set_fast_random_state(fast);
    let request = NativeSaveRequest {
        slot: 3,
        timestamp: NativeSaveTimestamp {
            year: 2026,
            month: 9,
            day: 29,
            hour: 12,
            minute: 34,
            second: 56,
        },
        encoding: SaveEncoding::Native,
        bgm_state: 2,
    };
    let encoded = world.encode_native_save(&request)?;
    assert_eq!(encoded.len(), JAPAN_LAYOUT.total_size);
    let decoded = TitleSave::decode(&encoded)?;
    assert_eq!(decoded.build(), GameBuild::Japan);
    let restored = PersistentGameState::from_decoded_title_save(decoded.bytes())?;
    assert_eq!(restored.config.field_map_and_stand(), (366, 0));
    assert_eq!(restored.people.get(1).unwrap().money(), 123_456);
    assert_eq!(restored.people.get(1).unwrap().armor_model(), 9);
    assert_eq!(
        restored.people.get(1).unwrap().inventory.second[99].0,
        [0x03, 0x02, 7, 1]
    );
    assert_eq!(&decoded.bytes()[0x8d0..0x8d4], &[2, 0, 5, 2]);
    assert_eq!(world.particles.random().parts().0.seed(), 0xc5b9_6fcb);
    assert_eq!(world.faces.fast_random_state().seed(), 0xc5b9_6fcb);

    world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .people
        .get_mut(1)
        .unwrap()
        .prefix_mut()[0x3c] = 1;
    let before_state = world.session_seed.as_ref().unwrap().state.clone();
    let before_fast = world.particles.random().parts().0.seed();
    let before_faces = world.faces.fast_random_state().seed();
    assert_eq!(
        world.encode_native_save(&request).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(world.particles.random().parts().0.seed(), before_fast);
    assert_eq!(world.faces.fast_random_state().seed(), before_faces);
    assert_eq!(world.session_seed.as_ref().unwrap().state, before_state);
    Ok(())
}
