use super::*;
use lycoris_engine::commands::DecodedCommand;
use lycoris_render::antialias_copy::{NativeCopyHistory, SOURCE_BYTES};

fn cpu() -> GlobalVisualState {
    let mut cpu = GlobalVisualState::default();
    cpu.install_virtual_gs(ORDINARY_USA_VIRTUAL_GS).unwrap();
    cpu
}
fn write_aa(cpu: &mut GlobalVisualState, bits: u32, flags: &mut u8) {
    let mut operands = [0; 8];
    operands[..4].copy_from_slice(&bits.to_le_bytes());
    let command = DecodedCommand::from_instruction(&lycoris_formats::evd::Instruction {
        offset: 0xf5c,
        header: 0x0001_0268,
        operands: &operands,
    })
    .unwrap();
    assert!(cpu.command(&command, flags).unwrap());
}
fn picture(tick: u64) -> PreparedStamp {
    PreparedStamp {
        tick,
        identity: [tick.saturating_add(1) as u8; 32],
    }
}

#[test]
fn persistence_media_retains_disabled_history_and_rejects_corruption() {
    let mut cpu = cpu();
    let state = cpu.persistence.as_mut().unwrap();
    state.enabled = false;
    state.capture_coefficient_bits = 0.25f32.to_bits();
    let decoded = CpuWire::from_owner(&cpu).unwrap().decode().unwrap();
    assert_eq!(decoded.persistence, cpu.persistence);

    let pixels: Vec<_> = (0..128 * 256 * 4).map(|index| (index * 17) as u8).collect();
    let saved = PersistenceMediaState::new(Some(pixels.clone())).unwrap();
    let wire = serde_json::to_vec(&saved).unwrap();
    let mut restored: PersistenceMediaState = serde_json::from_slice(&wire).unwrap();
    restored.validate().unwrap();
    assert_eq!(restored.history.as_deref(), Some(pixels.as_slice()));
    restored.history.as_mut().unwrap()[19] ^= 0x80;
    assert!(restored.validate().unwrap_err().contains("hash"));
    assert!(PersistenceMediaState::new(Some(vec![0; 128 * 256 * 4 - 1])).is_err());
    assert_eq!(
        PersistenceMediaState::new(None).unwrap(),
        PersistenceMediaState::default()
    );
}

#[test]
fn ordinary_persistence_save_names_the_completed_picture_without_virtual_gs() {
    let cpu = GlobalVisualState::default();
    assert!(!cpu.source_qualified_video());
    let original = PersistenceDrawMediaState {
        cut_tick: 72,
        prepared: picture(72),
        pixels: PersistenceMediaState::new(Some(
            (0..128 * 256 * 4)
                .map(|offset| (offset / 4 + offset % 4 * 37) as u8)
                .collect(),
        ))
        .unwrap(),
    };
    let encoded = serde_json::to_vec(&original).unwrap();
    let mut restored: PersistenceDrawMediaState = serde_json::from_slice(&encoded).unwrap();
    restored.validate(72).unwrap();
    assert_eq!(restored, original);
    assert!(restored.validate(73).is_err());
    restored.cut_tick = 90;
    restored.validate(90).unwrap();
    restored.cut_tick = 71;
    assert!(restored.validate(71).is_err());
    restored.cut_tick = 72;
    restored.pixels.history.as_mut().unwrap()[16385] ^= 1;
    assert!(restored.validate(72).is_err());
}
fn finish(video: &mut NativeVideo, tick: u64) -> CompletedSource {
    let source = video.draw_submitted(picture(tick)).unwrap();
    video.finish(source).unwrap();
    source
}

