use super::*;

#[test]
fn the_flag_search_takes_decimal_and_hex_and_refuses_the_rest() {
    assert_eq!(parse_flag("4736"), Ok(4736));
    assert_eq!(parse_flag(" 0x1280 "), Ok(0x1280));
    assert!(parse_flag("8192").is_err());
    assert!(parse_flag("").is_err());
    assert!(parse_flag("flag").is_err());
    match parse_flag("9000") {
        Err(error) => assert!(!error.contains("0x"), "{error}"),
        Ok(_) => panic!("9000 is not a flag"),
    }
}

#[test]
fn a_page_covers_the_whole_array_and_stops_at_the_last_flag() {
    assert_eq!(page_of(0), 0);
    assert_eq!(page_of(4736), 4608);
    assert_eq!(page_of(EVENT_FLAG_COUNT - 1), last_page());
    assert_eq!(last_page() + FLAGS_PER_PAGE, EVENT_FLAG_COUNT);
}

/// The binding is the tab's whole contract with playback: nothing is bound
/// unless the user asked for it *and* the document states a change *and*
/// the document is the user's own.
#[test]
fn an_empty_unbound_or_read_only_profile_seeds_nothing() {
    let mut tab = ProfileTab::default();
    assert!(tab.binding().is_none());
    tab.apply_to_next_play = true;
    assert!(tab.binding().is_none(), "an empty profile applies nothing");
    assert_eq!(
        profile_model::set_flag(&mut tab.profile, 4736, Some(true)),
        Ok(())
    );
    assert!(
        tab.binding().is_none(),
        "the page opens on Game start, which is what Play already uses"
    );
    tab.viewing = Viewing::Own;
    match tab.binding() {
        Some((name, profile)) => {
            assert_eq!(name, "unsaved profile");
            assert_eq!(profile.flags.get(&4736), Some(&true));
        }
        None => panic!("a stated flag on the user's own document is a binding"),
    }
    tab.apply_to_next_play = false;
    assert!(tab.binding().is_none());
}

/// "New profile" clones Game start, so an edit starts from a real base.
#[test]
fn new_profile_clones_the_game_start_when_one_is_known() {
    let mut start = GameProfile::default();
    assert!(profile_model::set_stat(&mut start, 1, "money", Some(100)).is_ok());
    let mut tab = ProfileTab {
        presets: PresetProfiles {
            identity: "test".to_owned(),
            game_start: Some(start.clone()),
            ..Default::default()
        },
        ..ProfileTab::default()
    };
    assert!(tab.read_only(), "the page opens on the game's own profile");
    tab.new_from_game_start();
    assert_eq!(tab.viewing, Viewing::Own);
    assert!(!tab.read_only());
    assert_eq!(
        tab.profile
            .characters
            .get(&1)
            .and_then(|c| c.fields.get("money")),
        Some(&100),
        "the copy carries the game's own money"
    );
    assert!(tab.dirty);

    // …and "Reset to game start" puts one character back to it.
    tab.character = 1;
    assert!(profile_model::set_stat(&mut tab.profile, 1, "money", Some(7)).is_ok());
    tab.reset_character();
    assert_eq!(
        tab.profile
            .characters
            .get(&1)
            .and_then(|c| c.fields.get("money")),
        Some(&100)
    );
}

/// The read-only profiles are pulled once per source, not once per frame.
#[test]
fn the_presets_are_copied_once_per_source() {
    let mut tab = ProfileTab::default();
    let mut presets = PresetProfiles {
        identity: "aaaa".to_owned(),
        game_start: Some(GameProfile::default()),
        status: "read from the game and kept for next time".to_owned(),
        ..Default::default()
    };
    tab.sync_presets(&presets);
    assert_eq!(tab.presets.identity, "aaaa");
    assert_eq!(tab.status.len(), 1);
    tab.sync_presets(&presets);
    assert_eq!(tab.status.len(), 1, "the same source is not pulled twice");
    presets.identity = "bbbb".to_owned();
    tab.sync_presets(&presets);
    assert_eq!(tab.presets.identity, "bbbb");
    assert_eq!(tab.status.len(), 2);
}

