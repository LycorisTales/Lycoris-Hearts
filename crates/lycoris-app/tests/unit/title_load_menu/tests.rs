use super::*;
#[test]
fn title_sound_publication_preserves_native_order_and_operands() {
    use lycoris_engine::{
        message::save_load_window::Sound,
        world::audio::{AudioRequestKind, SeParams},
    };
    let p = menu_audio_publication(
        42,
        vec![
            Sound::Cursor,
            Sound::Decide,
            Sound::Cancel,
            Sound::Warning,
            Sound::Complete,
        ],
    );
    assert_eq!(p.requests.len(), 5);
    for (index, r) in p.requests.iter().enumerate() {
        assert_eq!((r.tick, r.generation, r.order), (42, 0, index));
        assert_eq!(
            r.kind,
            AudioRequestKind::SePlay {
                bank: 0,
                id: index as u32,
                packed: 0,
                positional: false,
                spatial: None,
                params: SeParams {
                    p5: 0,
                    p6: 112,
                    p7: 64,
                    p8: 0
                }
            }
        );
    }
    assert!(menu_audio_publication(43, vec![]).requests.is_empty());
}
#[test]
#[ignore = "requires LYCORIS_GAME_PATH and LYCORIS_COMPLETED_SAVE"]
fn source_title_load_opens_and_accepts_slot_navigation() -> io::Result<()> {
    let source = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH missing"))?;
    let directory = std::env::temp_dir().join(format!(
        "lycoris-title-load-source-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let store = SaveStore::new(&directory);
    let reference = std::env::var_os("LYCORIS_COMPLETED_SAVE")
        .ok_or_else(|| io::Error::other("LYCORIS_COMPLETED_SAVE missing"))?;
    let supplied = std::fs::read(reference)?;
    store.save_native(
        1,
        &supplied,
        lycoris_engine::normal_save::SaveDecision::SaveIfEmpty,
    )?;
    let mut menu = TitleLoadMenu::open(Path::new(&source), store)?;
    for _ in 0..240 {
        menu.tick()?;
        if menu.model.state() == &State::Select && menu.visual.settled() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(menu.model.state(), &State::Select);
    assert!(
        menu.visual.settled(),
        "authored entry never settled: {:?}",
        menu.visual.clocks()
    );
    assert!(
        menu.model.completed_slots()[0],
        "provided native save carries completed bit7"
    );
    menu.queue_pad(Ps2PadState {
        connected: true,
        held: 0x4000,
        pressed: 0x4000,
        ..Default::default()
    });
    menu.tick()?;
    menu.queue_pad(Ps2PadState {
        connected: true,
        ..Default::default()
    });
    for _ in 0..12 {
        menu.tick()?;
    }
    assert_eq!(
        menu.model.state(),
        &State::CompletedLoad {
            choice: lycoris_engine::message::save_load_window::LoadChoice::Continue
        }
    );
    assert!(
        menu.io.pending_sequence().is_none(),
        "completed choice must precede file IO"
    );
    let (mut choice_items, mut choice_images, mut choice_diagnostics) =
        (Vec::new(), Vec::new(), Vec::new());
    save_load_draw::compose_with_state(
        &mut choice_items,
        &mut choice_images,
        &menu.page,
        &menu.model,
        &menu.rows,
        &menu.font,
        None,
        lycoris_render::view::DisplayMode::SixteenNine,
        menu.visual.clocks(),
        &mut choice_diagnostics,
        &menu.visual,
    )?;
    assert!(!choice_items.is_empty());
    menu.queue_pad(Ps2PadState {
        connected: true,
        held: 0x2000,
        pressed: 0x2000,
        ..Default::default()
    });
    menu.tick()?;
    assert!(matches!(
        menu.model.state(),
        State::CompletedLoadClosing { .. }
    ));
    menu.queue_pad(Ps2PadState {
        connected: true,
        ..Default::default()
    });
    for _ in 0..24 {
        menu.tick()?;
    }
    assert_eq!(menu.model.state(), &State::Select);
    assert!(
        menu.io.pending_sequence().is_none(),
        "cancel must not read the selected save"
    );
    menu.queue_pad(Ps2PadState {
        connected: true,
        held: lycoris_engine::pad::DOWN,
        pressed: lycoris_engine::pad::DOWN,
        ..Default::default()
    });
    menu.tick()?;
    assert_eq!(menu.model.selected_slot(), 2);
    let mut items = Vec::new();
    let mut images = Vec::new();
    let mut diagnostics = Vec::new();
    save_load_draw::compose_with_state(
        &mut items,
        &mut images,
        &menu.page,
        &menu.model,
        &menu.rows,
        &menu.font,
        None,
        lycoris_render::view::DisplayMode::FourThree,
        menu.visual.clocks(),
        &mut diagnostics,
        &menu.visual,
    )?;
    assert!(!items.is_empty());
    assert!(!images.is_empty());

    let mut published = std::collections::BTreeMap::new();
    for image in &images {
        if let Some(previous) = published.insert(image.key.id, image.key) {
            assert_eq!(previous, image.key, "live glyph atlases share one cache ID");
        }
    }
    for item in &items {
        if let Some(texture) = &item.texture {
            assert_eq!(
                published.get(&texture.key.id),
                Some(&texture.key),
                "draw names an unpublished texture revision"
            );
        }
    }
    assert_eq!(menu.rows[0].level, 52);
    assert_eq!(menu.rows[0].kind, SlotKind::Ready);
    menu.queue_pad(Ps2PadState {
        connected: true,
        ..Default::default()
    });
    for _ in 0..60 {
        menu.tick()?;
    }
    menu.queue_pad(Ps2PadState {
        connected: true,
        held: 0x2000,
        pressed: 0x2000,
        ..Default::default()
    });
    assert!(menu.tick()?.is_none());
    assert_eq!(menu.model.state(), &State::Exit);
    assert!(
        menu.pending_close.is_some(),
        "cancel must await source list frame-out"
    );
    assert!(menu.closing.is_none(), "fade cannot overlap list frame-out");
    menu.queue_pad(Ps2PadState {
        connected: true,
        ..Default::default()
    });
    let mut close_tick = None;
    for tick in 1..=240 {
        if let Some(action) = menu.tick()? {
            assert!(matches!(action, Action::Cancel));
            close_tick = Some(tick);
            break;
        }
        if menu.awaiting_close_paint() {
            assert_eq!(
                menu.fade_corners,
                Some([0x80000000; 4]),
                "transition must draw the endpoint"
            );
            assert!(
                menu.tick()?.is_none(),
                "completed fade must await actual presentation"
            );
            // This unit check supplies the presentation acknowledgement;
            // release playback separately verifies the real GPU path.
            menu.closing.as_mut().unwrap().1.rendered();
            menu.acknowledge_painted();
        }
    }
    assert!(
        close_tick.is_some_and(|tick| tick > 12),
        "source frame-out and fade must both complete"
    );
    std::fs::remove_file(directory.join("slot-01.lycorissave"))?;
    std::fs::remove_dir(directory)?;
    Ok(())
}

// Append within tests/unit/title_load_menu/tests.rs (only compiled for tests).
// These acknowledge observed native menu state; they do not advance or bypass it.
impl TitleLoadMenu {
    pub(crate) fn test_select_settled(&self) -> bool {
        self.model.state() == &State::Select && self.visual.settled()
    }

    pub(crate) fn test_acknowledge_rendered_close(&mut self) {
        assert!(self.awaiting_close_paint());
        assert_eq!(self.fade_corners, Some([0x80000000; 4]));
        self.closing.as_mut().unwrap().1.rendered();
        self.acknowledge_painted();
    }
}
