//! Executed FreshR1 initializer placed at actual USA map504 stand1. Every
//! mutation below is ordinary pad through Select/debug/Camp; cold replay uses
//! the production LycoState codec and the same prepared original sources.
//! Actual map504 Command78/room request has no retained native owner: Strict
//! refusal is proved separately and this original-playtest route explicitly
//! uses Preview, preserving the omission through cold replay. This qualifies
//! Camp transaction behavior under that policy, not native room/BGM startup.
use super::*;
use crate::lycostate::LycoState;
use lycoris_core::sha256::Sha256;
use lycoris_engine::{
    game_state::SeedSource,
    inventory::PersonalInventory,
    pad::{self, Ps2PadState},
    world::{
        EventAssets,
        camp_item_use::{CampUseLife, CampUsePhase},
        game_mode::{CampItemsFocus, CampMenu, CampPage},
    },
};
use lycoris_formats::evd::Script;
use lycoris_session_assets::SourceAssets;
use serde_json::{Value, json};

const MAP: u32 = 504;
const SCRIPT_HASH: &str = "d79691dbab21b1b4f09d4ba9c2d0f3b037b730fe0f483e58baa5f5a4755c13d8";
const TABLE_HASH: &str = "5d9532403c20e18d4a793efd952609cbc631fa5cb130c08535abb8558c8586a8";

