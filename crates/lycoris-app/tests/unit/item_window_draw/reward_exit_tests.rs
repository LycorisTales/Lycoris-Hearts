use super::*;

#[test]
#[ignore = "reads the original USA source through LYCORIS_GAME_SOURCE"]
fn usa_reward_cards_draw_every_exit_frame_before_retirement() -> io::Result<()> {
    use lycoris_engine::message::{
        window::{WindowInput, WindowParam},
        window_camp::{CARD_SKIP_PAD_BIT, CampStyleWindow},
    };
    let path = std::env::var_os("LYCORIS_GAME_SOURCE")
        .or_else(|| std::env::var_os("LYCORIS_GAME_PATH"))
        .map(std::path::PathBuf::from)
        .ok_or_else(|| other("set LYCORIS_GAME_SOURCE to the original USA disc"))?;
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    let archive = paf::read_archive(source.as_ref(), u32::from(CAMP_PAF_ID), MAX_PAGE_BYTES)?
        .ok_or_else(|| other("source camp PAF archive is absent"))?;
    let page = CampCardPage::load(source.as_ref(), GameBuild::Usa)?;
    let font = Font::load(
        source.as_ref(),
        GameBuild::Usa,
        &lycoris_formats::font::Limits::default(),
    )?;
    let mut observations = Vec::new();
    for wide in [false, true] {
        for id in [23, 24] {
            let mut window = CampStyleWindow::for_window(id);
            window.install_paf_archive(&archive, wide)?;
            if id == 23 {
                window.set_parameter(Some(&WindowParam::FriendGet { character: 96 }));
            } else {
                window.queue_event_item(856, 1, false);
            }
            let mut sounds = Vec::new();
            window.send(11);
            for _ in 0..3 {
                window.run_input(1.0, None, &mut sounds);
            }
            if id == 24 {
                assert_eq!(window.take_event_item_grant(), Some((856, 1)));
                window.resolve_event_item_grant(true);
            }
            let duration = window.active_paf_duration().unwrap();
            assert_eq!(duration.entry, if id == 23 { 9 } else { 11 });
            assert_eq!(duration.exit, if id == 23 { 9 } else { 11 });
            window.run_input(f32::from(duration.entry), None, &mut sounds);
            window.run_input_with_pad(
                1.0,
                Some(WindowInput::Confirm),
                &mut sounds,
                CARD_SKIP_PAD_BIT,
            );
            let mut alphas = Vec::new();
            for frame in 0..duration.exit {
                let card = window
                    .camp_card()
                    .expect("native reward exit retains the notice");
                assert!(card.visible && card.exiting);
                assert_eq!(card.clock(), f32::from(frame));
                assert_eq!(
                    window.window_result(),
                    0,
                    "result waits for native exit completion"
                );
                let layout =
                    lay_camp_card_for_display(&page, &font, &card, wide, &Default::default())?;
                // USA PAF8 has no 185/425 wide revisions for these cards.
                assert_eq!(layout.art.exit_paf, if id == 23 { 424 } else { 184 });
                let mut items = Vec::new();
                let mut images = Vec::new();
                let quads = draw_camp_card(
                    &mut items,
                    &mut images,
                    &page,
                    &font,
                    None,
                    &card,
                    &layout,
                    &mut Vec::new(),
                    None,
                )?;
                let alpha: u64 = items
                    .iter()
                    .flat_map(|quad| quad.corners)
                    .map(|word| u64::from(word >> 24))
                    .sum();
                let setup = animated_setup(
                    &page,
                    page.member(layout.art.setup_paf).unwrap(),
                    layout.art.entry_paf,
                    layout.art.exit_paf,
                    card.clock(),
                    card.exiting,
                );
                let source_primitives = primitives(&setup);
                if frame == 0 || frame + 1 == duration.exit {
                    eprintln!(
                        "REWARD_EXIT_SOURCE window={id} wide={wide} frame={frame} quads={quads:?} primitives={:?}",
                        source_primitives
                            .iter()
                            .enumerate()
                            .map(|(index, primitive)| {
                                (index + 1, primitive.position, primitive.colour)
                            })
                            .collect::<Vec<_>>()
                    );
                    for (index, item) in items.iter().enumerate().take(64) {
                        eprintln!(
                            "REWARD_EXIT_QUAD window={id} wide={wide} frame={frame} quad={index} sequence={} kind={:?} rect={:?} colours={:08x?} texture={:?}",
                            item.sequence, item.kind, item.rect, item.corners, item.texture
                        );
                    }
                }
                if id == 24 {
                    // USA394BFC gets object4, and325B40 SetItemIcon updates
                    // its texture/geometry while preserving its PAF colour.
                    assert_eq!(quads.icon, 1);
                    let icon = &items[quads.plate];
                    assert_eq!(
                        icon.corners, [source_primitives[3].colour; 4],
                        "item icon must consume source object4 colour at exit frame{frame}"
                    );
                }
                if frame + 1 < duration.exit {
                    assert!(
                        alpha > 0,
                        "source exit frame {frame} still draws visible quads"
                    );
                } else {
                    // PAF424 applies eight -16 alpha steps; PAF184 applies
                    // -12 then nine -13 steps. Their authored terminal
                    // frame is transparent, and the child retires next Run.
                    assert_eq!(
                        alpha, 0,
                        "window {id} wide={wide} source exit frame {frame} ends with its authored transparent frame"
                    );
                }
                alphas.push(alpha);
                observations.push(serde_json::json!({
                    "window": id, "wide": wide, "frame": frame,
                    "exit_paf": layout.art.exit_paf, "quads": items.len(), "alpha_sum": alpha,
                }));
                window.run_input(1.0, None, &mut sounds);
            }
            assert!(
                window.camp_card().is_none(),
                "native duration retires the notice"
            );
            assert!(
                alphas.windows(2).all(|pair| pair[1] <= pair[0]),
                "source exit alpha decreases"
            );
            assert!(alphas.last().unwrap() < alphas.first().unwrap());
            assert!(
                alphas.iter().any(|&alpha| alpha > 0 && alpha < alphas[0]),
                "exit has intermediate alpha, not an abrupt hide"
            );
        }
    }
    if let Some(path) = std::env::var_os("LYCORIS_REWARD_ART_OUT") {
        std::fs::write(
            path,
            serde_json::to_vec_pretty(&observations).map_err(io::Error::other)?,
        )?;
    }
    Ok(())
}