/// A stated bank replaces the record's own, so "set" and "left to the game"
/// have to survive a round trip through the document.
#[test]
fn a_bank_is_stated_and_unstated_without_leaving_an_empty_character_behind() {
    let mut tab = ProfileTab {
        character: 92,
        viewing: Viewing::Own,
        ..ProfileTab::default()
    };
    *Bank::Normal.rows_mut(tab.entry()) = Some(vec![InventoryRow {
        item: 81,
        quantity: 1,
        flags: 1,
    }]);
    assert!(tab.profile.characters.contains_key(&92));
    *Bank::Normal.rows_mut(tab.entry()) = None;
    tab.prune_character();
    assert!(tab.profile.characters.is_empty());
    assert!(tab.profile.is_empty());
}

/// Characters are found by the name the game gives them, not only by
/// number.
#[test]
fn the_character_search_matches_a_name_and_a_number() {
    let presets = PresetProfiles {
        roster: vec![
            String::new(),
            "Jack".to_owned(),
            "Ganz".to_owned(),
            String::new(),
        ],
        ..Default::default()
    };
    assert_eq!(presets.search("jack", 10), vec![1]);
    assert_eq!(presets.search("Ganz", 10), vec![2]);
    assert_eq!(presets.search("2", 10), vec![2]);
    assert_eq!(presets.search("", 10), vec![0, 1, 2, 3]);
    assert!(presets.search("nobody", 10).is_empty());
    assert_eq!(presets.character_label(1), "Jack (1)");
    assert_eq!(presets.character_label(3), "Character 3");
    assert_eq!(presets.party_slot_label(0), "Nobody");
}

#[test]
fn every_bank_capacity_is_the_engines_own() {
    assert_eq!(
        Bank::Special.capacity(),
        lycoris_engine::inventory::SPECIAL_BANK_CAPACITY
    );
    assert_eq!(
        Bank::Normal.capacity(),
        lycoris_engine::inventory::NORMAL_BANK_CAPACITY
    );
    assert_eq!(Section::ALL.len(), 5);
    assert!(
        lycoris_engine::profile::PERSONAL_FIELDS
            .iter()
            .any(|field| field.key == "money")
    );
}
/// Draw the whole workspace headlessly and read back every string it
/// actually painted.
///
/// The label tables above check what the page *can* say; this checks what
/// it *does* say, by running `browser` and every section of `central`
/// through a real `egui::Context` and walking the text out of the shapes
/// the frame produced. It is the closest thing to a screenshot this
/// workspace can express — the application's own capture path photographs
/// the cutscene picture, not the shell — and unlike a screenshot it can be
/// asserted on.
fn painted_text(run: impl FnMut(&mut Ui)) -> Vec<String> {
    let mut run = run;
    let context = egui::Context::default();
    // Two passes: egui sizes some widgets from the previous frame.
    let mut out = Vec::new();
    for pass in 0..2 {
        let mut output = context.run_ui(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, &mut run);
        });
        // The font atlas is uploaded once; nothing here has a renderer to
        // hand it to, and epaint refuses to be dropped holding it.
        output.textures_delta.clear();
        if pass == 1 {
            for clipped in output.shapes {
                collect_text(&clipped.shape, &mut out);
            }
        }
    }
    out
}

fn collect_text(shape: &egui::epaint::Shape, out: &mut Vec<String>) {
    match shape {
        egui::epaint::Shape::Text(text) => out.push(text.galley.text().to_owned()),
        egui::epaint::Shape::Vec(shapes) => {
            for shape in shapes {
                collect_text(shape, out);
            }
        }
        _ => {}
    }
}

