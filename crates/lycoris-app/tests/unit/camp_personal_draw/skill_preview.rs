use super::super::*;
use lycoris_engine::{flags::EventFlags, world::camp_status_lists::PersonalList};

#[test]
fn source_skill_preview_draws_changed_numbers_colours_and_restores_stats_on_close() -> io::Result<()>
{
    let Some(path) = super::source_path() else {
        eprintln!("skipped: set LYCORIS_GAME_SOURCE");
        return Ok(());
    };
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    let build = lycoris_formats::build::identify(source.as_ref())?.build;
    let page = CampPersonalPage::load(source.as_ref(), build)?;
    let font = Font::load(source.as_ref(), build, &Default::default())?;
    let mut menu = CampMenu::default();
    assert!(menu.start(3));
    assert!(menu.select_tag(1));
    assert!(menu.confirm());
    assert!(menu.start_status_party(4, 0));
    assert!(menu.start_status_personal(1));
    menu.tick_animation(9.0);
    let mut flags = EventFlags::from_words([0; 256]);
    flags.set(1809, true); // Luck Plus, rank 1.
    let mut list = PersonalList::new(true, 0, &flags);
    list.stat_delta = Some([-20, 6, 12, 0, -7]);
    list.tick(9.0);
    let mut plate = page.shell.clone();
    replay_paf_animation(&mut plate, &page.entry, 9.0);
    let prims = primitives(&plate);
    let page11 = page.page(11).unwrap();

    for mode in [DisplayMode::FourThree, DisplayMode::SixteenNine] {
        // The base facts still describe the equipped skill while browsing.
        // On confirm they become the new stats; on cancel they stay the old.
        for (closing, committed, expected_values) in [
            (false, false, [1378, 327, 313, 222, 221]),
            (true, true, [1378, 327, 313, 222, 221]),
            (true, false, [1398, 321, 301, 222, 228]),
        ] {
            let mut facts = super::tekton_performance::status_facts();
            if committed {
                facts.stats.max_hp = 1378;
                facts.stats.strength = 327;
                facts.stats.defense = 313;
                facts.stats.luck = 221;
                facts.stats.skill = 4;
            }
            list.exit_bits = closing.then_some(0);
            menu.status_personal.as_mut().unwrap().list = Some(list);
            let (mut items, mut images, mut notes) = (Vec::new(), Vec::new(), Vec::new());
            draw(
                &mut items,
                &mut images,
                &page,
                &menu,
                &facts,
                mode,
                &font,
                None,
                &mut notes,
            )?;
            assert!(!notes.iter().any(|note| note.contains("glyph-missing")));
            // Native DispEquipHiLow401790: max HP, attack, defense,
            // evasion and luck use these objects and signed-difference colours.
            for (slot, (index, colour)) in [
                (13, 0x8050_0a00),
                (18, 0x8005_0f69),
                (19, 0x8005_0f69),
                (20, 0x8000_0000),
                (21, 0x8050_0a00),
            ]
            .into_iter()
            .enumerate()
            {
                let (value, width, maximum) = if slot == 0 {
                    (1032, 4, Some(expected_values[0]))
                } else {
                    (expected_values[slot], 3, None)
                };
                let (mut expected, mut expected_images) = (Vec::new(), Vec::new());
                draw_personal_number(
                    &mut expected,
                    &mut expected_images,
                    page11,
                    &prims,
                    &plate,
                    mode,
                    &mut 0,
                    index,
                    value,
                    width,
                    maximum,
                )?;
                if !closing {
                    recolour(&mut expected, colour);
                }
                shift_member(&mut expected, page.aliases[0], mode);
                assert!(
                    !expected.is_empty(),
                    "stat object {index} has no source digits"
                );
                for digit in expected {
                    let matching: Vec<_> = items
                        .iter()
                        .filter(|actual| {
                            actual.rect == digit.rect
                                && actual.texture.as_ref().map(|texture| texture.key)
                                    == digit.texture.as_ref().map(|texture| texture.key)
                        })
                        .collect();
                    assert_eq!(
                        matching.len(),
                        1,
                        "stat {index}, closing={closing}, committed={committed}"
                    );
                    assert_eq!(
                        matching[0].texture, digit.texture,
                        "preview number for stat {index}"
                    );
                    assert_eq!(
                        matching[0].corners, digit.corners,
                        "comparison colour for stat {index}"
                    );
                }
            }
        }
    }
    Ok(())
}
