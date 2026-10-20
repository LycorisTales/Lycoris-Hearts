use crate::item_window_draw::{
    CampCardPage, draw_camp_card, draw_item_select, lay_camp_card_for_display,
};
use lycoris_core::GameBuild;
use lycoris_engine::{
    message::{
        camp_windows::CampCardState,
        item_select_data::{ItemSelectData, build_rows, set_collection_markers},
        item_select_window::ItemSelectWindow,
        window::WindowParam,
    },
    personal::PersonalData,
};
use lycoris_formats::{
    font::{Font, Limits},
    item_parameters::ItemParameters,
};
use lycoris_render::{
    overlay::{self, Aspect, OverlayImage, OverlayItem, Placement},
    view::{self, DisplayMode},
};
use lycoris_validation::{
    console::{self, BlitFilter, BlitGeometry},
    image::Rgba8,
};
use serde_json::{Value, json};
use std::{
    io,
    path::{Path, PathBuf},
};

fn capture_output(name: &str) -> io::Result<PathBuf> {
    let root = std::env::var_os("LYCORIS_APP_TEST_OUTPUT")
        .map(PathBuf::from)
        .ok_or_else(|| {
            io::Error::other("LYCORIS_APP_TEST_OUTPUT is required for visual captures")
        })?;
    std::fs::create_dir_all(&root)?;
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_nanos();
    let output = root.join(format!("{name}-{}-{nonce}", std::process::id()));
    std::fs::create_dir(&output)?;
    Ok(output)
}

pub(crate) fn compose(items: &[OverlayItem], images: &[OverlayImage]) -> io::Result<Rgba8> {
    let mut items = items.to_vec();
    overlay::submission_order(&mut items);
    let placement = Placement::draw_target([576, 416])?;
    for item in &items {
        if let Some(texture) = &item.texture {
            if !images.iter().any(|image| image.key == texture.key) {
                return Err(io::Error::other(format!(
                    "missing texture for quad {}",
                    item.sequence
                )));
            }
        }
    }
    let mut out = Rgba8::filled(576, 416, [32, 32, 32, 255])?;
    for y in 0..416 {
        let row: Vec<_> = items
            .iter()
            .filter(|item| {
                let rect = item.pixels(&placement);
                let yy = f64::from(y) + 0.5;
                yy >= rect.y0 && yy < rect.y1
            })
            .cloned()
            .collect();
        for x in 0..576 {
            let mut rgb = [32, 32, 32];
            for item in &row {
                let rect = item.pixels(&placement);
                let xx = f64::from(x) + 0.5;
                if xx < rect.x0 || xx >= rect.x1 {
                    continue;
                }
                let texel = if let Some(reference) = &item.texture {
                    let image = images
                        .iter()
                        .find(|image| image.key == reference.key)
                        .ok_or_else(|| io::Error::other("capture texture absent"))?;
                    let [u, v] = overlay::nearest_texel(item, &placement, [x, y], image.dimensions)
                        .unwrap_or_else(|| {
                            // Mirrored and constant-UV sprites use the same
                            // nearest, clamp-to-edge sampler as the GPU pass.
                            let sample = |t: f64, start: f32, end: f32, size: u32| {
                                ((f64::from(start) + t * f64::from(end - start)) * f64::from(size))
                                    .floor()
                                    .clamp(0.0, f64::from(size.saturating_sub(1)))
                                    as u32
                            };
                            [
                                sample(
                                    (xx - rect.x0) / (rect.x1 - rect.x0),
                                    reference.uv[0],
                                    reference.uv[2],
                                    image.dimensions[0],
                                ),
                                sample(
                                    (f64::from(y) + 0.5 - rect.y0) / (rect.y1 - rect.y0),
                                    reference.uv[1],
                                    reference.uv[3],
                                    image.dimensions[1],
                                ),
                            ]
                        });
                    Some(
                        *image
                            .pixels
                            .get(v as usize * image.dimensions[0] as usize + u as usize)
                            .ok_or_else(|| io::Error::other("capture texel absent"))?,
                    )
                } else {
                    None
                };
                let corner = if item.flat() {
                    item.corners[0]
                } else if item.planar_gouraud() {
                    overlay::interpolated_corner(item.corners, &rect, [x, y])
                } else {
                    // Match overlay_pass's [0,1,2,1,3,2] triangle list. The
                    // diagonal is TR--BL; both triangles agree on that edge.
                    let u = ((xx - rect.x0) / (rect.x1 - rect.x0)).clamp(0.0, 1.0);
                    let v = ((f64::from(y) + 0.5 - rect.y0) / (rect.y1 - rect.y0)).clamp(0.0, 1.0);
                    let weights = if u + v <= 1.0 {
                        [1.0 - u - v, u, v, 0.0]
                    } else {
                        [0.0, 1.0 - v, 1.0 - u, u + v - 1.0]
                    };
                    let corners = item.corners.map(overlay::corner_channels);
                    let mut channels = [0u8; 4];
                    for channel in 0..4 {
                        channels[channel] = (0..4)
                            .map(|i| f64::from(corners[i][channel]) * weights[i])
                            .sum::<f64>()
                            .trunc()
                            .clamp(0.0, 255.0) as u8;
                    }
                    overlay::corner_word(channels)
                };
                rgb = overlay::composite(
                    overlay::source_bytes(corner, texel, item.scale),
                    rgb,
                    item.blend,
                );
            }
            out.set_pixel(x, y, [rgb[0], rgb[1], rgb[2], 255])?;
        }
    }
    Ok(out)
}