#[test]
fn ordinary_virtual_field_follows_accepted_vsync_and_all_auto_gates() {
    let mut cpu = cpu();
    let mut flags = 0;
    write_aa(&mut cpu, 0.1f32.to_bits(), &mut flags);
    cpu.begin_main_loop(&mut flags).unwrap();
    let mut video = NativeVideo::new(&cpu, picture(1)).unwrap();
    finish(&mut video, 1);
    // FIELD starts1. Neither the Run number nor tick9_999 enters it.
    assert_eq!(video.field, 1);
    assert!(video.vsync(false, true, false, false).unwrap().is_none());
    assert_eq!(video.field, 0);
    assert!(video.vsync(true, false, false, false).unwrap().is_none());
    assert!(video.vsync(true, true, true, false).unwrap().is_none());
    assert!(video.vsync(true, true, false, true).unwrap().is_none());
    let first = video.vsync(true, true, false, false).unwrap().unwrap();
    assert_eq!(first.field, 0);
    assert_eq!(first.plan.coefficient, 12);
    let second = video.vsync(true, true, false, false).unwrap().unwrap();
    assert_eq!(second.field, 1);
    assert_eq!(second.source_generation, first.source_generation);
    assert_eq!(second.sequence, first.sequence + 1);
    video.prepared_and_half(picture(9_999)).unwrap();
    assert!(video.vsync(true, true, false, false).unwrap().is_none());
}

#[test]
fn swap_uses_old_packet_and_named_draw_not_newly_prepared_picture() {
    let mut cpu = cpu();
    let mut video = NativeVideo::new(&cpu, picture(0)).unwrap();
    finish(&mut video, 0);
    let bootstrap = video.startup_copy().unwrap();
    assert!(!bootstrap.plan.enabled);
    let mut flags = 0;
    write_aa(&mut cpu, 0.1f32.to_bits(), &mut flags);
    cpu.begin_main_loop(&mut flags).unwrap();
    let first = video.main_loop(&cpu).unwrap().unwrap();
    assert!(!first.plan.enabled);
    assert_eq!(first.source_tick, 0);
    let receipt = video.draw_submitted(picture(0)).unwrap();
    video.prepared_and_half(picture(1)).unwrap();
    let mut next = cpu.clone();
    write_aa(&mut next, 1.0f32.to_bits(), &mut flags);
    next.begin_main_loop(&mut flags).unwrap();
    assert!(video.main_loop(&next).unwrap_err().contains("receipt"));
    assert!(
        video
            .finish(CompletedSource {
                tick: 400,
                ..receipt
            })
            .is_err()
    );
    video.finish(receipt).unwrap();
    let second = video.main_loop(&next).unwrap().unwrap();
    assert_eq!(second.plan.coefficient, 12);
    assert_eq!(
        next.plans[usize::from(next.active_bank)]
            .unwrap()
            .coefficient,
        128
    );
    assert_eq!(second.source_tick, 0);
    assert_eq!(video.prepared.tick, 1);
    let mut skipped = next.clone();
    skipped.begin_main_loop(&mut flags).unwrap();
    skipped.begin_main_loop(&mut flags).unwrap();
    assert!(video.main_loop(&skipped).unwrap_err().contains("skipped"));
}