fn request() -> io::Result<PlayRequest> {
    let game_path = std::env::var_os("LYCORIS_USA_ISO")
        .or_else(|| std::env::var_os("LYCORIS_GAME_PATH"))
        .map(PathBuf::from)
        .ok_or_else(|| {
            io::Error::other("actual USA source required: LYCORIS_USA_ISO or LYCORIS_GAME_PATH")
        })?;
    let (mut assets, build, _) = SourceAssets::open(&game_path)?;
    assert_eq!(build, GameBuild::Usa);
    assets.prepare_map_for_script(MAP, || false)?;
    let payload = assets
        .map_script(MAP, 0)?
        .ok_or_else(|| io::Error::other("actual map504/script0 missing"))?;
    assert_eq!(payload.len(), 700);
    assert_eq!(Sha256::digest_hex(&payload), SCRIPT_HASH);
    let script = Script::parse(&payload, 1 << 20, 65_536)?;
    for (offset, header) in [(0xdc, 0x8003_0078), (0x2a0, 0x8000_0078)] {
        let room = script.instruction(offset)?;
        assert_eq!(room.header, header);
        assert!(room.operands.is_empty());
        assert_eq!(&payload[offset..offset + 4], &header.to_le_bytes());
    }
    let stand = assets
        .map_stand_position(MAP, 1)?
        .ok_or_else(|| io::Error::other("original map504 stand1 missing"))?;
    assert!(!stand.empty);
    assert_eq!(stand.authored, [295.0, -22.0, -249.0]);
    let seed = crate::game::verification_field_seed(&mut assets, SeedSource::FreshR1, MAP, 1)?;
    let ready = seed
        .ready()
        .ok_or_else(|| io::Error::other("executed source FreshR1 seed is not ready"))?;
    assert_eq!(
        Sha256::digest_hex(&ready.resources.item_parameters),
        TABLE_HASH
    );
    assert_eq!(ready.entry.active_map, Some(MAP));
    let inventory = &ready.state.people.get(1).unwrap().inventory;
    let raw0 = inventory.get(0).unwrap();
    assert_eq!(
        (raw0.item(), raw0.quantity(), raw0.flags()),
        (2, 1, 0),
        "actual first special-bank row is distinct from the Items filtered list"
    );
    let (index, item) = inventory
        .search(823, 0)
        .ok_or_else(|| io::Error::other("executed FreshR1 did not grant source823"))?;
    assert!(index > 0);
    assert_eq!((item.item(), item.quantity(), item.flags()), (823, 2, 0));
    let life = CampUseLife::from_prefix(ready.state.people.get(1).unwrap().prefix());
    assert_eq!((life.hp, life.ceiling(), life.state), (89, 89, 0));
    Ok(PlayRequest {
        game_path,
        file: MAP,
        script: 0,
        mode: 3,
        seed: 17,
        fast_seed: Some(17),
        current_character: 1,
        widescreen: false,
        world_clock_start_ticks: DEFAULT_WORLD_CLOCK_TICKS,
        ticks: None,
        witness: None,
        fast_forward: None,
        capture_hold: None,
        window_capture_holds: vec![],
        window_capture_fast_forward_lead: None,
        session_seed: Some(seed),
        field_entry: Some(SeedSource::FreshR1),
        normal_playtime: None,
        title_save_available: None,
        title_resume_flags: None,
        debug_block: false,
        player_attached: true,
        window_auto_confirm: None,
        message_auto_advance: false,
        voice_source_2: None,
        primary_voice_source: None,
        dual_voice_wait: false,
        preload_trigger_map: false,
        starting_map: Some(MAP),
        dialogue_mode: Default::default(),
        accuracy_preview: true,
    })
}
// Original map504 room/reverb request: offset220/argument3 (unlike163/328/2).
// Source declarations at672/argument0 are kept separate from actually reached rows.
fn strict_room_refusal(request: &PlayRequest) -> io::Result<Value> {
    let mut strict_request = request.clone();
    strict_request.accuracy_preview = false;
    let (mut strict, _) = start_session(&strict_request, || false)?;
    for _ in 0..16 {
        match strict.run() {
            Ok(_) => {}
            Err(error) => {
                let fault = error
                    .get_ref()
                    .and_then(|inner| {
                        inner.downcast_ref::<lycoris_engine::accuracy::UnsupportedBehavior>()
                    })
                    .ok_or_else(|| {
                        io::Error::other(format!(
                            "map504 refused before its expected source room IN01: {error}"
                        ))
                    })?;
                assert_eq!(fault.finding, "IN01");
                assert_eq!(fault.opcode, Some(0x78));
                assert_eq!(fault.offset, Some(220));
                assert_eq!(fault.slot, Some(0));
                assert_eq!(fault.script, Some(0));
                assert_eq!(
                    fault.form,
                    "opcode 0x78 positional/stack admission has no native owner"
                );
                return Ok(
                    json!({"finding":fault.finding,"observed_tick":fault.tick,"opcode":fault.opcode,
                    "offset":fault.offset,"slot":fault.slot,"script":fault.script,"production_reason":fault.form,
                    "source_script_sha256":SCRIPT_HASH,"source_header":"0x80030078","source_argument":3,"source_operands":[],
                    "actual_source_owner":"room/reverb SetRoom through gpRadiSound+E0",
                    "limitation":"native room/default-disabled admission and BGM Main share task+110; Preview does not qualify native startup timing"}),
                );
            }
        }
    }
    Err(io::Error::other(
        "Strict did not preserve actual map504 Command78@220 refusal in16bounded Runs",
    ))
}
fn preview_room_receipt(session: &PlaybackSession) -> Value {
    let reached: Vec<_> = session
        .interpreter()
        .trace()
        .iter()
        .filter(|row| row.slot == 0 && row.script == 0 && row.opcode == 0x78)
        .collect();
    let first = reached
        .iter()
        .find(|row| row.offset == 220)
        .expect("actual map504 initializer must reach its authored room request220");
    assert_eq!(first.argument, 3);
    assert!(first.operands.is_empty());
    assert_eq!(first.operand_count, 0);
    for row in &reached {
        assert!(
            matches!((row.offset, row.argument), (220, 3) | (672, 0)),
            "new source room request requires its own qualification: {row:?}"
        );
        assert!(row.operands.is_empty());
        assert_eq!(row.operand_count, 0);
    }
    assert!(session.world().audio.unresolved_commands > 0);
    let diagnostics = session.diagnostics();
    assert!(
        diagnostics
            .iter()
            .any(|row| row.code == "script.command.unimplemented"
                && row.opcode == Some(0x78)
                && row.message.contains("byte 0xdc"))
    );
    assert!(
        diagnostics
            .iter()
            .any(|row| row.code == "session.audio.positional" && row.opcode == Some(0x78))
    );
    let other_omissions: Vec<_> = diagnostics
        .iter()
        .filter(|row| {
            (row.code == "accuracy.preview.fallback" || row.code.starts_with("script.command."))
                && row.opcode != Some(0x78)
        })
        .collect();
    assert!(
        other_omissions.is_empty(),
        "additional source limitations need separate qualification: {other_omissions:?}"
    );
    json!({"accuracy_preview":true,"source_script_sha256":SCRIPT_HASH,
        "declared_room_commands":[{"offset":220,"header":"0x80030078","argument":3,"operands":[]},
            {"offset":672,"header":"0x80000078","argument":0,"operands":[]}],
        "actually_reached_room_commands":reached.iter().map(|row|json!({"tick":row.tick,"offset":row.offset,"argument":row.argument,"operands":row.operands})).collect::<Vec<_>>(),
        "unresolved_audio_commands":session.world().audio.unresolved_commands,
        "scope":"ordinary Camp and production cold transaction under explicit original-playtest Preview; native room/BGM startup remains unqualified"})
}