fn presentation(draw: &Rgba8, reference: &Rgba8, wide: bool) -> io::Result<Rgba8> {
    // Screenshot.png is the frontend presentation, not a raw GS field. Its
    // native wide option presents the 16:9 frame inside the 640x480 screenshot.
    // Use the same centered aspect box as the app, with no content-derived crop.
    let frame = Placement::new(
        [reference.width(), reference.height()],
        if wide { Aspect::WIDE } else { Aspect::NARROW },
    )?
    .frame;
    console::blit(draw,&BlitGeometry {
        source:[0,0,draw.width(),draw.height()],
        destination:[frame.x as u32,frame.y as u32,frame.width as u32,frame.height as u32],
        display:[reference.width(),reference.height()], filter:BlitFilter::Bilinear,
        sample_offset:[-0.5*draw.width() as f32/frame.width as f32,
                       -0.5*draw.height() as f32/frame.height as f32],
        evidence:"Native display-mode aspect in the source Screenshot.png canvas, using Placement::new.frame; no content-fitted offset. Exact GS field comparison requires decoded GS reference.".into()
    },[0,0,0,255])
}

fn side_by_side(reference: &Rgba8, actual: &Rgba8, path: &Path) -> io::Result<()> {
    let mut out = Rgba8::filled(reference.width() * 2, reference.height(), [0, 0, 0, 255])?;
    for y in 0..reference.height() {
        for x in 0..reference.width() {
            out.set_pixel(
                x,
                y,
                reference
                    .pixel(x, y)
                    .ok_or_else(|| io::Error::other("reference pixel absent"))?,
            )?;
            out.set_pixel(
                x + reference.width(),
                y,
                actual
                    .pixel(x, y)
                    .ok_or_else(|| io::Error::other("capture pixel absent"))?,
            )?;
        }
    }
    out.save(path)
}