#[test]
fn pending_setter_drained_media_restores_first_h_then_same_future_pixels() {
    let mut cpu = cpu();
    let mut flags = 0;
    let mut video = NativeVideo::new(&cpu, picture(0)).unwrap();
    let source = finish(&mut video, 0);
    let overwrite = video.startup_copy().unwrap();
    let source_rgba: Vec<u8> = (0..SOURCE_BYTES)
        .map(|index| (index.wrapping_mul(37) >> 3) as u8)
        .collect();
    let mut pixels = NativeCopyHistory::from_overwrite(
        1,
        ORDINARY_USA_VIRTUAL_GS,
        source,
        overwrite,
        &source_rgba,
    )
    .unwrap();
    write_aa(&mut cpu, 0.1f32.to_bits(), &mut flags);
    cpu.begin_main_loop(&mut flags).unwrap();
    pixels
        .copy(1, video.main_loop(&cpu).unwrap().unwrap())
        .unwrap();
    let next_source = finish(&mut video, 0);
    pixels.complete_draw(1, next_source, &source_rgba).unwrap();
    // A task callback has requested1, while the active packet remains.1.
    write_aa(&mut cpu, 1.0f32.to_bits(), &mut flags);
    video.cpu = cpu.clone();
    video.prepared_and_half(picture(1)).unwrap();
    let media = video
        .export(
            pixels.source_rgba().to_vec(),
            pixels.display_rgba().to_vec(),
            PersistenceMediaState::new(Some(vec![37; 128 * 256 * 4])).unwrap(),
        )
        .unwrap();
    let wire = serde_json::to_vec(&media).unwrap();
    let decoded: NativeMediaState = serde_json::from_slice(&wire).unwrap();
    assert_eq!(decoded.persistence, media.persistence);
    assert_eq!(
        decoded.cpu.persistence,
        cpu.persistence.map(|state| state.words().to_vec())
    );
    let mut cold = decoded.restore(&cpu, picture(1)).unwrap();
    assert!(
        decoded.history == pixels.display_rgba(),
        "first restored H differs from saved H"
    );
    assert_eq!(cold.copy_serial, video.copy_serial);
    assert_eq!(
        cold.cpu.plans[usize::from(cold.cpu.active_bank)]
            .unwrap()
            .coefficient,
        12
    );
    assert!(cold.cpu.rebuild_requested);
    cpu.begin_main_loop(&mut flags).unwrap();
    let warm_operation = video.main_loop(&cpu).unwrap().unwrap();
    let cold_operation = cold.main_loop(&cpu).unwrap().unwrap();
    assert_eq!(warm_operation, cold_operation);
    assert_eq!(warm_operation.plan.coefficient, 12);
    let warm_pixels = lycoris_render::antialias_copy::copy_pixels(
        &source_rgba,
        pixels.display_rgba(),
        warm_operation.plan,
        warm_operation.field,
    )
    .unwrap();
    let cold_pixels = lycoris_render::antialias_copy::copy_pixels(
        &decoded.source,
        &decoded.history,
        cold_operation.plan,
        cold_operation.field,
    )
    .unwrap();
    assert!(
        warm_pixels == cold_pixels,
        "same admitted future Copy produced different warm/cold pixels"
    );
    let mut missing_h = decoded.clone();
    missing_h.history.clear();
    assert!(missing_h.validate().is_err());
    let mut altered = decoded.clone();
    altered.history[19] ^= 1;
    assert!(altered.validate().is_err());
    let mut wrong_packet = decoded.clone();
    wrong_packet.last_copy.plan.blend_bits = 1.0f32.to_bits();
    assert!(wrong_packet.validate().is_err());
    let mut wrong_tick = decoded.clone();
    wrong_tick.prepared.tick += 1;
    assert!(wrong_tick.validate().is_err());
    let mut wrong_cpu = cpu.clone();
    wrong_cpu.blend_bits = 0;
    assert!(decoded.restore(&wrong_cpu, picture(1)).is_err());
    assert!(decoded.restore(&video.cpu, picture(2)).is_err());
}

#[test]
fn event_prefix_is_bounded_explicit_and_tamper_checked() {
    let mut video = NativeVideo::new(&cpu(), picture(0)).unwrap();
    for _ in 0..1100 {
        assert!(video.vsync(true, true, false, false).unwrap().is_none());
    }
    assert_eq!(video.journal.events.len(), 1024);
    assert!(video.journal.prefix_serial > 0);
    video.journal.validate(video.event_serial).unwrap();
    video.journal.events.front_mut().unwrap().field ^= 1;
    assert!(video.journal.validate(video.event_serial).is_err());
}

#[test]
fn accumulating_startup_and_undrained_cut_fail_closed() {
    let mut cpu = cpu();
    let mut flags = 0;
    write_aa(&mut cpu, 0.1f32.to_bits(), &mut flags);
    cpu.begin_main_loop(&mut flags).unwrap();
    // The first old0 packet is usable, but a later warm.1 start has no H.
    cpu.begin_main_loop(&mut flags).unwrap();
    let mut video = NativeVideo::new(&cpu, picture(2)).unwrap();
    let source = video.draw_submitted(picture(1)).unwrap();
    assert!(
        video
            .export(
                vec![0; SOURCE_BYTES],
                vec![0; 640 * 224 * 4],
                PersistenceMediaState::default()
            )
            .is_err()
    );
    video.finish(source).unwrap();
    assert!(video.startup_copy().unwrap_err().contains("retained H"));
}