fn life(session: &PlaybackSession) -> CampUseLife {
    CampUseLife::from_prefix(
        session
            .world()
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .people
            .get(1)
            .unwrap()
            .prefix(),
    )
}
fn quantity(session: &PlaybackSession) -> u8 {
    session
        .world()
        .session_seed
        .as_ref()
        .unwrap()
        .state
        .people
        .get(1)
        .unwrap()
        .inventory
        .search(823, 0)
        .expect("the selected source823 stack must remain present")
        .1
        .quantity()
}
fn step(session: &mut PlaybackSession, pad: &mut Ps2PadState, held: u16) -> io::Result<()> {
    pad.sample(true, held, [128; 4], [0; 12]);
    session.set_pad_state(*pad);
    session.run()?;
    if let Some(frame) = session
        .world()
        .dissolve_frame
        .filter(|frame| frame.capture_pending)
    {
        // Ordinary, journalled renderer completion; never a flag/owner override.
        session.set_dissolve_capture_ready(frame.id);
    }
    Ok(())
}
fn neutral(session: &mut PlaybackSession, pad: &mut Ps2PadState, runs: usize) -> io::Result<()> {
    for _ in 0..runs {
        step(session, pad, 0)?;
    }
    Ok(())
}
fn pulse(
    session: &mut PlaybackSession,
    pad: &mut Ps2PadState,
    held: u16,
    release: usize,
) -> io::Result<()> {
    for _ in 0..8 {
        step(session, pad, held)?;
    }
    neutral(session, pad, release)
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct Boundary {
    tick: u64,
    digest: String,
    menu: CampMenu,
    prefix: [u8; 0x84],
    inventory: PersonalInventory,
    flag437: bool,
}
fn boundary(session: &PlaybackSession) -> Boundary {
    let person = session
        .world()
        .session_seed
        .as_ref()
        .unwrap()
        .state
        .people
        .get(1)
        .unwrap();
    Boundary {
        tick: session.tick().0,
        digest: session.last_digest().into(),
        menu: session.world().game_mode.menu.clone(),
        prefix: *person.prefix(),
        inventory: person.inventory.clone(),
        flag437: session.interpreter().flags.get(437),
    }
}
struct Saved {
    path: PathBuf,
    boundary: Boundary,
}
fn save(
    directory: &std::path::Path,
    label: &str,
    request: &PlayRequest,
    session: &mut PlaybackSession,
) -> io::Result<Saved> {
    let transcript = session.export_replay_transcript_checked()?;
    let cut = boundary(session);
    let child = cut
        .menu
        .items_use
        .as_ref()
        .ok_or_else(|| io::Error::other("Use cut has no retained child"))?;
    assert!(child.has_hp_lease());
    assert_eq!((life(session).hp, quantity(session)), (179, 2));
    let path = directory.join(format!("{label}-{}.lycostate", cut.tick));
    let state = LycoState::capture(
        request,
        transcript,
        json!({"fixture":"actual USA504/stand1, executed FreshR1, ordinary Select HP Max and Camp Use pad",
        "item_table_sha256":TABLE_HASH,"item":823,"effect":0x9016,"amount":90,"phase":format!("{:?}",child.phase),
        "hp":179,"quantity_before_native_list_work":2,"target_provider":child.provider.entries(),"source_room_preview":preview_room_receipt(session)}),
    )?;
    LycoState::write(&path, &state)?;
    session.resume_bgm_after_export()?;
    Ok(Saved {
        path,
        boundary: cut,
    })
}

#[test]
#[ignore = "requires actual USA source + LYCORIS_APP_TEST_OUTPUT; source-qualified Preview ordinary pad + companion Strict room guard and cold codec"]
fn actual_camp_use_pad_route_cold_applied_lease_and_before_count1_commit() -> io::Result<()> {
    let request = request()?;
    let output = std::env::var_os("LYCORIS_APP_TEST_OUTPUT")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_APP_TEST_OUTPUT required"))?
        .join(format!("camp-use-source-{}", std::process::id()));
    std::fs::create_dir_all(&output)?;
    let strict_receipt = strict_room_refusal(&request)?;
    std::fs::write(
        output.join("strict-source-room-refusal.json"),
        serde_json::to_vec_pretty(&strict_receipt).map_err(io::Error::other)?,
    )?;
    let (mut live, build) = start_session(&request, || false)?;
    assert_eq!(build.build, GameBuild::Usa);
    assert!(live.is_field());
    let mut pad = Ps2PadState::default();
    neutral(&mut live, &mut pad, 180)?;
    assert_eq!(live.world().map.displayed, Some(MAP));
    assert_eq!(live.world().application.task_readiness(2), 4);
    assert!(live.world().map.transition.is_none());
    assert!(!live.interpreter().flags.get(220));
    let source_room = preview_room_receipt(&live);
    let music = live
        .world()
        .audio
        .native_bgm
        .as_ref()
        .expect("actual map504 must own its native music controller")
        .snapshot();
    assert_eq!(music.phase, lycoris_engine::bgm_control::BgmPhase::Idle);
    assert!(music.active_bank >= 0);
    assert!(matches!(music.manager.music, 7 | 67));
    assert!(music.manager.admitted_count > 0);
    assert!(
        music.manager.published_played > 0,
        "repeated source297 Set/Play must reach readiness, not starve preparation"
    );
    std::fs::write(
        output.join("source-music-progress.json"),
        serde_json::to_vec_pretty(&json!({
            "tick": live.tick().0,
            "music": music.manager.music,
            "active_bank": music.active_bank,
            "admitted_count": music.manager.admitted_count,
            "published_played": music.manager.published_played,
            "phase": "Idle",
            "scope": "Implemented music progress under the recorded source78 Preview omission; not native room/startup qualification"
        })).map_err(io::Error::other)?,
    )?;
    std::fs::write(
        output.join("preview-source-room-scope.json"),
        serde_json::to_vec_pretty(&source_room).map_err(io::Error::other)?,
    )?;
    // Select page0,row0 -> page1,row3 Character Parameters -> HP Max row1.
    // Each 8-Run pulse ends with at least12 neutral Runs, below Repeat's first
    // held16 threshold. R2 adds exactly100, while the existing HP stays89.
    pulse(&mut live, &mut pad, pad::SELECT, 12)?;
    assert!(live.world().debug_menu.is_open());
    pulse(&mut live, &mut pad, pad::RIGHT, 12)?;
    for _ in 0..3 {
        pulse(&mut live, &mut pad, pad::DOWN, 12)?;
    }
    pulse(&mut live, &mut pad, pad::CROSS, 12)?;
    assert_eq!(
        live.world()
            .debug_editor_frame()
            .ok_or_else(|| io::Error::other("Select Character editor failed to open"))?
            .kind,
        lycoris_engine::debug_editors::DebugEditorKind::CharacterParameters
    );
    pulse(&mut live, &mut pad, pad::DOWN, 12)?;
    pulse(&mut live, &mut pad, pad::R2 | pad::RIGHT, 12)?;
    assert_eq!(
        (life(&live).hp, life(&live).ceiling(), life(&live).state),
        (89, 189, 0)
    );
    pulse(&mut live, &mut pad, pad::CIRCLE, 32)?;
    assert!(!live.world().debug_editor_is_open());
    assert!(!live.world().debug_menu.is_open());
    pulse(&mut live, &mut pad, pad::TRIANGLE, 92)?;
    assert!(live.world().game_mode.menu.active);
    assert_eq!(live.world().game_mode.menu.page, CampPage::Top);
    pulse(&mut live, &mut pad, pad::DOWN, 22)?;
    assert_eq!(live.world().game_mode.menu.selection, 2);
    pulse(&mut live, &mut pad, pad::CROSS, 32)?;
    assert_eq!(live.world().game_mode.menu.page, CampPage::Items);
    assert_eq!(
        live.world().game_mode.menu.items_focus,
        Some(CampItemsFocus::List)
    );
    let item_row = &live.world().game_mode.menu.items_rows.as_ref().unwrap()[0];
    let (raw_index, raw_item) = live
        .world()
        .session_seed
        .as_ref()
        .unwrap()
        .state
        .people
        .get(1)
        .unwrap()
        .inventory
        .search(823, 0)
        .unwrap();
    assert_eq!(
        (item_row.item, item_row.quantity),
        (823, 2),
        "first filtered Items row is823; raw compact row0 is not"
    );
    assert_eq!(usize::from(item_row.inventory_index), raw_index);
    assert_eq!(raw_item.quantity(), 2);
    pulse(&mut live, &mut pad, pad::CROSS, 22)?;
    assert_eq!(
        live.world().game_mode.menu.items_focus,
        Some(CampItemsFocus::Action)
    );
    pulse(&mut live, &mut pad, pad::CROSS, 42)?;
    let child = live
        .world()
        .game_mode
        .menu
        .items_use
        .as_ref()
        .ok_or_else(|| io::Error::other("source9016 target child was not admitted"))?;
    assert_eq!(child.phase, CampUsePhase::Selecting);
    assert!(child.cards[0].eligible);
    assert_eq!(
        (
            child.selection.effect(),
            child.selection.amount(),
            child.selection.mode()
        ),
        (0x9016, 90, 2)
    );
    let (raw_index, raw_item) = live
        .world()
        .session_seed
        .as_ref()
        .unwrap()
        .state
        .people
        .get(1)
        .unwrap()
        .inventory
        .search(823, 0)
        .unwrap();
    assert_eq!(usize::from(child.selection.row.index), raw_index);
    assert_eq!(child.selection.row.raw, *raw_item);
    assert_eq!(
        child.selection.row.bank,
        lycoris_engine::world::camp_item_use::InventoryBank::Normal
    );
    assert_eq!(child.provider.entries(), &[1]);
    assert!(!child.has_hp_lease());
    pulse(&mut live, &mut pad, pad::CROSS, 52)?;
    let child = live.world().game_mode.menu.items_use.as_ref().unwrap();
    assert_eq!(child.phase, CampUsePhase::Asking);
    assert!(
        child.ask.as_ref().unwrap().yes,
        "actual Target child defaults Yes"
    );
    step(&mut live, &mut pad, pad::CROSS)?;
    assert_eq!(
        live.world()
            .game_mode
            .menu
            .items_use
            .as_ref()
            .unwrap()
            .phase,
        CampUsePhase::AskResult
    );
    assert_eq!((life(&live).hp, quantity(&live)), (89, 2));
    step(&mut live, &mut pad, 0)?;
    let child = live.world().game_mode.menu.items_use.as_ref().unwrap();
    assert_eq!(child.phase, CampUsePhase::EffectVisible);
    assert!(child.has_hp_lease());
    assert_eq!(child.cards[0].feedback, 0x10);
    assert!(child.fx_pose().is_some());
    assert_eq!(
        (life(&live).hp, quantity(&live), life(&live).state),
        (179, 2, 0)
    );
    assert!(live.world().game_mode.owns_field_halt());
    let first = save(&output, "applied-before-inventory", &request, &mut live)?;
    let mut future = Vec::new();
    let mut pending = None;
    for _ in 0..80 {
        step(&mut live, &mut pad, 0)?;
        future.push(boundary(&live));
        if live
            .world()
            .game_mode
            .menu
            .items_use
            .as_ref()
            .is_some_and(|c| c.phase == CampUsePhase::ConsumePending)
        {
            assert_eq!((life(&live).hp, quantity(&live)), (179, 2));
            let action = live.world().game_mode.menu.items_action.unwrap();
            assert_eq!((action.result, action.count), (4, 1));
            pending = Some(save(&output, "before-list-count1", &request, &mut live)?);
        }
    }
    let pending = pending.ok_or_else(|| {
        io::Error::other("native Action result4/count1 boundary was never reached")
    })?;
    assert_eq!(
        (life(&live).hp, quantity(&live), life(&live).state),
        (179, 1, 0)
    );
    assert!(!live.interpreter().flags.get(437));
    assert!(live.world().game_mode.menu.items_use.is_none());
    assert_eq!(
        live.world().game_mode.menu.items_rows.as_ref().unwrap()[0].quantity,
        1
    );
    drop(live);
    for saved in [first, pending] {
        let state = LycoState::read(&saved.path)?;
        let (cold_request, cold_build) = state.restore_request(Some(&request.game_path))?;
        assert_eq!(cold_build, GameBuild::Usa);
        let (mut cold, _) = start_session(&cold_request, || false)?;
        cold.install_replay_transcript(state.transcript()?)?;
        while cold.replay_transcript_target().is_some() {
            cold.replay_transcript_step()?;
        }
        assert_eq!(
            boundary(&cold),
            saved.boundary,
            "cold replay must reconstruct retained geometry, HP lease and current inventory intent"
        );
        assert!(cold_request.accuracy_preview);
        preview_room_receipt(&cold);
        cold.resume_bgm_after_export()?;
        let mut cold_pad = Ps2PadState::default();
        for expected in future.iter().filter(|b| b.tick > saved.boundary.tick) {
            step(&mut cold, &mut cold_pad, 0)?;
            assert_eq!(
                &boundary(&cold),
                expected,
                "source cold future changed at{}",
                expected.tick
            );
        }
        assert_eq!((life(&cold).hp, quantity(&cold)), (179, 1));
        assert!(!cold.interpreter().flags.get(437));
        assert!(cold.world().game_mode.menu.items_use.is_none());
    }
    Ok(())
}