#[test]
#[ignore = "requires LYCORIS_GAME_SOURCE, LYCORIS_APP_REFERENCES and LYCORIS_APP_TEST_OUTPUT"]
fn capture_native_shop_record_money_windows() -> io::Result<()> {
    let evidence = std::env::var_os("LYCORIS_APP_REFERENCES")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_APP_REFERENCES is required for window fixtures"))?
        .join("window-art");
    let inputs = evidence.join("native-visual-inputs");
    let output = capture_output("shop-record-money")?;
    let manifest: Value = serde_json::from_slice(&std::fs::read(inputs.join("manifest.json"))?)?;
    let path = std::env::var_os("LYCORIS_GAME_SOURCE")
        .map(PathBuf::from)
        .ok_or_else(|| {
            io::Error::other("LYCORIS_GAME_SOURCE required for explicit visual capture")
        })?;
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    let page = CampCardPage::load(source.as_ref(), GameBuild::Usa)?;
    let font = Font::load(source.as_ref(), GameBuild::Usa, &Limits::default())?;
    let icons = lycoris_session_assets::item_window::ItemIcons::load(source.as_ref())?;
    let mut parameter_bytes = Vec::with_capacity(icons.records() * 28);
    for n in 0..icons.records() {
        parameter_bytes.extend_from_slice(
            icons
                .record(n as u16)
                .ok_or_else(|| io::Error::other("item parameter absent"))?,
        );
    }
    let parameters = ItemParameters::parse(&parameter_bytes, icons.records())?;
    let cases = manifest
        .as_array()
        .filter(|cases| !cases.is_empty())
        .ok_or_else(|| io::Error::other("window manifest must be a nonempty array"))?;
    for case in cases {
        let stem = case["stem"]
            .as_str()
            .ok_or_else(|| io::Error::other("native stem absent"))?;
        if stem.is_empty()
            || !stem
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_ ".contains(&byte))
        {
            return Err(io::Error::other(
                "window fixture stem must be a plain file name",
            ));
        }
        let subtype = case["subtype"]
            .as_u64()
            .ok_or_else(|| io::Error::other("native subtype absent"))? as u8;
        let wide = case["widescreen"]
            .as_bool()
            .ok_or_else(|| io::Error::other("native config absent"))?;
        let player =
            PersonalData::from_bytes(&std::fs::read(inputs.join(format!("{stem}.player.bin")))?)?;
        let seller =
            PersonalData::from_bytes(&std::fs::read(inputs.join(format!("{stem}.seller.bin")))?)?;
        let mut items = Vec::new();
        let mut images = Vec::new();
        let mut diagnostics = Vec::new();
        let snapshot;
        if subtype == 0 {
            let shown = case["money_draw"]
                .as_i64()
                .ok_or_else(|| io::Error::other("native prior display sample absent"))?;
            let card = CampCardState::new(
                2,
                0,
                "money window",
                true,
                9.0,
                0,
                0,
                1,
                shown,
                [0; 4],
                0,
                0,
            );
            let layout = lay_camp_card_for_display(&page, &font, &card, wide, &Default::default())?;
            draw_camp_card(
                &mut items,
                &mut images,
                &page,
                &font,
                None,
                &card,
                &layout,
                &mut diagnostics,
                None,
            )?;
            snapshot = format!("{card:#?}");
        } else {
            let mut rows = build_rows(
                &parameters,
                ItemSelectData {
                    source: &seller,
                    recipient: Some(&player),
                    owned_by: Some(&player),
                    subtype,
                    variant: 0,
                    discount_percent: 100,
                },
            )?;
            let records = PersonalData::from_bytes(&std::fs::read(
                inputs.join(format!("{stem}.records.bin")),
            )?)?;
            let flag_bytes = std::fs::read(inputs.join(format!("{stem}.flags.bin")))?;
            if flag_bytes.len() != 1024 {
                return Err(io::Error::other("native flag bank has wrong length"));
            }
            let mut words = [0u32; 256];
            for (word, bytes) in words.iter_mut().zip(flag_bytes.chunks_exact(4)) {
                *word = u32::from_le_bytes(bytes.try_into().map_err(io::Error::other)?);
            }
            let flags = lycoris_engine::flags::EventFlags::from_words(words);
            set_collection_markers(&mut rows, &parameters, Some(&records), |index| {
                flags.get(index)
            })?;
            let chars = case["characters"]
                .as_array()
                .ok_or_else(|| io::Error::other("native characters absent"))?;
            let mut window = ItemSelectWindow::default();
            window.set_parameter(Some(&WindowParam::ItemSelect {
                character_a: chars[0].as_u64().unwrap_or(0) as u16,
                character_b: chars[1].as_u64().unwrap_or(0) as u16,
                field_08: subtype,
                field_09: 0,
            }));
            window.set_session(&rows, i64::from(player.money()));
            assert!(window.send(11));
            window.run(11.0, None);
            let state = window.publish();
            snapshot = format!("{state:#?}");
            draw_item_select(
                &mut items,
                &mut images,
                &page,
                &font,
                None,
                &state,
                wide,
                &mut diagnostics,
                None,
            )?;
        }

        let mode = if wide {
            DisplayMode::SixteenNine
        } else {
            DisplayMode::FourThree
        };
        for item in &mut items {
            if item.space == overlay::Space::Plane {
                item.rect = view::overlay_wide_plane_rect(mode, item.rect);
            }
        }
        overlay::submission_order(&mut items);
        let reference = Rgba8::load(&evidence.join("references").join(format!("{stem}.png")))?;
        let draw = compose(&items, &images)?;
        draw.save(&output.join(format!("{stem}.draw.png")))?;
        let preview = presentation(&draw, &reference, wide)?;
        preview.save(&output.join(format!("{stem}.preview.png")))?;
        side_by_side(
            &reference,
            &preview,
            &output.join(format!("{stem}.comparison.png")),
        )?;
        std::fs::write(output.join(format!("{stem}.snapshot.txt")), snapshot)?;
        let report = json!({"native_input":case,"quads":items.len(),"textures":images.len(),"diagnostics":diagnostics,
            "native_horizontal_scale":mode.overlay_horizontal_scale(),
            "presentation_aspect":if wide {"16:9"} else {"4:3"},
            "nonplanar_quads":items.iter().filter(|item|!item.oracle_ready()).count(),
            "interpolation":"Uses renderer TL/TR/BL,TR/BR/BL triangles. GS subpixel DDA precision is not asserted; this is visual verification, not a GS pixel oracle.",
            "comparison":"Left: original Screenshot.png. Right: source window on neutral background at same whole-frame presentation. No pixel equality claim; scene and GS presentation conversion differ.",
            "money_sample":"Money prior display9500100 comes from reference digits and is native-update-compatible with stored9600100; retained separately from target9999999. Work/update ordering is independently audited."});
        std::fs::write(
            output.join(format!("{stem}.report.json")),
            serde_json::to_vec_pretty(&report)?,
        )?;
        assert!(
            !items.is_empty() && !images.is_empty(),
            "{stem} emitted no source artwork"
        );
    }
    println!("Native window comparisons: {}", output.display());
    Ok(())
}

