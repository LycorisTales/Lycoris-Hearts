//! Optional original-source acceptance for the native step2 debug tools.
#![cfg(feature = "step2-debug")]

use lycoris_core::GameBuild;
use lycoris_engine::{
    debug_actions::{DebugMenuCommand, MAP_CHANGE_FLAG},
    debug_editors::{DebugEditorFrame, DebugEditorKind, ENEMY_PARAMETER_BYTES},
    interpreter::Interpreter,
    personal::{PERSONAL_BYTES, PERSONAL_COUNT},
    rng::EngineRandom,
    world::{EventAssets, PlaybackPolicy, World},
};
use lycoris_session_assets::SourceAssets;
use std::{io, path::Path};

const SELECT: u16 = 0x0001;
const DOWN: u16 = 0x0040;
const L2: u16 = 0x0100;
const R2: u16 = 0x0400;
const CIRCLE: u16 = 0x2000;
const CROSS: u16 = 0x4000;

fn press(world: &mut World, interpreter: &mut Interpreter, buttons: u16) -> bool {
    world.debug_editor_run_pad(interpreter, 0, 0, 0);
    world.debug_editor_run_pad(interpreter, buttons, buttons, 0)
}

fn frame(world: &World, kind: DebugEditorKind) -> DebugEditorFrame {
    let frame = world.debug_editor_frame().expect("open editor has a frame");
    assert_eq!(frame.kind, kind);
    assert_eq!(
        frame.texts.iter().filter(|text| text.text == ">>>").count(),
        1
    );
    frame
}

fn parameter_value(frame: &DebugEditorFrame, x: u16, y: u16) -> &str {
    &frame
        .texts
        .iter()
        .find(|text| text.x == x && text.y == y)
        .expect("native parameter cell is rendered")
        .text
}

fn friend_rows(frame: &DebugEditorFrame) -> Vec<u32> {
    frame
        .texts
        .iter()
        .filter(|text| text.x == 100)
        .map(|text| text.text.parse().expect("native friend ID is numeric"))
        .collect()
}

