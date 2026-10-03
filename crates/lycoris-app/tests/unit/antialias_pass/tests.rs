use super::*;
use lycoris_engine::world::global_visual::CopyPlan;

fn render_state() -> Result<RenderState, Box<dyn std::error::Error>> {
    let requested = std::env::var("LYCORIS_AA_GPU_BACKEND").unwrap_or_else(|_| "dx12".into());
    let backends = match requested.as_str() {
        "dx12" => wgpu::Backends::DX12,
        "vulkan" => wgpu::Backends::VULKAN,
        _ => {
            return Err(
                std::io::Error::other("LYCORIS_AA_GPU_BACKEND must be dx12 or vulkan").into(),
            );
        }
    };
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    eprintln!(
        "AA_GPU requested={requested} adapter={:?}",
        adapter.get_info()
    );
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let renderer =
        egui_wgpu::Renderer::new(&device, wgpu::TextureFormat::Rgba8Unorm, Default::default());
    Ok(RenderState {
        adapter,
        available_adapters: Vec::new(),
        instance,
        device,
        queue,
        target_format: wgpu::TextureFormat::Rgba8Unorm,
        renderer: std::sync::Arc::new(egui::epaint::mutex::RwLock::new(renderer)),
        surface_config: egui_wgpu::SurfaceConfig::LOW_LATENCY,
    })
}

fn assert_pixels(actual: &[u8], expected: &[u8], context: &str) {
    let first = actual
        .iter()
        .zip(expected)
        .enumerate()
        .find(|(_, (left, right))| left != right)
        .map(|(index, (left, right))| (index, *left, *right));
    let different = actual
        .iter()
        .zip(expected)
        .filter(|(left, right)| left != right)
        .count();
    assert!(
        actual.len() == expected.len() && different == 0,
        "{context}: lengths={}/{} different_bytes={different} first={first:?}",
        actual.len(),
        expected.len()
    );
}

#[test]
#[ignore = "bounded native AA GPU arithmetic/readback gate"]
fn gpu_all_pixels_match_native_cpu_strips_fields_blends_and_keep_raw_alpha()
-> Result<(), Box<dyn std::error::Error>> {
    let render = render_state()?;
    let source: Vec<u8> = (0usize..576 * 416)
        .flat_map(|index| {
            let x = index % 576;
            let y = index / 576;
            [
                (x * 37 + y * 13) as u8,
                (x * 3 + y * 73) as u8,
                (x * 67 + y * 7) as u8,
                (x * 19 + y * 29) as u8,
            ]
        })
        .collect();
    for progressive in [false, true] {
        let config = CopyConfig::ordinary(progressive);
        let preceding: Vec<u8> = (0usize..640 * config.display_height as usize)
            .flat_map(|index| {
                [
                    (index * 17) as u8,
                    (255usize.wrapping_sub(index * 23)) as u8,
                    (index * 53) as u8,
                    (index * 11) as u8,
                ]
            })
            .collect();
        let mut pass = AntialiasPass::new(&render, config)?;
        let accumulating = CopyOperation {
            sequence: 1,
            source_generation: 1,
            source_tick: 4182,
            prepared_identity: [5; 32],
            plan: CopyPlan::compile(config, 0.1f32.to_bits(), 1, 0)?,
            field: 0,
        };
        assert!(
            pass.copy(&render, accumulating)
                .unwrap_err()
                .contains("preceding H")
        );
        for field in 0..=u8::from(!progressive) {
            pass.import(&render, &source, &preceding)?;
            let mut expected = preceding.clone();
            for (index, blend) in [0.0f32, 0.1, 0.1, 1.0].into_iter().enumerate() {
                let plan =
                    CopyPlan::compile(config, blend.to_bits(), index as u64 + 1, index as u8 & 1)?;
                let operation = CopyOperation {
                    plan,
                    field,
                    sequence: index as u64 + 1,
                    ..accumulating
                };
                expected =
                    lycoris_render::antialias_copy::copy_pixels(&source, &expected, plan, field)?;
                pass.copy(&render, operation)?;
                let (actual_s, actual_h) = pass.read_images(&render)?;
                assert_pixels(&actual_s, &source, "S changed while copying H");
                assert_pixels(
                    &actual_h,
                    &expected,
                    &format!("mode={progressive} field={field} blend={blend}: strip/filter/ALPHA"),
                );
                let display = read_texture(&render, &pass.display)?;
                assert!(display.chunks_exact(4).all(|pixel| pixel[3] == 255));
                assert!(
                    display
                        .chunks_exact(4)
                        .zip(actual_h.chunks_exact(4))
                        .all(|(display, native)| display[..3] == native[..3])
                );
            }
        }
        pass.retire(&render);
    }
    Ok(())
}

