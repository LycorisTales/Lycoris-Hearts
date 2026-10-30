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
fn finish(video: &mut NativeVideo, tick: u64) -> CompletedSource {
    let source = video.draw_submitted(picture(tick)).unwrap();
    video.finish(source).unwrap();
    source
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
fn a_video_mode_store_restarts_the_owner_on_the_new_cdb() {
    // SystemParaCode_001 276D20 after a rebuilding MainLoop: the deleted
    // CDB's Swap plan is the old mode, so the first Copy is InitializeDB's
    // bank 0 (2B5D38), compiled with the zeroed AA enable (12A3EC).
    let mut cpu = cpu();
    let mut flags = 0;
    write_aa(&mut cpu, 0.5f32.to_bits(), &mut flags);
    cpu.begin_main_loop(&mut flags).unwrap();
    cpu.initialize_db(true).unwrap();
    assert_eq!(cpu.reset_graph, Some(1));
    let mut video = NativeVideo::new(&cpu, picture(1)).unwrap();
    finish(&mut video, 1);
    assert!(video.startup_copy().is_err());
    let copy = video.reset_copy().unwrap();
    assert!(copy.plan.config.progressive && !copy.plan.enabled);
    cpu.begin_main_loop(&mut flags).unwrap();
    assert!(video.main_loop(&cpu).unwrap().is_some());
}