#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn source_native_editors_render_complete_roster_enemies_and_battle_pages() -> io::Result<()> {
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (mut assets, build, _) = SourceAssets::open(Path::new(&path))?;
    assert_eq!(
        build,
        GameBuild::Usa,
        "this acceptance fixture is the USA disc"
    );
    let source = assets
        .debug_editor_source()?
        .ok_or_else(|| io::Error::other("source debug editor tables unavailable"))?;
    assert_eq!(source.personal_names.len(), PERSONAL_COUNT);
    assert!(source.personal_names.iter().all(|name| name.len() <= 16));
    assert!(
        !source.personal_names[1].is_empty(),
        "Jack's source name must be present"
    );
    assert!(
        source.enemy_parameters.len() >= 177 * ENEMY_PARAMETER_BYTES,
        "the enemy table must cover the native initial-index range"
    );
    assert!(
        source
            .enemy_parameters
            .len()
            .is_multiple_of(ENEMY_PARAMETER_BYTES)
    );

    let initializer = assets.session_initializer_assets()?;
    let records = initializer.character_parameters();
    assert_eq!(records.len(), PERSONAL_COUNT * PERSONAL_BYTES);
    for (id, record) in records.chunks_exact(PERSONAL_BYTES).enumerate() {
        let name: Vec<u16> = record[0x2c..0x4c]
            .chunks_exact(2)
            .map(|word| u16::from_le_bytes([word[0], word[1]]))
            .take_while(|&word| word != 0)
            .collect();
        assert_eq!(
            source.personal_names[id], name,
            "source name {id} changed layout"
        );
    }
    let (seed, report) = initializer.fresh_r1_executed()?;
    assert!(report.finished, "authored title initializer did not finish");
    let ready = seed
        .ready()
        .ok_or_else(|| io::Error::other("source seed not ready"))?;
    let eligible: Vec<u32> = (1..PERSONAL_COUNT as u32)
        .filter(|&id| {
            ready
                .state
                .people
                .get(id)
                .is_some_and(|person| person.prefix()[0x55] != 0)
        })
        .collect();
    assert!(
        eligible.len() > 18,
        "real friend roster must exercise scrolling"
    );
    let mut interpreter = Interpreter::new(ready.state.flags.clone(), EngineRandom::from_seed(1));
    interpreter.values.global = ready.state.global_values;
    let mut world = World::new(build, PlaybackPolicy::default());
    world.install_session_seed(ready.clone());
    world.debug_editor_install_source(source.clone())?;
    assert!(world.debug_editor_source_ready());
    let persistent_before = world.session_seed.as_ref().unwrap().state.clone();

    assert!(world.debug_editor_open(DebugEditorKind::CharacterParameters, 1));
    let character = frame(&world, DebugEditorKind::CharacterParameters);
    assert_eq!(
        character.texts.len(),
        54,
        "all 26 personal rows must render"
    );
    let jack = ready.state.people.get(1).unwrap().prefix();
    assert_eq!(
        parameter_value(&character, 250, 176),
        jack[0x25].to_string()
    );
    let money = u32::from_le_bytes(jack[0x5c..0x60].try_into().unwrap());
    assert_eq!(parameter_value(&character, 542, 68), money.to_string());
    assert!(press(&mut world, &mut interpreter, CIRCLE));

    // The native selector skips IDs305..1000 between the two data domains.
    assert!(world.debug_editor_open(DebugEditorKind::CharacterParameters, 304));
    assert!(!press(&mut world, &mut interpreter, R2));
    let enemy = world
        .debug_editors
        .enemy_parameter(1001, 0)
        .ok_or_else(|| io::Error::other("first native enemy 1001/0 is missing"))?;
    assert_eq!(enemy.len(), ENEMY_PARAMETER_BYTES);
    assert_eq!(
        u16::from_le_bytes(enemy[0x26..0x28].try_into().unwrap()),
        1001
    );
    let enemy_level = enemy[0x25];
    let enemy_frame = frame(&world, DebugEditorKind::CharacterParameters);
    assert!(enemy_frame.texts[0].text.contains("(1001, 0)"));
    assert_eq!(enemy_frame.texts.len(), 54, "all 26 enemy rows must render");
    assert_eq!(
        parameter_value(&enemy_frame, 250, 176),
        enemy_level.to_string()
    );
    assert!(
        enemy_frame
            .texts
            .iter()
            .any(|text| text.text == "Item Drop Rate")
    );
    assert!(!press(&mut world, &mut interpreter, L2));
    assert!(
        frame(&world, DebugEditorKind::CharacterParameters).texts[0]
            .text
            .contains("(304, 0)")
    );
    assert!(press(&mut world, &mut interpreter, CIRCLE));

    assert!(world.debug_editor_open(DebugEditorKind::FriendList, 1));
    let friends = frame(&world, DebugEditorKind::FriendList);
    assert_eq!(friend_rows(&friends), eligible[..18]);
    let names: Vec<_> = friends
        .texts
        .iter()
        .filter(|text| text.native_name_position.is_some())
        .collect();
    assert_eq!(names.len(), 18);
    for (row, name) in names.into_iter().enumerate() {
        assert_eq!(
            name.name_words,
            source.personal_names[eligible[row] as usize]
        );
        assert_eq!(
            name.native_name_position,
            Some([-155, -155 + 22 * row as i16])
        );
        assert_eq!(name.name_scale.to_bits(), 0x3f333333);
    }
    for _ in 0..18 {
        assert!(!press(&mut world, &mut interpreter, DOWN));
    }
    let scrolled = frame(&world, DebugEditorKind::FriendList);
    assert_eq!(friend_rows(&scrolled), eligible[1..19]);
    let first_name = scrolled
        .texts
        .iter()
        .find(|text| text.native_name_position == Some([-155, -155]))
        .unwrap();
    assert_eq!(
        first_name.name_words,
        source.personal_names[eligible[1] as usize]
    );
    assert!(press(&mut world, &mut interpreter, SELECT));

    assert!(world.debug_editor_open(DebugEditorKind::BattleParameters, 1));
    for (page, rows) in [39, 39, 31, 12, 8].into_iter().enumerate() {
        let battle = frame(&world, DebugEditorKind::BattleParameters);
        assert_eq!(
            battle.texts.len(),
            3 + 2 * rows,
            "battle page {} is incomplete",
            page + 1
        );
        assert!(
            battle
                .texts
                .iter()
                .any(|text| text.text == format!("page({} / 5)", page + 1))
        );
        assert!(!press(&mut world, &mut interpreter, R2));
    }
    assert!(
        frame(&world, DebugEditorKind::BattleParameters)
            .texts
            .iter()
            .any(|text| text.text == "page(1 / 5)")
    );
    assert!(press(&mut world, &mut interpreter, CROSS));
    assert!(!world.debug_editor_is_open());
    assert!(
        world.debug_editor_source_ready(),
        "source tables survive editor closure"
    );
    assert_eq!(
        world.session_seed.as_ref().unwrap().state,
        persistent_before,
        "navigation must not mutate saved parameters or flags"
    );
    assert_eq!(
        assets.debug_editor_source()?.as_ref(),
        Some(&source),
        "opening native editors must retain the complete immutable source tables"
    );

    assert!(
        assets.debug_map_exists(754)?,
        "the source R1 field must be available"
    );
    assert!(
        assets.debug_map_exists(994)?,
        "the native debug field must be available"
    );
    assert!(
        !assets.debug_map_exists(u16::MAX)?,
        "an index beyond the disc table must not exist"
    );
    world.map.displayed = Some(754);
    for map in [1000, u16::MAX] {
        world.apply_debug_menu_command(
            &mut assets,
            &mut interpreter,
            DebugMenuCommand::ChangeMap(map),
        )?;
        assert!(world.debug_runtime.map_change_pending.is_none());
        assert_eq!(world.debug_runtime.native_flags & MAP_CHANGE_FLAG, 0);
        assert_eq!(world.map.slots.slots()[1].status, 0);
    }
    Ok(())
}