#[test]
#[ignore = "bounded native AA GPU restore gate"]
fn gpu_import_displays_exact_h_without_recopying_and_next_accumulation_matches()
-> Result<(), Box<dyn std::error::Error>> {
    let render = render_state()?;
    let config = CopyConfig::ordinary(false);
    let source = vec![255; 576 * 416 * 4];
    let initial = vec![0; 640 * 224 * 4];
    let plan = CopyPlan::compile(config, 0.1f32.to_bits(), 2, 1)?;
    let operation = CopyOperation {
        sequence: 7,
        source_generation: 2,
        source_tick: 4182,
        prepared_identity: [8; 32],
        plan,
        field: 1,
    };
    let mut warm = AntialiasPass::new(&render, config)?;
    warm.import(&render, &source, &initial)?;
    warm.copy(&render, operation)?;
    let (s, h) = warm.read_images(&render)?;
    assert!(h.chunks_exact(4).all(|pixel| pixel == [23, 23, 23, 12]));
    let mut cold = AntialiasPass::new(&render, config)?;
    cold.import(&render, &s, &h)?;
    let (cold_s, cold_h) = cold.read_images(&render)?;
    assert_pixels(&cold_s, &s, "first imported S");
    assert_pixels(&cold_h, &h, "first imported H without Copy");
    let next = CopyOperation {
        sequence: 8,
        field: 0,
        ..operation
    };
    warm.copy(&render, next)?;
    cold.copy(&render, next)?;
    let warm_h = warm.read_images(&render)?.1;
    assert_pixels(&warm_h, &cold.read_images(&render)?.1, "future warm/cold H");
    assert!(
        warm_h
            .chunks_exact(4)
            .all(|pixel| pixel == [44, 44, 44, 12])
    );
    warm.retire(&render);
    cold.retire(&render);
    Ok(())
}