/// Authored input through the actual window publisher and selected source art.
/// This is a source-art capture, not a native animation or GS pixel oracle.
#[test]
#[ignore = "requires LYCORIS_GAME_SOURCE and LYCORIS_APP_TEST_OUTPUT"]
fn event_party_source_art_capture() -> io::Result<()> {
    use lycoris_engine::message::{WindowInput, window_camp::CampStyleWindow};
    let path = PathBuf::from(
        std::env::var_os("LYCORIS_GAME_SOURCE")
            .ok_or_else(|| io::Error::other("LYCORIS_GAME_SOURCE required"))?,
    );
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)
            .map_err(|e| io::Error::other(e.to_string()))?;
    let build = lycoris_formats::build::identify(source.as_ref())?.build;
    let font = Font::load(source.as_ref(), build, &Limits::default())
        .map_err(|e| io::Error::other(e.to_string()))?;
    let page = CampCardPage::load(source.as_ref(), build)?;
    let output = capture_output("event-party")?;
    let mut window = CampStyleWindow::for_window(20);
    window.set_party_protection([false, true, false, false]);
    window.set_session(&[1, 2, 3, 4, 0], 0);
    window.set_party_roster(&[], 1);
    window.character = 5;
    window.run_input(1.0, None, &mut vec![]);
    window.run_input(1.0, None, &mut vec![]);
    window.send(11);
    for (name, inputs) in [
        ("list", vec![WindowInput::Down, WindowInput::Down]),
        ("confirm", vec![WindowInput::Confirm]),
        ("outgoing", vec![WindowInput::Confirm]),
    ] {
        for input in inputs {
            window.run_input(1.0, Some(input), &mut vec![]);
        }
        window.run_input(100.0, None, &mut vec![]);
        let mut items = Vec::new();
        let mut images = Vec::new();
        let mut diagnostics = Vec::new();
        for card in window
            .camp_cards()
            .into_iter()
            .flatten()
            .filter(|card| card.visible)
        {
            let layout = lay_camp_card_for_display(&page, &font, &card, true, &Default::default())?;
            let quads = draw_camp_card(
                &mut items,
                &mut images,
                &page,
                &font,
                None,
                &card,
                &layout,
                &mut diagnostics,
                None,
            )?;
            assert!(quads.total() > 0);
        }
        assert!(
            diagnostics
                .iter()
                .all(|s| !s.contains("unresolved") && !s.contains("missing")),
            "{diagnostics:?}"
        );
        crate::camp_dynamic_draw::widen_plane_items(&mut items, DisplayMode::SixteenNine);
        compose(&items, &images)?.save(&output.join(format!("{name}.png")))?;
        std::fs::write(
            output.join(format!("{name}.json")),
            serde_json::to_vec_pretty(
                &json!({"phase":format!("{:?}",window.event_party.phase),"quads":items.len(),"textures":images.len(),"diagnostics":diagnostics}),
            )?,
        )?;
    }
    assert!(
        window.event_party.pending.is_none(),
        "source-art clocks must never supply native completion"
    );
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_GAME_SOURCE and LYCORIS_APP_TEST_OUTPUT"]
fn message_box_and_map_source_art_capture() -> io::Result<()> {
    use crate::live_message::{
        MessageFontRequest, OverlayAssets, PublishedNameAsset, compose_presented_with_name_asset,
    };
    use lycoris_engine::message::{
        talk::TalkRuntime,
        window::{BoxTextBlock, MessageBoxWindow, message},
        window_camp::MapNameWindow,
    };
    let path = PathBuf::from(
        std::env::var_os("LYCORIS_GAME_SOURCE")
            .ok_or_else(|| io::Error::other("LYCORIS_GAME_SOURCE required"))?,
    );
    let assets = OverlayAssets::load_with_font(&path, &MessageFontRequest::default())?;
    let output = capture_output("window-source-art")?;
    let mut window = MessageBoxWindow::default();
    window.attach_text(
        BoxTextBlock {
            width: 160,
            lines: 2,
            first_line_height: 26,
        },
        BoxTextBlock {
            width: 120,
            lines: 3,
            first_line_height: 26,
        },
    );
    window.send(message::OPEN);
    for _ in 0..24 {
        window.run(1.0, None, &mut Vec::new());
    }
    let mut snapshot = TalkRuntime::default().snapshot(0);
    snapshot.windows.message_box = Some(window.publish());
    let framed = compose_presented_with_name_asset(
        &assets,
        &snapshot,
        None,
        PublishedNameAsset::default(),
        &[None, None, None],
        DisplayMode::FourThree,
    )?;
    assert!(framed.window_frame_quads > 0, "{:?}", framed.diagnostics);
    compose(&framed.items, &framed.images)?.save(&output.join("message-box.png"))?;

    snapshot.windows.message_box = None;
    let mut map = MapNameWindow::default();
    map.show(754, false, false);
    for _ in 0..32 {
        map.process(1.0);
    }
    snapshot.windows.map_name = map.snapshot();
    let names = assets.map_name_packets.as_ref().expect("map-name loader");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while names.packet(754, 0)?.is_none() {
        assert!(
            std::time::Instant::now() < deadline,
            "map-name load timed out"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let mapped = compose_presented_with_name_asset(
        &assets,
        &snapshot,
        None,
        PublishedNameAsset::default(),
        &[None, None, None],
        DisplayMode::FourThree,
    )?;
    assert!(
        mapped.item_card_quads > 1,
        "map name has no text: {:?}",
        mapped.diagnostics
    );
    compose(&mapped.items, &mapped.images)?.save(&output.join("map-name.png"))?;
    std::fs::write(
        output.join("report.json"),
        serde_json::to_vec_pretty(&json!({
            "build": format!("{:?}", assets.build),
            "asset_notes": assets.notes,
            "message_box": framed.diagnostics,
            "map_name": mapped.diagnostics,
        }))?,
    )?;
    println!("Source window captures: {}", output.display());
    Ok(())
}