#[test]
#[ignore = "reads real USA source"]
fn real_source_qualifies_ordinary_usa_virtual_gs() {
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../game_iso/game.iso")
        });
    let (mut assets, build, _) = lycoris_session_assets::SourceAssets::open(&path).unwrap();
    assert_eq!(
        lycoris_session_assets::native_visual::qualify(&path, &assets, build).unwrap(),
        Some(ORDINARY_USA_VIRTUAL_GS)
    );
    let payload = assets.payload(false, 500, 3).unwrap().unwrap();
    assert_eq!(
        lycoris_core::sha256::Sha256::digest_hex(&payload),
        "9bc7db1209834d72f13d955e67b99b56f1337c19d933a8078b055f06ae532012"
    );
    let script =
        lycoris_formats::evd::Script::parse_slice(&payload, payload.len(), 65_536).unwrap();
    let mut world = lycoris_engine::world::World::new(build, Default::default());
    world
        .global_visual
        .install_virtual_gs(ORDINARY_USA_VIRTUAL_GS)
        .unwrap();
    for (tick, offset, bits) in [
        (4182, 0xf5c, 0.1f32.to_bits()),
        (4344, 0x110c, 1.0f32.to_bits()),
    ] {
        let command =
            DecodedCommand::from_instruction(&script.script.instruction(offset).unwrap()).unwrap();
        world
            .execute(
                &mut assets,
                lycoris_engine::commands::request::EngineRequest::Effect(
                    lycoris_engine::commands::request::EffectCommand {
                        origin: lycoris_engine::commands::request::RequestOrigin {
                            tick,
                            slot: 2,
                            mode: 1,
                            script: 3,
                        },
                        command,
                    },
                ),
            )
            .unwrap();
        assert_eq!(world.global_visual.blend_bits, bits);
        assert!(world.global_visual.rebuild_requested);
        assert_eq!(
            world.global_visual.copy_serial, 0,
            "the setter must not grant a Copy"
        );
        world
            .global_visual
            .begin_main_loop(&mut world.application.flags_174)
            .unwrap();
    }
}

fn normal_save_field_session() -> std::io::Result<(
    lycoris_engine::session::PlaybackSession,
    u32,
    std::path::PathBuf,
)> {
    use crate::playback::{PlayRequest, start_session};
    use lycoris_engine::game_state::SeedSource;
    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let source = std::env::var_os("LYCORIS_GAME_PATH")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| workspace.join("game_iso/game.iso"));
    let save = lycoris_engine::normal_save::decode(&std::fs::read(workspace.join(
        "inventory/engine-accuracy-work/P16-P25-P26/usa-reaudit/save-load-written-reload-final-21/saves/slot-99.radiatasave",
    ))?)?;
    let (assets, build, _) = lycoris_session_assets::SourceAssets::open(&source)?;
    assert_eq!(build, lycoris_core::GameBuild::Usa);
    let seed = assets
        .session_initializer_assets()?
        .from_normal_save(&save)?;
    let expected_map = seed
        .ready()
        .and_then(|ready| ready.entry.active_map)
        .ok_or_else(|| {
            std::io::Error::other("normal-save fixture has no native field destination")
        })?;
    let request = PlayRequest {
        accuracy_preview: true,
        game_path: source,
        file: 990,
        script: 256,
        mode: 3,
        seed: 0,
        fast_seed: Some(0),
        current_character: 1,
        widescreen: false,
        dialogue_mode: Default::default(),
        sound_output: 0,
        world_clock_start_ticks: 0,
        ticks: None,
        witness: None,
        fast_forward: None,
        capture_hold: None,
        window_capture_holds: Vec::new(),
        window_capture_fast_forward_lead: None,
        preload_trigger_map: false,
        starting_map: Some(990),
        session_seed: Some(seed),
        field_entry: Some(SeedSource::NormalSave),
        normal_playtime: Some(save.playtime),
        title_save_available: None,
        title_resume_flags: None,
        debug_block: false,
        player_attached: true,
        window_auto_confirm: None,
        message_auto_advance: false,
        primary_voice_source: None,
        voice_source_2: None,
        dual_voice_wait: false,
    };
    let (session, _) = start_session(&request, || false)?;
    Ok((session, expected_map, request.game_path))
}

