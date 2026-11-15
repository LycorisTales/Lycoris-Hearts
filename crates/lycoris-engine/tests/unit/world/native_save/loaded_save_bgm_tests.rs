use super::*;
use crate::{
    bgm_control::{BgmController, QualifiedBgmInit},
    game_state::SessionSeed,
    world::PlaybackPolicy,
};
use lycoris_core::GameBuild;
use std::sync::Arc;

fn loaded_world(source: SeedSource, bank: u16, music: u16) -> io::Result<World> {
    let SessionSeed::Ready(mut seed) = SessionSeed::blank(
        GameBuild::Usa,
        "loaded-save-bgm".into(),
        Arc::from(vec![0u8; 28]),
    )?
    else {
        unreachable!()
    };
    seed.provenance.source = source;
    seed.state.config.set_saved_bgm(bank, music);
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(*seed);
    world.audio.native_bgm = Some(
        BgmController::new(QualifiedBgmInit::usa_small_ring(false)).map_err(io::Error::other)?,
    );
    Ok(world)
}

fn kinds(world: &World) -> Vec<AudioRequestKind> {
    world
        .audio_requests
        .iter()
        .map(|record| record.kind)
        .collect()
}

fn saved_track(music: u32) -> AudioRequestKind {
    AudioRequestKind::BgmSet {
        bank: 2,
        music,
        volume: LOADED_SAVE_BGM_VOLUME,
        field_08: 0,
        field_0c: 0,
        flags: 0,
    }
}

#[test]
fn a_save_made_while_bank_2_played_plays_its_track_and_holds_the_map_music() -> io::Result<()> {
    let mut world = loaded_world(SeedSource::NormalSave, 2, 72)?;
    assert!(world.install_loaded_save_bgm());
    assert_eq!(
        kinds(&world),
        vec![saved_track(72), AudioRequestKind::BgmPlay { bank: 2 }]
    );
    let controller = world.audio.native_bgm.as_ref().unwrap();
    let pending = controller.pending().expect("bank 2 is queued");
    assert_eq!(
        (pending.bank, pending.music, pending.volume),
        (2, 72, 25_000)
    );
    assert!(controller.bank2_owns());

    // The map's own music only fills bank 0's record.
    for request in [
        AudioRequestKind::BgmSet {
            bank: 0,
            music: 7,
            volume: 25_000,
            field_08: 30,
            field_0c: 0,
            flags: 2,
        },
        AudioRequestKind::BgmPlay { bank: 0 },
    ] {
        world.audio.apply(&request);
        world.push_audio_request(request);
    }
    let controller = world.audio.native_bgm.as_ref().unwrap();
    assert_eq!(controller.pending().map(|pending| pending.music), Some(72));
    assert_eq!(controller.bank(0).unwrap().music, 7);
    assert!(controller.bank2_owns());
    Ok(())
}

#[test]
fn another_saved_bank_only_stores_the_bank_2_track() -> io::Result<()> {
    for bank in [0xffff, 0, 1] {
        let mut world = loaded_world(SeedSource::NormalSave, bank, 72)?;
        world.install_loaded_save_bgm();
        assert_eq!(kinds(&world), vec![saved_track(72)], "saved bank {bank}");
        let controller = world.audio.native_bgm.as_ref().unwrap();
        assert!(controller.pending().is_none());
        assert_eq!(controller.bank(2).unwrap().music, 72);
        assert!(!controller.bank2_owns());
        world.push_audio_request(AudioRequestKind::BgmPlay { bank: 0 });
        let controller = world.audio.native_bgm.as_ref().unwrap();
        assert_eq!(controller.pending().map(|pending| pending.bank), Some(0));
    }
    Ok(())
}

#[test]
fn only_an_ordinary_loaded_save_restores_music() -> io::Result<()> {
    for source in [SeedSource::NewGame, SeedSource::Imported, SeedSource::Blank] {
        let mut world = loaded_world(source, 2, 72)?;
        assert!(world.install_loaded_save_bgm());
        assert!(kinds(&world).is_empty(), "{source:?}");
    }
    Ok(())
}

#[test]
fn the_saved_music_words_are_config_0x850_and_0x852() -> io::Result<()> {
    let mut config = crate::game_state::ConfigState::cleared()?;
    config.set_saved_bgm(0xffff, 0x0205);
    assert_eq!(&config.bytes()[0x84f..0x855], &[0, 0xff, 0xff, 5, 2, 0]);
    assert_eq!(
        (config.saved_bgm_bank(), config.saved_bank2_music()),
        (0xffff, 0x0205)
    );
    Ok(())
}