/// A profile-tab state with the game's own documents in it, so the page has
/// something real to draw.
fn populated() -> ProfileTab {
    let mut start = GameProfile {
        current_character: Some(1),
        party: Some([1, 2, 0, 0, 0]),
        ..GameProfile::default()
    };
    start.clock = Some(ClockProfile {
        counters: [8_424_000, 0],
        selected: 0,
        running: [true, false],
        enabled: true,
    });
    start.global_values.insert(17, 1);
    for index in [0u32, 99, 220, 150, 4736] {
        start.flags.insert(index, true);
    }
    for character in [1u32, 2, 92] {
        let entry = start.characters.entry(character).or_default();
        entry.fields.insert("hp", 89);
        entry.fields.insert("hp_max", 89);
        entry.fields.insert("money", 100);
        entry.normal_bank = Some(vec![
            InventoryRow {
                item: 81,
                quantity: 1,
                flags: 1,
            },
            InventoryRow {
                item: 823,
                quantity: 2,
                flags: 0,
            },
        ]);
        entry.special_bank = Some(vec![InventoryRow {
            item: 2,
            quantity: 1,
            flags: 0,
        }]);
    }
    ProfileTab {
        presets: PresetProfiles {
            identity: "test".to_owned(),
            game_start: Some(start),
            blank: Some(GameProfile::default()),
            status: "read from the game and kept for next time".to_owned(),
            roster: {
                let mut roster = vec![String::new(); 305];
                roster[1] = "Jack".to_owned();
                roster[2] = "Ganz".to_owned();
                roster[92] = "Junzaburo".to_owned();
                roster
            },
            // A minimal item table: record 81 is kind 1, which the page
            // prints as "Weapon 81"; record 823 has no kind and stays
            // "Item 823", the honest form for a row this port cannot name.
            item_parameters: Some({
                let mut bytes = vec![0u8; 1024 * 28];
                bytes[81 * 28 + 0x14] = 0x10;
                std::sync::Arc::from(bytes)
            }),
            ..Default::default()
        },
        character: 92,
        show_unnamed: true,
        ..ProfileTab::default()
    }
}

/// Every word the page paints, in both the read-only and the editable
/// state, and in every section. Nothing in it names the engine.
#[test]
fn the_drawn_page_is_written_in_game_words_only() {
    const FORBIDDEN: [&str; 5] = ["0x", "cfg+", "::", "sltiu", "fresh_r1"];
    let mut seen: Vec<String> = Vec::new();
    for own in [false, true] {
        for section in Section::ALL {
            let mut tab = populated();
            tab.section = section;
            if own {
                tab.new_from_game_start();
            }
            let presets = tab.presets.clone();
            let bound = if own { Some("my run") } else { None };
            seen.extend(painted_text(|ui| {
                browser(&mut tab, ui, &presets, bound, "Game start (fresh)");
            }));
            seen.extend(painted_text(|ui| central(&mut tab, ui, &presets, None)));
            assert!(tab.errors.is_empty(), "{section:?}: {:?}", tab.errors);
        }
    }
    assert!(
        seen.len() > 200,
        "the page painted almost nothing: {}",
        seen.len()
    );
    // egui paints its own error text for a duplicated widget id; a page
    // built out of per-section grids and per-bank rows is exactly where
    // that happens, so it is asserted rather than eyeballed.
    for text in &seen {
        assert!(
            !text.contains('🔥') && !text.contains("Double-used"),
            "egui reported a widget id clash: {text:?}"
        );
    }
    for text in &seen {
        for needle in FORBIDDEN {
            assert!(
                !text.contains(needle),
                "the page painted {text:?}, which names the engine ({needle})"
            );
        }
    }
    let joined = seen.join("\n");
    for wanted in [
        "Game start (fresh)",
        "Blank",
        "Apply to the next Play",
        "The next Play starts from: Game start (fresh)",
        "Party",
        "Characters",
        "Event flags",
        "World clock",
        "Global values",
        "Jack (1)",
        "Junzaburo (92)",
        "Weapon 81",
        "Item 823",
        "Last item result (17)",
        "Flag 220 — In battle",
        "Day 1, 15:00",
        "Money",
        "Max HP",
        "Reset to game start",
        "New profile",
        "set by the game",
    ] {
        assert!(joined.contains(wanted), "the page never painted {wanted:?}");
    }
}

