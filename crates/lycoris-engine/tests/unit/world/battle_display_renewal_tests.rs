use super::*;
use crate::world::PlaybackPolicy;
use lycoris_core::GameBuild;

fn placed(count: usize) -> Arc<paf::Paf> {
    let primitives = (0..count)
        .map(|index| paf::Primitive {
            masked_word: 0x8000_0000,
            masked_word_written: true,
            attribute_mask: 0x8000_0000,
            position: Some([index as i16 * 12, 3]),
            size: Some([20, 32]),
            colours: Some([0x8080_8080; 4]),
            ..paf::Primitive::default()
        })
        .collect();
    Arc::new(
        paf::Sequence {
            clock: 0.0,
            offset: [0; 2],
            primitives,
            scratch_records: 0,
        }
        .snapshot(),
    )
}

fn words(world: &World) -> Vec<u32> {
    let mut words = Vec::new();
    world
        .battle
        .presentation
        .fold_digest(&mut |word| words.push(word));
    words
}

fn all_wide(window: &BattlePafWindow, wide: bool) -> bool {
    window
        .primitives()
        .iter()
        .all(|primitive| (primitive.attribute(0) & paf::ATTRIBUTE_WIDE_SCALE != 0) == wide)
}

#[test]
fn display_renewal_without_battle_windows_is_a_no_op() {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let before = words(&world);
    world.renew_battle_windows_for_display(true);
    world.renew_battle_windows_for_display(false);
    assert_eq!(words(&world), before);
}

#[test]
fn display_renewal_rewrites_bit27_of_every_live_battle_window() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let layout = placed(17);
    let presentation = &mut world.battle.presentation;
    presentation.hud = Some(HeroHud::new(layout.clone(), 0.0));
    presentation
        .retiring_huds
        .push(HeroHud::new(layout.clone(), 0.0));
    presentation
        .retiring_volty_damage
        .push(BattleVoltyDamage::new(
            BattleVoltyParameter::default(),
            layout.clone(),
            layout.clone(),
            0.0,
        )?);
    let mut icon = BattleStatusIcon::new(
        ActorId {
            index: 1,
            generation: 1,
        },
        0,
        0xA2,
        layout.clone(),
        layout,
        0.0,
    )?;
    icon.project([100.0, 50.0, 200.0], true)?;
    presentation.status_icons[3] = Some(icon);

    for wide in [true, false] {
        world.renew_battle_windows_for_display(wide);
        let presentation = &world.battle.presentation;
        assert!(all_wide(&presentation.hud.as_ref().unwrap().window, wide));
        assert!(all_wide(&presentation.retiring_huds[0].window, wide));
        assert!(all_wide(
            &presentation.retiring_volty_damage[0].window,
            wide
        ));
        let icon = presentation.status_icons[3].as_ref().unwrap();
        assert!(all_wide(&icon.window, wide));
        // A projected icon keeps its screen point; projection owns it.
        assert_eq!(icon.window.offset(), [100, 50]);
    }
    Ok(())
}

#[test]
fn status_window_hide_and_show_reach_its_icons_while_stopped() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.battle_window_message(0x10, 1)?;
    let layout = placed(17);
    let mut icon = BattleStatusIcon::new(
        ActorId {
            index: 1,
            generation: 1,
        },
        0,
        0xA2,
        layout.clone(),
        layout,
        0.0,
    )?;
    icon.project([100.0, 50.0, 200.0], true)?;
    world.battle.presentation.status_icons[0] = Some(icon);
    // The Camp hides the window, then stops it: the icon goes with the hide.
    world.battle_window_message(0x10, 4)?;
    world.battle_window_message(0x10, 8)?;
    assert!(
        !world.battle.presentation.status_icons[0]
            .as_ref()
            .unwrap()
            .visible
    );
    world.battle_window_message(0x10, 3)?;
    assert!(
        world.battle.presentation.status_icons[0]
            .as_ref()
            .unwrap()
            .visible
    );
    Ok(())
}