#[test]
#[ignore = "actual USA commands through production Presenter and drained cold H; bounded GPU"]
fn production_presenter_pending_aa_cold_first_h_preference_refresh_and_future()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::playback::{FrameBufferSets, PacketSlot};
    use lycoris_engine::{
        commands::{
            DecodedCommand,
            request::{EffectCommand, EngineRequest, RequestOrigin},
        },
        world::{World, global_visual::ORDINARY_USA_VIRTUAL_GS},
    };
    use std::{sync::Arc, time::Instant};
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../game_iso/game.iso")
        });
    let (mut assets, build, _) = lycoris_session_assets::SourceAssets::open(&path)?;
    let identity = lycoris_session_assets::native_visual::qualify(&path, &assets, build)?
        .ok_or("actual USA ordinary provider did not qualify")?;
    assert_eq!(identity, ORDINARY_USA_VIRTUAL_GS);
    let payload = assets
        .payload(false, 500, 3)?
        .ok_or("actual event500/script3 absent")?;
    assert_eq!(
        lycoris_core::sha256::Sha256::digest_hex(&payload),
        "9bc7db1209834d72f13d955e67b99b56f1337c19d933a8078b055f06ae532012"
    );
    let script = lycoris_formats::evd::Script::parse_slice(&payload, payload.len(), 65_536)?;
    let apply =
        |world: &mut World, assets: &mut lycoris_session_assets::SourceAssets, offset: usize| {
            let command = DecodedCommand::from_instruction(&script.script.instruction(offset)?)?;
            world.execute(
                assets,
                EngineRequest::Effect(EffectCommand {
                    origin: RequestOrigin {
                        tick: world.global_visual.main_loop_serial,
                        slot: 2,
                        mode: 1,
                        script: 3,
                    },
                    command,
                }),
            )
        };
    let render = render_state()?;
    let mut world = World::new(build, Default::default());
    world.global_visual.install_virtual_gs(identity)?;
    let warm_sets = Arc::new(FrameBufferSets::new(3));
    let warm_slot = PacketSlot::new(Arc::clone(&warm_sets));
    let cold_sets = Arc::new(FrameBufferSets::new(3));
    let cold_slot = PacketSlot::new(Arc::clone(&cold_sets));
    let mut scene = crate::scene_pass::PreparedSceneContent::default();
    scene.prepare_picture(&[], &[], None, None, Default::default(), None)?;
    let scene = Arc::new(scene);
    let publish = |slot: &PacketSlot,
                   cpu: &lycoris_engine::world::global_visual::GlobalVisualState|
     -> Result<(), String> {
        let mut packet = slot
            .sets()
            .acquire()
            .ok_or("native test exhausted its three prepared sets")?;
        packet.epoch = 7;
        packet.tick = lycoris_core::Tick(cpu.main_loop_serial);
        // This is an identified clear-only prepared-list fixture, not a
        // substitute for the unavailable historical map135 scene or H.
        packet.prepared_identity = [cpu.main_loop_serial.saturating_add(1) as u8; 32];
        packet.global_visual = cpu.clone();
        packet.prepared_scene = Arc::clone(&scene);
        if let Some(packet) = slot.publish(packet, Instant::now()) {
            slot.sets().release(packet);
            return Err("native test FIFO unexpectedly refused a prepared boundary".into());
        }
        Ok(())
    };
    let mut warm = crate::presentation::Presenter::with_script_camera();
    publish(&warm_slot, &world.global_visual)?;
    assert!(
        warm.present(&render, &warm_slot, 7),
        "startup: {:?}",
        warm.state()
    );
    warm.mark_painted(true);
    for tick in 1..=3 {
        world
            .global_visual
            .begin_main_loop(&mut world.application.flags_174)?;
        if tick == 1 {
            apply(&mut world, &mut assets, 0xf5c)?;
        }
        if tick == 3 {
            apply(&mut world, &mut assets, 0x110c)?;
        }
        publish(&warm_slot, &world.global_visual)?;
        assert!(
            warm.present(&render, &warm_slot, 7),
            "Run{tick}: {:?}",
            warm.state()
        );
        warm.mark_painted(true);
    }
    let media = warm
        .export_native_media(&render, 3)?
        .ok_or("production presenter exported no native cut")?;
    assert!(world.global_visual.rebuild_requested);
    assert_eq!(world.global_visual.blend_bits, 1.0f32.to_bits());
    assert_eq!(
        world.global_visual.plans[usize::from(world.global_visual.active_bank)]
            .unwrap()
            .coefficient,
        12
    );
    assert!(media.history.chunks_exact(4).all(|pixel| pixel[3] == 12));
    let wire = serde_json::to_vec(&media)?;
    let media: crate::native_visual::NativeMediaState = serde_json::from_slice(&wire)?;
    let mut cold = crate::presentation::Presenter::with_script_camera();
    let png_path = std::env::temp_dir().join(format!(
        "lycoris-native-h-{}-{}.png",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    cold.capture = Some((3, png_path.clone()));
    cold.stage_native_media(Some(media.clone()), 3)?;
    publish(&cold_slot, &world.global_visual)?;
    assert!(
        cold.present(&render, &cold_slot, 7),
        "cold import: {:?}",
        cold.state()
    );
    let first = cold
        .export_native_media(&render, 3)?
        .ok_or("cold imported H absent")?;
    assert!(
        first == media,
        "cold import must not issue a Draw, Copy or video event"
    );
    assert_pixels(
        &first.history,
        &media.history,
        "production first imported H",
    );
    let mut png =
        png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&png_path)?)).read_info()?;
    let mut pixels = vec![
        0;
        png.output_buffer_size()
            .ok_or("native PNG decode size absent")?
    ];
    let info = png.next_frame(&mut pixels)?;
    assert_eq!((info.width, info.height), (640, 224));
    pixels.truncate(info.buffer_size());
    let mut sealed = media.history.clone();
    for pixel in sealed.chunks_exact_mut(4) {
        pixel[3] = 255;
    }
    assert_pixels(&pixels, &sealed, "production cold native-H PNG");
    let receipt: serde_json::Value =
        serde_json::from_slice(&std::fs::read(png_path.with_extension("json"))?)?;
    let retained = serde_json::to_value(&media)?;
    for name in [
        "cpu",
        "prepared",
        "completed",
        "last_copy",
        "field",
        "vsync",
        "event_serial",
        "copy_serial",
        "finished",
        "half",
    ] {
        assert_eq!(
            receipt[name], retained[name],
            "cold native-H receipt changed {name}"
        );
    }
    assert!(
        receipt["submitted"].is_null(),
        "cold first H submitted a Draw"
    );
    assert_eq!(
        receipt["journal_head_hash"],
        retained["journal"]["head_hash"]
    );
    drop(png);
    std::fs::remove_file(&png_path)?;
    std::fs::remove_file(png_path.with_extension("json"))?;
    cold.set_texture_filter(crate::materials::TextureFilter::Nearest);
    publish(&cold_slot, &world.global_visual)?;
    assert!(
        cold.present(&render, &cold_slot, 7),
        "sampler refresh: {:?}",
        cold.state()
    );
    let refreshed = cold
        .export_native_media(&render, 3)?
        .ok_or("sampler refresh lost native H")?;
    assert!(
        refreshed == first,
        "sampler refresh changed the retained native media cut"
    );
    // Give both continuations the same accepted paint event after the cut.
    warm.mark_painted(true);
    cold.mark_painted(true);
    world
        .global_visual
        .begin_main_loop(&mut world.application.flags_174)?;
    publish(&warm_slot, &world.global_visual)?;
    publish(&cold_slot, &world.global_visual)?;
    assert!(
        warm.present(&render, &warm_slot, 7),
        "warm future: {:?}",
        warm.state()
    );
    assert!(
        cold.present(&render, &cold_slot, 7),
        "cold future: {:?}",
        cold.state()
    );
    // The queue can finish the warm Draw before the cold Draw. Admit both
    // actual FinishPainting receipts before the matched VSync below, so this
    // is one common accepted event sequence rather than driver timing fitted
    // to identical calls. Export performs the production receipt drain.
    let warm_draw = warm
        .export_native_media(&render, 4)?
        .ok_or("warm completed future Draw cut absent")?;
    let cold_draw = cold
        .export_native_media(&render, 4)?
        .ok_or("cold completed future Draw cut absent")?;
    assert!(
        warm_draw == cold_draw,
        "matched future Draw receipts produced unequal native media"
    );
    warm.mark_painted(true);
    cold.mark_painted(true);
    let warm_next = warm
        .export_native_media(&render, 4)?
        .ok_or("warm future cut absent")?;
    let cold_next = cold
        .export_native_media(&render, 4)?
        .ok_or("cold future cut absent")?;
    assert!(
        warm_next == cold_next,
        "common future production events produced unequal native media"
    );
    assert_pixels(
        &warm_next.history,
        &cold_next.history,
        "production next H after pending1/active.1",
    );
    assert_eq!(warm_slot.dropped(), 0);
    assert_eq!(cold_slot.dropped(), 0);
    // An epoch retirement must recycle the retained next prepared lists.
    assert!(!warm.present(&render, &warm_slot, 8));
    assert!(!cold.present(&render, &cold_slot, 8));
    assert_eq!(warm_sets.free_sets(), 3);
    assert_eq!(cold_sets.free_sets(), 3);
    Ok(())
}