#[test]
fn the_page_names_the_state_it_is_showing() {
    let mut tab = populated();
    let presets = tab.presets.clone();
    for section in Section::ALL {
        tab.section = section;
        tab.live = None;
        assert_eq!(tab.comparison_heading(), "Game start");
        let idle = painted_text(|ui| central(&mut tab, ui, &presets, None)).join(
            "
",
        );
        assert!(
            idle.contains("Nothing is playing"),
            "{section:?} did not say the page is showing the seed: {idle}"
        );

        tab.live = Some(LiveView {
            event: "516/1".to_owned(),
            tick: 137,
            playing: true,
        });
        assert_eq!(tab.comparison_heading(), "Now playing");
        let live = painted_text(|ui| central(&mut tab, ui, &presets, None)).join(
            "
",
        );
        assert!(
            live.contains("Showing the game as it is now — event 516/1")
                && live.contains("moment 137"),
            "{section:?} did not name the running session: {live}"
        );
        assert!(
            !live.contains("Nothing is playing"),
            "{section:?} still claimed nothing was playing"
        );
    }
    // The two grids that carry a column heading swap it, and nothing else
    // on the page starts naming the engine.
    tab.section = Section::Characters;
    tab.live = None;
    let idle = painted_text(|ui| central(&mut tab, ui, &presets, None)).join(
        "
",
    );
    assert!(idle.contains("Game start") && !idle.contains("Now playing"));
    tab.live = Some(LiveView {
        event: "516/1".to_owned(),
        tick: 2,
        playing: false,
    });
    let live = painted_text(|ui| central(&mut tab, ui, &presets, None)).join(
        "
",
    );
    assert!(live.contains("Now playing"), "{live}");
    assert!(live.contains("paused at moment 2"), "{live}");
}

#[test]
fn the_debug_menu_flag_is_described_like_the_other_known_flags() {
    let label = profile_model::flag_label(8000);
    assert!(label.starts_with("Flag 8000 — "), "{label}");
    assert!(label.contains("developer menu"), "{label}");
    for forbidden in ["0x", "::", "Command_"] {
        assert!(!label.contains(forbidden), "{label} names the engine");
    }
}

/// The same page, with the game's own name tables attached: Jack's rows
/// print the written names disc file 24 carries, not the kind and number.
///
/// Needs `LYCORIS_GAME_PATH`; without it the check is skipped rather than
/// asserted against invented data.
#[test]
fn the_drawn_page_shows_jacks_items_by_their_own_names() {
    const FORBIDDEN: [&str; 4] = ["0x", "cfg+", "::", "chara-parameter"];
    let Some(names) = crate::profile_model::tests::disc_names() else {
        return;
    };
    let mut seen: Vec<String> = Vec::new();
    for section in Section::ALL {
        let mut tab = populated();
        tab.presets.names = Some(names.clone());
        tab.section = section;
        let presets = tab.presets.clone();
        seen.extend(painted_text(|ui| central(&mut tab, ui, &presets, None)));
        assert!(tab.errors.is_empty(), "{section:?}: {:?}", tab.errors);
    }
    let joined = seen.join("\n");
    for wanted in [
        // Jack's worn weapon and his carried herbs, by their own names.
        "Iron Edge ×1 — worn",
        "Herb Extract ×2",
        // The special bank's row, likewise.
        "Blue Orb ×1",
        "Jack (1)",
    ] {
        assert!(joined.contains(wanted), "the page never painted {wanted:?}");
    }
    // A named row never prints the kind-and-number fallback beside it.
    assert!(
        !joined.contains("Weapon 81"),
        "the page still printed the fallback for a named item"
    );
    for text in &seen {
        for needle in FORBIDDEN {
            assert!(
                !text.contains(needle),
                "the page painted {text:?}, which names the engine ({needle})"
            );
        }
    }
}