#[test]
#[ignore = "reads real USA source and the preserved native normal-save fixture"]
fn real_ordinary_source_qualifies_host_aa_before_the_first_run_without_native_video()
-> std::io::Result<()> {
    let (mut session, _, _) = normal_save_field_session()?;
    assert!(session.world().global_visual.source_qualified_host_aa());
    assert!(!session.world().global_visual.source_qualified_video());
    assert_eq!(
        session.world().global_visual.video_provider,
        Some(lycoris_engine::world::global_visual::ORDINARY_USA_HOST_AA)
    );
    assert_eq!(
        session.world().global_visual.config,
        Some(CopyConfig::ordinary(false))
    );
    assert_eq!(session.world().global_visual.main_loop_serial, 0);
    let presenter = crate::presentation::Presenter::default();
    assert!(!presenter.native_video_active());
    assert_eq!(presenter.display_dimensions(), [1280, 720]);
    for tick in 1..=3 {
        let outcome = session.run()?;
        assert_eq!(outcome.tick.0, tick);
        let lease = session
            .lease(outcome.tick)
            .ok_or_else(|| std::io::Error::other("ordinary source lost its published snapshot"))?;
        assert!(lease.snapshot().global_visual.source_qualified_host_aa());
        assert!(!lease.snapshot().global_visual.source_qualified_video());
        assert_eq!(lease.snapshot().global_visual.event_serial, 0);
        assert_eq!(lease.snapshot().global_visual.copy_serial, 0);
        assert_eq!(lease.snapshot().global_visual.main_loop_serial, tick);
        assert_eq!(
            lease.snapshot().global_visual.config,
            Some(CopyConfig::ordinary(false))
        );
    }
    Ok(())
}

#[test]
#[ignore = "reads real USA source and the preserved native normal-save fixture"]
fn real_normal_save_field_startup_retains_every_native_cpu_boundary() -> std::io::Result<()> {
    let (mut session, expected_map, _) = normal_save_field_session()?;
    // The exact interlaced S/H owner is a reference opt-in; ordinary play uses
    // the host-resolution progressive derivative of the same CPU AA packets.
    session.configure_native_visual(ORDINARY_USA_VIRTUAL_GS)?;
    let initial = session.world().global_visual.clone();
    assert!(initial.source_qualified_video());
    assert_eq!(initial.main_loop_serial, 0);
    let mut video = NativeVideo::new(&initial, picture(0)).map_err(std::io::Error::other)?;
    finish(&mut video, 0);
    video.startup_copy().map_err(std::io::Error::other)?;
    video
        .prepared_and_half(picture(0))
        .map_err(std::io::Error::other)?;
    for tick in 1..=64 {
        let outcome = session.run()?;
        assert_eq!(
            outcome.tick.0, tick,
            "normal-save Run lost its tick boundary"
        );
        assert!(outcome.publication_refused.is_none());
        let live = session.world().global_visual.clone();
        let lease = session
            .lease(outcome.tick)
            .ok_or_else(|| std::io::Error::other("normal-save Run lost its published snapshot"))?;
        let published = &lease.snapshot().global_visual;
        assert_eq!(*published, live, "native header changed before publication");
        assert_eq!(
            published.main_loop_serial, tick,
            "normal-save startup admitted an unpublished native MainLoop"
        );
        video.main_loop(published).map_err(std::io::Error::other)?;
        finish(&mut video, tick - 1);
        video
            .prepared_and_half(picture(tick))
            .map_err(std::io::Error::other)?;
    }
    assert_eq!(session.world().map.displayed, Some(expected_map));
    assert_eq!(video.cpu.main_loop_serial, 64);
    Ok(())
}
