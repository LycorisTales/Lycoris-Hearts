use super::*;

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

/// Failures come from actual source producers: a bad CLUT, exhausted overlay
/// residency, a poisoned Camp page cache and missing required Camp artwork.
/// Only explicit Preview can admit the last omission; source IO errors still
/// refuse publication and retain the preceding display and prepared owner.
#[test]
#[ignore = "bounded production overlay failure-publication GPU gate"]
fn required_overlay_failure_preserves_display_and_refuses_native_source_receipt()
-> Result<(), Box<dyn std::error::Error>> {
    use lycoris_engine::world::global_visual::{GlobalVisualState, ORDINARY_USA_VIRTUAL_GS};
    use std::sync::Arc;
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../game_iso/game.iso")
        });
    let render = render_state()?;
    let mut scene = crate::scene_pass::PreparedSceneContent::default();
    scene.prepare_picture(&[], &[], None, None, Default::default(), None)?;
    let scene = Arc::new(scene);
    for failure in 0..5 {
        let preview = failure == 4;
        let mut artwork =
            crate::live_message::OverlayAssets::load_with_font(&path, &Default::default())?;
        let frame = artwork
            .window_frame
            .as_mut()
            .ok_or("USA source window frame absent")?;
        if failure == 0 {
            frame.frame_bindings.clear();
            frame.frame_binding.clut_block = u32::MAX;
        }
        let mut message = lycoris_engine::message::TalkRuntime::default().snapshot(1);
        if failure <= 1 {
            let mut window = lycoris_engine::message::MessageBoxWindow::default();
            window.stage = lycoris_engine::message::window::box_stage::ACTIVE;
            window.flags |= 1;
            message.windows.message_box = Some(window.publish());
        }
        let mut menu = lycoris_engine::world::game_mode::CampMenu::default();
        assert!(menu.start(3));
        menu.tick_animation(19.0);
        let facts = lycoris_engine::world::camp_presentation::CampPresentation {
            party: [None; 5],
            current_character: 1,
            money: 0,
            vp_gauge: 0,
            clock: 0,
        };
        if failure == 2 {
            let page = artwork
                .camp_menu
                .as_ref()
                .ok_or("USA source Camp page absent")?;
            let mut items = Vec::new();
            let mut images = Vec::new();
            crate::camp_menu_draw::draw_full(
                &mut items,
                &mut images,
                page,
                artwork.camp_items.as_ref(),
                &menu,
                Some(&facts),
                lycoris_render::view::DisplayMode::FourThree,
                &artwork.font,
                artwork.glyph_raster().as_ref(),
                &mut Vec::new(),
            )?;
            assert!(
                !items.is_empty() && !images.is_empty(),
                "healthy Camp source drew no artwork"
            );
            page.poison_texture_cache_for_test();
        } else if failure >= 3 {
            artwork.camp_menu = None;
        }
        let artwork = Arc::new(artwork);
        let expected_code = match failure {
            0 => "overlay.compose-failed",
            1 => "overlay.composite-failed",
            2 => "overlay.camp-menu-draw-failed",
            _ => "overlay.camp-menu-unreadable",
        };
        for native in [false, true] {
            let sets = Arc::new(crate::playback::FrameBufferSets::new(3));
            let slot = PacketSlot::new(Arc::clone(&sets));
            let mut cpu = GlobalVisualState::default();
            if native {
                cpu.install_virtual_gs(ORDINARY_USA_VIRTUAL_GS)?;
            }
            let publish = |cpu: &GlobalVisualState, bad: bool| -> Result<(), String> {
                let mut packet = sets
                    .acquire()
                    .ok_or("overlay test exhausted prepared sets")?;
                packet.epoch = 7;
                packet.accuracy_preview = preview;
                packet.tick = lycoris_core::Tick(cpu.main_loop_serial);
                packet.global_visual = cpu.clone();
                packet.prepared_scene = Arc::clone(&scene);
                packet.prepared_identity = [cpu.main_loop_serial.saturating_add(1) as u8; 32];
                packet.prepared_identity[31] = u8::from(preview);
                packet.overlay.message = Some(if bad {
                    message.clone()
                } else {
                    lycoris_engine::message::TalkRuntime::default().snapshot(cpu.main_loop_serial)
                });
                if bad && failure >= 2 {
                    packet.overlay.camp_menu = Some(menu.clone());
                    packet.overlay.camp_presentation = Some(facts.clone());
                }
                // The last valid picture content is opaque white, with the
                // legacy target's normal black letterbox bars. The refused
                // work scene is black, making scene-only publication visible.
                if !bad {
                    packet.overlay.fade[0] = Some([0x80ff_ffff; 4]);
                }
                if let Some(packet) = slot.publish(packet, Instant::now()) {
                    sets.release(packet);
                    return Err("overlay test FIFO refused a packet".into());
                }
                Ok(())
            };
            let mut presenter = Presenter::with_script_camera();
            presenter.set_overlay(Some(Arc::clone(&artwork)), None);
            publish(&cpu, false)?;
            assert!(
                presenter.present(&render, &slot, 7),
                "white startup: {:?}",
                presenter.state()
            );
            presenter.mark_painted(true);
            if native {
                cpu.begin_main_loop(&mut 0)?;
                publish(&cpu, true)?;
                assert!(
                    presenter.present(&render, &slot, 7),
                    "prepare bad next list: {:?}",
                    presenter.state()
                );
                presenter.drain_native(&render)?;
            }
            let (before_source, before_display, display_width, content) = if native {
                let (source, history) = presenter
                    .native_gpu
                    .as_ref()
                    .ok_or("native S/H missing")?
                    .read_images(&render)?;
                let height = u32::try_from(
                    presenter
                        .native_video
                        .as_ref()
                        .ok_or("native video missing")?
                        .config()
                        .display_height,
                )?;
                (Some(source), history, 640, [0, 0, 640, height])
            } else {
                let view = presenter.view.as_ref().ok_or("healthy work view missing")?;
                let width = view.target.width;
                let height = view.target.height;
                let aspect = lycoris_render::view::frame_aspect(
                    presenter.display,
                    lycoris_render::view::Presentation::Display,
                    [width as f32, height as f32],
                );
                (
                    None,
                    crate::antialias_pass::read_texture(&render, &view.texture)?,
                    width,
                    crate::picture_placement::content_rect(width, height, aspect)?,
                )
            };
            let initial_mismatch = before_display
                .chunks_exact(4)
                .enumerate()
                .find(|(index, pixel)| {
                    let x = *index as u32 % display_width;
                    let y = *index as u32 / display_width;
                    let inside = x >= content[0]
                        && x < content[0] + content[2]
                        && y >= content[1]
                        && y < content[1] + content[3];
                    let expected = if inside { [255; 3] } else { [0; 3] };
                    pixel[..3] != expected
                })
                .map(|(index, pixel)| (index, [pixel[0], pixel[1], pixel[2], pixel[3]]));
            assert!(
                initial_mismatch.is_none(),
                "healthy native={native} display was not white content with its normal black bars: first={initial_mismatch:?}"
            );
            let before_completed = presenter
                .native_video
                .as_ref()
                .and_then(|video| video.completed);
            let before_tick = presenter.uploaded_tick();
            if failure == 1 {
                presenter.overlay_pass =
                    Some(crate::overlay_pass::OverlayPass::with_texture_budget(
                        &render.device,
                        &render.queue,
                        0,
                    )?);
            }
            if native {
                cpu.begin_main_loop(&mut 0)?;
            } else {
                cpu.main_loop_serial = 1;
            }
            publish(&cpu, true)?;
            if preview {
                assert!(
                    presenter.present(&render, &slot, 7),
                    "explicit Preview omission: {:?}",
                    presenter.state()
                );
                assert!(
                    presenter
                        .notes()
                        .iter()
                        .any(|note| note.contains(expected_code)
                            && note.contains("explicit Preview omission"))
                );
                assert!(presenter.picture_failure(cpu.main_loop_serial).is_none());
                assert_eq!(slot.dropped(), 0);
                assert!(!presenter.present(&render, &slot, 8));
                assert_eq!(sets.free_sets(), 3);
                continue;
            }
            assert!(
                !presenter.present(&render, &slot, 7),
                "{expected_code} native={native} was admitted"
            );
            assert!(
                matches!(presenter.state(), PresentationState::Failed { message } if message.contains(expected_code)),
                "{expected_code} native={native}: {:?}",
                presenter.state()
            );
            assert_eq!(presenter.uploaded_tick(), before_tick);
            assert!(presenter.texture().is_some(), "previous display was hidden");
            let display = if native {
                let video = presenter
                    .native_video
                    .as_ref()
                    .ok_or("refusal lost native owner")?;
                assert_eq!(video.completed, before_completed);
                assert!(
                    video.submitted.is_none() && presenter.native_receipt.is_none(),
                    "incomplete S got a Draw receipt"
                );
                assert_eq!(
                    presenter
                        .native_prepared
                        .as_ref()
                        .and_then(|list| list.packet.as_ref())
                        .map(|packet| packet.tick.0),
                    before_tick,
                    "refusal dropped the previous prepared owner"
                );
                let retained = format!("{video:?}");
                assert!(
                    presenter
                        .export_native_media(&render, cpu.main_loop_serial)
                        .is_err(),
                    "terminal failed cut was exported"
                );
                presenter.mark_painted(true);
                assert!(
                    retained
                        == format!(
                            "{:?}",
                            presenter
                                .native_video
                                .as_ref()
                                .ok_or("terminal owner disappeared")?
                        ),
                    "a paint advanced the terminal video owner"
                );
                presenter.set_texture_filter(crate::materials::TextureFilter::Nearest);
                assert!(
                    !presenter.present(&render, &slot, 7),
                    "sampler refresh resumed failed video owner"
                );
                assert_eq!(presenter.uploaded_tick(), before_tick);
                assert!(
                    presenter.texture().is_some(),
                    "sampler refresh hid retained failed display"
                );
                let (source, history) = presenter
                    .native_gpu
                    .as_ref()
                    .ok_or("refusal lost S/H")?
                    .read_images(&render)?;
                assert!(
                    Some(source) == before_source,
                    "incomplete work scene replaced S"
                );
                history
            } else {
                let snapshots = presenter
                    .snapshots
                    .as_ref()
                    .ok_or("refusal did not pin preceding display")?;
                crate::antialias_pass::read_texture(
                    &render,
                    &snapshots[presenter.display_snapshot].texture,
                )?
            };
            let first = display
                .iter()
                .zip(&before_display)
                .position(|(actual, expected)| actual != expected);
            let differing = display
                .iter()
                .zip(&before_display)
                .filter(|(actual, expected)| actual != expected)
                .count();
            assert!(
                display.len() == before_display.len() && differing == 0,
                "{expected_code} native={native} replaced the preceding display: lengths={}/{} differing_bytes={differing} first={first:?}",
                display.len(),
                before_display.len()
            );
            assert!(presenter.picture_failure(cpu.main_loop_serial).is_some());
            assert_eq!(slot.dropped(), 0);
            assert!(!presenter.present(&render, &slot, 8));
            assert_eq!(sets.free_sets(), 3);
        }
    }
    Ok(())
}

/// Bounded original-overlay exercise of the actual Presenter path: no game
/// session or battle simulation. The raw current image keeps source alpha,
/// the GUI is full host resolution/opaque, and only accepted stamps blend.
#[test]
#[ignore = "bounded full-resolution host AA Presenter/save/restore GPU gate; reads USA overlay assets"]
fn host_aa_presenter_accepts_once_restores_history_and_preserves_output_on_refusal()
-> Result<(), Box<dyn std::error::Error>> {
    use lycoris_engine::{
        commands::DecodedCommand,
        world::global_visual::{GlobalVisualState, ORDINARY_USA_VIRTUAL_GS},
    };
    use lycoris_formats::evd::Instruction;
    use std::sync::Arc;
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../game_iso/game.iso")
        });
    let render = render_state()?;
    let artwork = Arc::new(crate::live_message::OverlayAssets::load_with_font(
        &path,
        &Default::default(),
    )?);
    let mut scene = crate::scene_pass::PreparedSceneContent::default();
    scene.prepare_picture(&[], &[], None, None, Default::default(), None)?;
    let scene = Arc::new(scene);
    let sets = Arc::new(crate::playback::FrameBufferSets::new(3));
    let slot = PacketSlot::new(Arc::clone(&sets));
    let mut cpu = GlobalVisualState::default();
    cpu.install_host_aa(ORDINARY_USA_VIRTUAL_GS)?;
    let publish = |destination: &PacketSlot,
                   cpu: &GlobalVisualState,
                   epoch: u64,
                   tick: u64,
                   identity: u8,
                   white: bool,
                   bad: bool|
     -> Result<(), String> {
        let mut packet = sets
            .acquire()
            .ok_or("host AA test exhausted prepared sets")?;
        packet.epoch = epoch;
        packet.tick = lycoris_core::Tick(tick);
        packet.global_visual = cpu.clone();
        packet.prepared_scene = Arc::clone(&scene);
        packet.prepared_identity = [identity; 32];
        packet.overlay.message =
            Some(lycoris_engine::message::TalkRuntime::default().snapshot(tick));
        if white {
            packet.overlay.fade[0] = Some([0x80ff_ffff; 4]);
        }
        if bad {
            let mut menu = lycoris_engine::world::game_mode::CampMenu::default();
            if !menu.start(3) {
                return Err("host AA refusal test could not start native Camp".into());
            }
            menu.tick_animation(19.0);
            packet.overlay.camp_menu = Some(menu);
        }
        if let Some(packet) = destination.publish(packet, Instant::now()) {
            sets.release(packet);
            return Err(format!(
                "host AA test publication was refused for epoch{epoch}/tick{tick}"
            ));
        }
        Ok(())
    };
    let raw = |presenter: &Presenter| -> Result<crate::host_aa_pass::HostAaMediaState, String> {
        presenter
            .host_aa
            .as_ref()
            .ok_or("host AA output disappeared")?
            .export(&render)
    };
    let centre = |media: &crate::host_aa_pass::HostAaMediaState| -> Result<[u8; 4], String> {
        if media.dimensions != [1280, 720] {
            return Err("host Presenter changed target dimensions".into());
        }
        let offset = (360 * 1280 + 640) * 4;
        let pixel = media
            .pixels
            .get(offset..offset + 4)
            .ok_or("missing host centre pixel")?;
        Ok([pixel[0], pixel[1], pixel[2], pixel[3]])
    };
    let mut presenter = Presenter::with_script_camera();
    presenter.set_overlay(Some(Arc::clone(&artwork)), None);
    publish(&slot, &cpu, 7, 0, 1, true, false)?;
    assert!(
        presenter.present(&render, &slot, 7),
        "initial host scene: {:?}",
        presenter.state()
    );
    presenter.mark_painted(true);
    assert!(presenter.host_aa_active());
    assert!(!presenter.native_video_active() && !slot.native_fifo());
    let target = presenter.view.as_ref().ok_or("host target absent")?.target;
    assert_eq!(
        target,
        CaptureTarget {
            width: 1280,
            height: 720,
            sample_count: 4
        }
    );
    assert_eq!(centre(&raw(&presenter)?)?[..3], [255; 3]);
    assert_eq!(
        raw(&presenter)?.pixels.get(..4),
        Some([0, 0, 0, 129].as_slice()),
        "raw letterbox alpha was GUI-sealed before AA"
    );
    let output = std::env::var_os("LYCORIS_AA_CAPTURE_DIRECTORY")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../artifacts/regression-field-16/host-aa-presenter")
        });
    std::fs::create_dir_all(&output)?;
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos();
    let screenshot = output.join(format!("host-startup-{}-{nonce}.png", std::process::id()));
    presenter
        .host_aa
        .as_ref()
        .ok_or("host display absent")?
        .export_png(&render, &screenshot)?;
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&screenshot)?));
    let mut reader = decoder.read_info()?;
    let mut pixels = vec![
        0;
        reader
            .output_buffer_size()
            .ok_or("PNG output size is unavailable")?
    ];
    let frame = reader.next_frame(&mut pixels)?;
    assert_eq!([frame.width, frame.height], [1280, 720]);
    assert!(
        pixels[..frame.buffer_size()]
            .chunks_exact(4)
            .all(|pixel| pixel[3] == 255)
    );

    // CPP TEST30805 rejects the no-map source alpha129 (LESS128), so
    // initialized history stays zero. TEST3C00D/DATM1 then accepts destination
    // alpha129 and writes sampled alpha0 inside its viewport. RGB-only fade
    // quads preserve that byte; the letterbox is outside the CPP viewport.
    let clear_scene = [0, 0, 0, 129].repeat(576 * 416);
    let cpp_state = cpu.persistence.ok_or("host test lost qualified CPP")?;
    let first_cpp = lycoris_render::persistence::draw_pixels(&clear_scene, None, cpp_state, 0x61)?;
    assert!(
        first_cpp
            .history
            .as_ref()
            .is_some_and(|pixels| pixels.iter().all(|byte| *byte == 0))
    );
    let second_cpp = lycoris_render::persistence::draw_pixels(
        &clear_scene,
        first_cpp.history.as_deref(),
        cpp_state,
        0x61,
    )?;
    let native_centre = (208 * 576 + 288) * 4;
    let expected_black = second_cpp
        .scene
        .get(native_centre..native_centre + 4)
        .ok_or("CPP reference omitted the native centre")?;
    assert_eq!(expected_black, [0, 0, 0, 0]);
    assert_eq!(centre(&raw(&presenter)?)?[3], 0);

    let words = [0.5f32.to_bits().to_le_bytes(), 0u32.to_le_bytes()].concat();
    let command = DecodedCommand::from_instruction(&Instruction {
        offset: 0xf5c,
        header: 0x0001_0268,
        operands: &words,
    })?;
    let mut flags = 0;
    cpu.command(&command, &mut flags)?;
    cpu.begin_main_loop(&mut flags)?; // Old disabled packet, then builds64.
    publish(&slot, &cpu, 7, 1, 2, false, false)?;
    assert!(
        presenter.present(&render, &slot, 7),
        "disabled old packet: {:?}",
        presenter.state()
    );
    presenter.mark_painted(true);
    assert_eq!(centre(&raw(&presenter)?)?.as_slice(), expected_black);
    assert_eq!(
        raw(&presenter)?.pixels.get(..4),
        Some([0, 0, 0, 129].as_slice()),
        "CPP changed the letterbox outside its viewport"
    );
    cpu.begin_main_loop(&mut flags)?;
    publish(&slot, &cpu, 7, 2, 3, true, false)?;
    assert!(
        presenter.present(&render, &slot, 7),
        "enabled old packet: {:?}",
        presenter.state()
    );
    presenter.mark_painted(true);
    assert_eq!(centre(&raw(&presenter)?)?, [127, 127, 127, 64]);
    let saved = presenter
        .export_host_aa_media(&render, 2)?
        .ok_or("accepted host history was not portable")?;
    let persistence = presenter.export_persistence_media(&render, 2)?;
    let gui_id = presenter.texture();
    publish(&slot, &cpu, 7, 2, 3, true, false)?;
    assert!(
        presenter.present(&render, &slot, 7),
        "duplicate prepared scene: {:?}",
        presenter.state()
    );
    presenter.mark_painted(true);
    assert_eq!(
        raw(&presenter)?,
        saved.pixels,
        "duplicate paint blended again"
    );
    assert_eq!(presenter.texture(), gui_id);

    let bytes = serde_json::to_vec(&saved)?;
    let decoded: HostAaDrawMediaState = serde_json::from_slice(&bytes)?;
    let mut restored = Presenter::with_script_camera();
    // The original and restored sessions continue independently. A real
    // PacketSlot monotonically retires older epochs, so sharing it would
    // correctly reject the original session after the restored epoch arrived.
    let restored_slot = PacketSlot::new(Arc::clone(&sets));
    restored.stage_host_aa_media(Some(decoded.clone()), 2)?;
    restored.stage_persistence_media(persistence, 2)?;
    restored.set_overlay(Some(Arc::clone(&artwork)), None);
    publish(&restored_slot, &cpu, 9, 2, 3, true, false)?;
    assert!(
        restored.present(&render, &restored_slot, 9),
        "restored cut: {:?}",
        restored.state()
    );
    restored.mark_painted(true);
    assert_eq!(
        raw(&restored)?,
        saved.pixels,
        "restore paint accumulated a second time"
    );
    assert_eq!(
        restored.texture(),
        restored.host_aa.as_ref().map(|pass| pass.texture_id)
    );
    publish(&restored_slot, &cpu, 9, 2, 3, true, false)?;
    assert!(restored.present(&render, &restored_slot, 9));
    restored.mark_painted(true);
    assert_eq!(raw(&restored)?, saved.pixels);

    cpu.begin_main_loop(&mut flags)?;
    publish(&slot, &cpu, 7, 3, 4, false, false)?;
    assert!(presenter.present(&render, &slot, 7));
    presenter.mark_painted(true);
    publish(&restored_slot, &cpu, 9, 3, 4, false, false)?;
    assert!(restored.present(&render, &restored_slot, 9));
    restored.mark_painted(true);
    assert_eq!(
        raw(&restored)?,
        raw(&presenter)?,
        "warm/cold continuation diverged"
    );
    assert_eq!(centre(&raw(&restored)?)?, [63, 63, 63, 64]);
    let before_sampler = raw(&restored)?;
    restored.set_texture_filter(crate::materials::TextureFilter::Nearest);
    publish(&restored_slot, &cpu, 9, 3, 4, false, false)?;
    assert!(restored.present(&render, &restored_slot, 9));
    restored.mark_painted(true);
    assert_eq!(
        raw(&restored)?,
        before_sampler,
        "sampler rebuild changed temporal history"
    );

    restored.retire_for_native_reset(Some(&render))?;
    cpu.begin_main_loop(&mut flags)?;
    publish(&restored_slot, &cpu, 10, 1, 21, true, false)?;
    assert!(
        restored.present(&render, &restored_slot, 10),
        "title continuation lost host history: {:?}",
        restored.state()
    );
    restored.mark_painted(true);
    assert_eq!(centre(&raw(&restored)?)?, [159, 159, 159, 64]);
    let before_refusal = raw(&restored)?;
    let stamp = restored.host_aa_draw;
    let texture = restored.texture();
    restored.set_overlay(None, None);
    cpu.begin_main_loop(&mut flags)?;
    publish(&restored_slot, &cpu, 10, 2, 22, false, true)?;
    assert!(
        !restored.present(&render, &restored_slot, 10),
        "missing required Camp artwork was published"
    );
    assert!(
        matches!(restored.state(),PresentationState::Failed {message} if message.contains("overlay.camp-assets-unreadable"))
    );
    assert_eq!(restored.host_aa_draw, stamp);
    assert_eq!(restored.uploaded_tick(), Some(1));
    assert_eq!(restored.texture(), texture);
    assert_eq!(
        raw(&restored)?,
        before_refusal,
        "failed publication replaced accepted history"
    );
    assert!(restored.export_host_aa_media(&render, 2).is_err());
    assert_eq!(sets.free_sets(), 3);
    presenter.retire(Some(&render));
    restored.retire(Some(&render));
    Ok(())
}
