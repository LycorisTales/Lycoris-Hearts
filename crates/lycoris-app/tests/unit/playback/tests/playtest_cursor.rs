//! Actual USA map504/stand1, executed FreshR1, ordinary Camp pad and cold
//! production codec acceptance. Commands uses the source-native Select editor
//! as an explicit development setup. Neither route identifies the unrecorded
//! historical CB10c cursor caller at tick5880.
//! Original map504's room requests remain explicitly unowned: this fixture
//! uses the original playtest Preview policy and pairs it with a Strict78
//! source refusal. It qualifies cursor restoration, not full native startup
//! or BGM admission timing across the omitted shared room-manager task.
#![cfg(feature = "step2-debug")]

use super::*;
use crate::{camp_personal_draw::CampPersonalPage, lycostate::LycoState};
use lycoris_core::sha256::Sha256;
use lycoris_engine::{
    cursor_orbit::OrbitSegment,
    game_state::SeedSource,
    pad::{self, Ps2PadState},
    world::{
        EventAssets,
        camp_cursor_layout::CampCursorLayout,
        game_mode::{CampCursorPoint, CampMenu, CampPage},
    },
};
use lycoris_formats::{evd::Script, paf, source};
use lycoris_render::view::DisplayMode;
use lycoris_session_assets::SourceAssets;
use serde_json::{Value, json};

const MAP: u32 = 504;
const PAF_HASH: &str = "2ff17662a6ed9c8486fe9662a0f7690f883f13fc0cbd58afa8e009a3a027b76f";
const SCRIPT_HASH: &str = "d79691dbab21b1b4f09d4ba9c2d0f3b037b730fe0f483e58baa5f5a4755c13d8";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Route {
    Volty,
    Commands,
}

impl Route {
    fn name(self) -> &'static str {
        match self {
            Self::Volty => "volty",
            Self::Commands => "commands-debug-flags",
        }
    }
    fn parent(self) -> u8 {
        match self {
            Self::Volty => 13,
            Self::Commands => 12,
        }
    }
    fn child(self) -> CampCursorPoint {
        match self {
            Self::Volty => CampCursorPoint::Volty(1),
            Self::Commands => CampCursorPoint::CommandRow(0),
        }
    }
}

fn request(wide: bool) -> io::Result<PlayRequest> {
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
        .ok_or_else(|| io::Error::other("original map504/script0 missing"))?;
    assert_eq!(payload.len(), 700);
    assert_eq!(Sha256::digest_hex(&payload), SCRIPT_HASH);
    let script = Script::parse(&payload, 1 << 20, 65_536)?;
    for (offset, header) in [(0xDC, 0x8003_0078), (0x2A0, 0x8000_0078)] {
        let command = script.instruction(offset)?;
        assert_eq!(command.header, header);
        assert!(command.operands.is_empty());
    }
    let stand = assets
        .map_stand_position(MAP, 1)?
        .ok_or_else(|| io::Error::other("original map504 stand1 missing"))?;
    assert!(!stand.empty);
    assert_eq!(stand.authored, [295.0, -22.0, -249.0]);
    let seed = crate::game::verification_field_seed(&mut assets, SeedSource::FreshR1, MAP, 1)?;
    let ready = seed
        .ready()
        .ok_or_else(|| io::Error::other("executed FreshR1 seed is not ready"))?;
    assert_eq!(ready.entry.active_map, Some(MAP));
    let person = ready.state.people.get(1).unwrap();
    let life = lycoris_engine::world::camp_item_use::CampUseLife::from_prefix(person.prefix());
    assert_eq!((life.hp, life.ceiling(), life.state), (89, 89, 0));
    let item = person.inventory.get(0).unwrap();
    assert_eq!(
        (item.item(), item.quantity(), item.flags()),
        (2, 1, 0),
        "native raw inventory row0 is equipment2; cursor entry requires no item grant"
    );
    Ok(PlayRequest {
        game_path,
        file: MAP,
        script: 0,
        mode: 3,
        seed: 17,
        fast_seed: Some(17),
        current_character: 1,
        widescreen: wide,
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
                            "map504 refused before its expected source78 IN01: {error}"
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
                return Ok(json!({"finding": fault.finding, "tick": fault.tick,
                    "opcode": fault.opcode, "offset": fault.offset, "slot": fault.slot, "script": fault.script,
                    "production_reason": fault.form, "map_script0_sha256": SCRIPT_HASH,
                    "actual_source_header": "0x80030078", "argument": 3, "operands": [],
                    "exact_bytes": "78000380", "native_effect": "gpRadiSound+E0 = argument&15; returns0",
                    "possible_bgm_admission_dependency": "unowned SetRoom/Main shares task+110 with PlayMusic"}));
            }
        }
    }
    Err(io::Error::other(
        "Strict did not retain the authored map504 source78 refusal within16 Runs",
    ))
}

fn reject_extra_preview_omissions(session: &PlaybackSession) {
    let other_omissions: Vec<_> = session
        .diagnostics()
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
}

fn preview_room_omission(session: &PlaybackSession) -> Value {
    reject_extra_preview_omissions(session);
    let reached: Vec<_> = session
        .interpreter()
        .trace()
        .iter()
        .filter(|row| row.slot == 0 && row.script == 0 && row.opcode == 0x78)
        .collect();
    let first = reached
        .iter()
        .find(|row| row.offset == 220)
        .expect("ordinary map504 initializer must execute its actual room3 command");
    assert_eq!(first.argument, 3);
    assert_eq!(first.operand_count, 0);
    assert!(first.operands.is_empty());
    for row in &reached {
        assert!(
            matches!((row.offset, row.argument), (220, 3) | (672, 0)),
            "a different source78 form needs separate qualification: {row:?}"
        );
        assert_eq!(row.operand_count, 0);
        assert!(row.operands.is_empty());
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
    json!({"accuracy_preview": true, "policy": "explicit original playtest Preview",
        "map_script0_sha256": SCRIPT_HASH,
        "authored_source78": [{"offset": 220, "header": "0x80030078", "argument": 3, "operands": []},
            {"offset": 672, "header": "0x80000078", "argument": 0, "operands": []}],
        "actually_reached_source78": reached.iter().map(|row| json!({
            "tick": row.tick, "slot": row.slot, "script": row.script, "offset": row.offset,
            "opcode": row.opcode, "argument": row.argument, "operand_count": row.operand_count,
            "operands": row.operands})).collect::<Vec<_>>(),
        "unresolved_audio_commands": session.world().audio.unresolved_commands,
        "native_map_startup_order_qualified": false, "full_native_bgm_qualified": false,
        "shared_room_task_limitation": "unowned SetRoom/Main task+110 can affect PlayMusic admission and ordering",
        "all_diagnostics": diagnostics})
}

struct Geometry {
    page: CampPersonalPage,
    layout: CampCursorLayout,
    /// Original PAF5 second-table aliases, separately owned by each base.
    aliases: [i16; 3],
}

impl Geometry {
    fn load(request: &PlayRequest) -> io::Result<Self> {
        let source = source::open_source(&request.game_path, source::DEFAULT_READ_LIMIT)
            .map_err(|error| io::Error::other(error.to_string()))?;
        let archive = paf::read_archive(source.as_ref(), 5, 32 * 1024 * 1024)?
            .ok_or_else(|| io::Error::other("actual PAF5 missing"))?;
        assert_eq!(archive.span, 0xA800..0x19000);
        assert_eq!(archive.bytes.len(), 365464);
        assert_eq!(Sha256::digest_hex(&archive.bytes), PAF_HASH);
        let kods = archive.kods()?;
        assert_eq!(kods.count, 763);
        assert!(kods.has_second_table);
        let aliases = [
            kods.raw(512, true)? as i16,
            kods.raw(210, true)? as i16,
            kods.raw(290, true)? as i16,
        ];
        assert_eq!(aliases[1..], [80, 40]);
        for id in [216, 218, 296, 298] {
            let track = archive
                .member(id, &paf::Limits::default())?
                .ok_or_else(|| io::Error::other(format!("actual displacement PAF{id} missing")))?;
            assert_eq!(track.duration, 9);
            assert_eq!(track.blocks.first().unwrap().timestamp, 1);
            assert_eq!(
                track.evaluate(0.0, [0, 0]).primitives[0].position,
                None,
                "clock0 must precede the actual relative position key, member{id}"
            );
        }
        Ok(Self {
            page: CampPersonalPage::load(source.as_ref(), GameBuild::Usa)?,
            layout: CampCursorLayout::load(&archive)?,
            aliases,
        })
    }
    fn alias(&self, base: usize, wide: bool) -> f32 {
        if wide {
            f32::from(self.aliases[base])
        } else {
            0.0
        }
    }
}

fn step(session: &mut PlaybackSession, pad: &mut Ps2PadState, held: u16) -> io::Result<()> {
    pad.sample(true, held, [128; 4], [0; 12]);
    session.set_pad_state(*pad);
    session.run().map_err(|error| {
        io::Error::new(
            error.kind(),
            format!(
                "actual map504 cursor Run at{} held{held:#06x}: {error}",
                session.tick().0
            ),
        )
    })?;
    if let Some(frame) = session
        .world()
        .dissolve_frame
        .filter(|frame| frame.capture_pending)
    {
        // Ordinary journalled renderer completion, never an owner/flag override.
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

fn prepare_commands(session: &mut PlaybackSession, pad: &mut Ps2PadState) -> io::Result<()> {
    assert!(!session.interpreter().flags.get(319));
    assert!(!session.interpreter().flags.get(951));
    pulse(session, pad, pad::SELECT, 12)?;
    assert!(session.world().debug_menu.is_open());
    pulse(session, pad, pad::RIGHT, 12)?;
    for _ in 0..5 {
        pulse(session, pad, pad::DOWN, 12)?;
    }
    pulse(session, pad, pad::CROSS, 22)?;
    assert_eq!(
        session
            .world()
            .debug_editor_frame()
            .ok_or_else(|| io::Error::other("source Select EventFlags editor did not open"))?
            .kind,
        lycoris_engine::debug_editors::DebugEditorKind::EventFlags
    );
    // Row31,col9 ->319. Each release resets native repeat before the next move.
    for _ in 0..3 {
        pulse(session, pad, pad::R1 | pad::DOWN, 12)?;
    }
    pulse(session, pad, pad::DOWN, 12)?;
    pulse(session, pad, pad::R1 | pad::RIGHT, 12)?;
    pulse(session, pad, pad::CROSS, 12)?;
    assert!(!session.interpreter().flags.get(319));
    pulse(session, pad, pad::CIRCLE, 12)?;
    assert!(session.interpreter().flags.get(319));
    // Row31+60+4=95,col1 ->951. Circle toggles; Select closes this editor.
    for _ in 0..6 {
        pulse(session, pad, pad::R1 | pad::DOWN, 12)?;
    }
    for _ in 0..4 {
        pulse(session, pad, pad::DOWN, 12)?;
    }
    pulse(session, pad, pad::R1 | pad::LEFT, 12)?;
    pulse(session, pad, pad::RIGHT, 12)?;
    pulse(session, pad, pad::CROSS, 12)?;
    assert!(!session.interpreter().flags.get(951));
    pulse(session, pad, pad::CIRCLE, 12)?;
    assert!(session.interpreter().flags.get(951));
    pulse(session, pad, pad::SELECT, 32)?;
    assert!(!session.world().debug_editor_is_open());
    assert!(!session.world().debug_menu.is_open());
    assert!(!session.interpreter().flags.get(220));
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Boundary {
    tick: u64,
    digest: String,
    menu: CampMenu,
    position_bits: [u32; 2],
    draw_position: [i16; 2],
    target_bits: [u32; 2],
    app_target: [i16; 2],
    orbit: Vec<OrbitSegment>,
    /// Includes the remaining move/line clocks, stop key and all orbit slots.
    cursor_words: Vec<u32>,
    flags: [bool; 3],
}

fn boundary(session: &PlaybackSession, geometry: &Geometry, wide: bool) -> io::Result<Boundary> {
    reject_extra_preview_omissions(session);
    let menu = &session.world().game_mode.menu;
    let point = menu
        .cursor_point()
        .ok_or_else(|| io::Error::other("ordinary Personal cursor point missing"))?;
    let target = geometry
        .layout
        .point_object(menu, point, wide)
        .ok_or_else(|| {
            io::Error::other(format!(
                "prepared source cursor object missing at {point:?}"
            ))
        })?
        .float_target();
    let mode = if wide {
        DisplayMode::SixteenNine
    } else {
        DisplayMode::FourThree
    };
    let app_target =
        crate::camp_personal_draw::point_cursor_object(&geometry.page, menu, point, mode)
            .and_then(|object| object.target())
            .ok_or_else(|| {
                io::Error::other(format!("app source cursor consumer missing at {point:?}"))
            })?;
    assert!(target.into_iter().all(f32::is_finite));
    // Qualified finite small coordinates: EE CVT.W.S truncates, then SH keeps
    // signed low16. Compare both source consumers without rounding the float.
    assert_eq!(app_target, target.map(|value| value.trunc() as i32 as i16));
    let cursor = menu.native_cursor;
    let position = cursor
        .position()
        .ok_or_else(|| io::Error::other("retained native cursor position missing"))?;
    assert!(position.into_iter().all(f32::is_finite));
    let mut cursor_words = Vec::new();
    cursor.fold_digest(&mut |word| cursor_words.push(word));
    Ok(Boundary {
        tick: session.tick().0,
        digest: session.last_digest().into(),
        menu: menu.clone(),
        position_bits: position.map(f32::to_bits),
        draw_position: cursor.draw_position().unwrap(),
        target_bits: target.map(f32::to_bits),
        app_target,
        orbit: cursor.orbit.orbit.segments().copied().collect(),
        cursor_words,
        flags: [220, 319, 951].map(|flag| session.interpreter().flags.get(flag)),
    })
}

struct Saved {
    path: PathBuf,
    boundary: Boundary,
    pad: Ps2PadState,
}
struct Future {
    held: u16,
    boundary: Boundary,
}

fn save(
    directory: &std::path::Path,
    label: &str,
    request: &PlayRequest,
    session: &mut PlaybackSession,
    pad: Ps2PadState,
    geometry: &Geometry,
    route: Route,
    strict_refusal: &Value,
) -> io::Result<Saved> {
    let transcript = session.export_replay_transcript_checked()?;
    let cut = boundary(session, geometry, request.widescreen)?;
    let path = directory.join(format!("{label}-{}.lycostate", cut.tick));
    let state = LycoState::capture(
        request,
        transcript,
        json!({
            "fixture": "actual USA504/stand1, executed FreshR1, ordinary Camp pad",
            "route": route.name(), "commands_flags": "Select EventFlags pad setup only when Commands",
            "historical_5880_caller": "unknown; this source branch does not reconstruct it",
            "aspect": if request.widescreen { "16:9" } else { "4:3" },
            "paf5_sha256": PAF_HASH, "paf5_wide_aliases_512_210_290": geometry.aliases,
            "strict_command78_refusal": strict_refusal, "preview_omission": preview_room_omission(session),
            "cursor_point": format!("{:?}", cut.menu.cursor_point()),
            "position_bits": cut.position_bits, "draw_position": cut.draw_position,
            "target_bits": cut.target_bits, "cursor_words": cut.cursor_words,
            "saved_held_pad": pad.held, "cut": label,
        }),
    )?;
    LycoState::write(&path, &state)?;
    session.resume_bgm_after_export()?;
    eprintln!(
        "CURSOR_COLD_SAVE route{} wide{} {label} tick{} float{:?} draw{:?} point{:?} orbit{}",
        route.name(),
        request.widescreen,
        cut.tick,
        cut.position_bits.map(f32::from_bits),
        cut.draw_position,
        cut.menu.cursor_point(),
        cut.orbit.len()
    );
    Ok(Saved {
        path,
        boundary: cut,
        pad,
    })
}

fn record_step(
    session: &mut PlaybackSession,
    pad: &mut Ps2PadState,
    held: u16,
    geometry: &Geometry,
    wide: bool,
    future: &mut Vec<Future>,
) -> io::Result<()> {
    step(session, pad, held)?;
    future.push(Future {
        held,
        boundary: boundary(session, geometry, wide)?,
    });
    Ok(())
}

fn record_runs(
    session: &mut PlaybackSession,
    pad: &mut Ps2PadState,
    held: u16,
    runs: usize,
    geometry: &Geometry,
    wide: bool,
    future: &mut Vec<Future>,
) -> io::Result<()> {
    for _ in 0..runs {
        record_step(session, pad, held, geometry, wide, future)?;
    }
    Ok(())
}

fn source_case(route: Route, wide: bool) -> io::Result<()> {
    let request = request(wide)?;
    let geometry = Geometry::load(&request)?;
    let root = std::env::var_os("LYCORIS_APP_TEST_OUTPUT")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_APP_TEST_OUTPUT required"))?;
    std::fs::create_dir_all(&root)?;
    let directory = root.join(format!(
        "cursor-{}-{}-{}",
        route.name(),
        if wide { "16x9" } else { "4x3" },
        std::process::id()
    ));
    // An existing evidence directory is refused, never silently replaced.
    std::fs::create_dir(&directory)?;
    let strict_refusal = strict_room_refusal(&request)?;
    std::fs::write(
        directory.join("strict-command78-refusal.json"),
        serde_json::to_vec_pretty(&strict_refusal)?,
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
    assert!(!live.interpreter().flags.get(319));
    assert!(!live.interpreter().flags.get(951));
    let preview_scope = preview_room_omission(&live);
    std::fs::write(
        directory.join("initial-preview-command78-scope.json"),
        serde_json::to_vec_pretty(&preview_scope)?,
    )?;
    if route == Route::Commands {
        prepare_commands(&mut live, &mut pad)?;
    }
    pulse(&mut live, &mut pad, pad::TRIANGLE, 92)?;
    assert_eq!(live.world().game_mode.menu.page, CampPage::Top);
    pulse(&mut live, &mut pad, pad::CROSS, 52)?;
    assert_eq!(live.world().game_mode.menu.page, CampPage::Status);
    pulse(&mut live, &mut pad, pad::CROSS, 32)?;
    assert_eq!(live.world().game_mode.menu.page, CampPage::PersonalStatus);
    let child = live.world().game_mode.menu.status_personal.unwrap();
    assert_eq!((child.character, child.focus), (1, 1));
    assert!(child.entry_clock() >= 9.0);
    let initial = boundary(&live, &geometry, wide)?;
    let personal1 = [-251.0 + geometry.alias(0, wide), -180.0];
    assert_eq!(initial.position_bits.map(f32::from_bits), personal1);
    assert_eq!(initial.target_bits.map(f32::from_bits), personal1);

    step(&mut live, &mut pad, pad::UP)?;
    assert_eq!(
        live.world().game_mode.menu.cursor_point(),
        Some(CampCursorPoint::Personal(13))
    );
    assert_eq!(
        live.world().game_mode.menu.native_cursor.position(),
        Some(personal1),
        "initiating direction Run retains the old float coordinates"
    );
    step(&mut live, &mut pad, 0)?;
    let fractional = boundary(&live, &geometry, wide)?;
    let position = fractional.position_bits.map(f32::from_bits);
    assert!(live.world().game_mode.menu.native_cursor.moving());
    assert!(position.iter().any(|value| value.fract() != 0.0));
    assert_eq!(
        fractional.draw_position,
        position.map(|value| value.trunc() as i32 as i16)
    );
    assert_ne!(
        fractional.draw_position,
        position.map(|value| value.round_ties_even() as i32 as i16),
        "fractional source movement distinguishes EE truncate from nearest-even"
    );
    assert!((position[1] + 150.59259).abs() < 0.001);
    if !wide {
        assert!((position[0] + 222.55554).abs() < 0.001);
        assert_eq!(fractional.draw_position, [-222, -150]);
    }
    assert!(
        fractional
            .orbit
            .iter()
            .any(|segment| segment.from != segment.to)
    );
    let mut saved = vec![save(
        &directory,
        "fractional-personal1-to13",
        &request,
        &mut live,
        pad,
        &geometry,
        route,
        &strict_refusal,
    )?];
    let mut future = Vec::new();
    record_runs(&mut live, &mut pad, 0, 28, &geometry, wide, &mut future)?;
    assert_eq!(
        live.world().game_mode.menu.native_cursor.position(),
        Some([133.0 + geometry.alias(1, wide), 217.0])
    );
    if route == Route::Commands {
        record_step(&mut live, &mut pad, pad::LEFT, &geometry, wide, &mut future)?;
        record_runs(&mut live, &mut pad, 0, 29, &geometry, wide, &mut future)?;
        assert_eq!(
            live.world().game_mode.menu.cursor_point(),
            Some(CampCursorPoint::Personal(12))
        );
        assert_eq!(
            live.world().game_mode.menu.native_cursor.position(),
            Some([-15.0 + geometry.alias(2, wide), 220.0])
        );
    }
    record_step(
        &mut live,
        &mut pad,
        pad::CROSS,
        &geometry,
        wide,
        &mut future,
    )?;
    assert_eq!(
        live.world().game_mode.menu.cursor_point(),
        Some(route.child())
    );
    let child = live.world().game_mode.menu.status_personal.unwrap();
    let open_target = match route {
        Route::Volty => {
            let volty = child.volty.unwrap();
            assert_eq!(
                (volty.row, volty.lift_clock(), volty.drop_clock()),
                (1, 0.0, None)
            );
            [137.0 + geometry.alias(1, wide), 273.0]
        }
        Route::Commands => {
            let list = child.list.unwrap();
            assert!(!list.skills);
            assert_eq!(
                (list.id(), list.row(), list.clock(), list.exit_clock()),
                (Some(1), 0, 0.0, None)
            );
            [-11.0 + geometry.alias(2, wide), 272.0]
        }
    };
    assert_eq!(
        boundary(&live, &geometry, wide)?
            .target_bits
            .map(f32::from_bits),
        open_target
    );
    saved.push(save(
        &directory,
        "child-opening-clock0",
        &request,
        &mut live,
        pad,
        &geometry,
        route,
        &strict_refusal,
    )?);
    record_runs(
        &mut live,
        &mut pad,
        pad::CROSS,
        7,
        &geometry,
        wide,
        &mut future,
    )?;
    record_runs(&mut live, &mut pad, 0, 22, &geometry, wide, &mut future)?;
    let settled_target = match route {
        Route::Volty => [-34.0 + geometry.alias(1, wide), 178.0],
        Route::Commands => [-9.0 + geometry.alias(2, wide), -9.0],
    };
    assert_eq!(
        boundary(&live, &geometry, wide)?
            .target_bits
            .map(f32::from_bits),
        settled_target
    );
    record_step(
        &mut live,
        &mut pad,
        pad::CIRCLE,
        &geometry,
        wide,
        &mut future,
    )?;
    let child = live.world().game_mode.menu.status_personal.unwrap();
    match route {
        Route::Volty => {
            assert_eq!(child.volty.unwrap().drop_clock(), Some(0.0));
            assert_eq!(
                live.world().game_mode.menu.cursor_point(),
                Some(route.child())
            );
            assert_eq!(
                boundary(&live, &geometry, wide)?
                    .target_bits
                    .map(f32::from_bits),
                settled_target
            );
        }
        Route::Commands => {
            assert_eq!(child.list.unwrap().exit_clock(), Some(0.0));
            assert_eq!(
                live.world().game_mode.menu.cursor_point(),
                Some(CampCursorPoint::Personal(12)),
                "accepted Circle immediately selects the live parent label, without forcing a stale row"
            );
            assert_eq!(
                boundary(&live, &geometry, wide)?
                    .target_bits
                    .map(f32::from_bits),
                [-15.0 + geometry.alias(2, wide), 220.0]
            );
        }
    }
    saved.push(save(
        &directory,
        "child-closing-clock0",
        &request,
        &mut live,
        pad,
        &geometry,
        route,
        &strict_refusal,
    )?);
    record_runs(
        &mut live,
        &mut pad,
        pad::CIRCLE,
        7,
        &geometry,
        wide,
        &mut future,
    )?;
    record_runs(&mut live, &mut pad, 0, 32, &geometry, wide, &mut future)?;
    let child = live.world().game_mode.menu.status_personal.unwrap();
    assert!(child.volty.is_none() && child.list.is_none());
    assert_eq!(
        live.world().game_mode.menu.cursor_point(),
        Some(CampCursorPoint::Personal(route.parent()))
    );
    drop(live);
    drop(geometry);

    for saved in saved {
        let state = LycoState::read(&saved.path)?;
        let (cold_request, cold_build) = state.restore_request(Some(&request.game_path))?;
        assert_eq!(cold_build, GameBuild::Usa);
        assert_eq!(cold_request.widescreen, wide);
        assert!(
            cold_request.accuracy_preview,
            "cold codec must retain the explicit original Preview policy"
        );
        let cold_geometry = Geometry::load(&cold_request)?;
        let (mut cold, _) = start_session(&cold_request, || false)?;
        cold.install_replay_transcript(state.transcript()?)?;
        while cold.replay_transcript_target().is_some() {
            cold.replay_transcript_step()?;
        }
        assert_eq!(
            boundary(&cold, &cold_geometry, wide)?,
            saved.boundary,
            "production cold codec must reconstruct unquantized cursor, all orbit slots/clocks and source child"
        );
        let cold_preview_scope = preview_room_omission(&cold);
        std::fs::write(
            directory.join(format!(
                "cold-preview-command78-scope-{}.json",
                saved.boundary.tick
            )),
            serde_json::to_vec_pretty(&cold_preview_scope)?,
        )?;
        cold.resume_bgm_after_export()?;
        // Keep the saved held state: Cross/Circle clock0 saves must not create
        // a new edge in the first following Run after cold reconstruction.
        let mut cold_pad = saved.pad;
        let mut compared = 0;
        for expected in future
            .iter()
            .filter(|entry| entry.boundary.tick > saved.boundary.tick)
        {
            step(&mut cold, &mut cold_pad, expected.held)?;
            assert_eq!(
                boundary(&cold, &cold_geometry, wide)?,
                expected.boundary,
                "source cursor cold future changed at{} route{} wide{}",
                expected.boundary.tick,
                route.name(),
                wide
            );
            compared += 1;
        }
        assert!(
            compared >= 39,
            "every source cut has a bounded substantial future"
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires actual USA source + LYCORIS_APP_TEST_OUTPUT; ordinary Preview Volty pad, companion Strict78 and cold codec"]
fn actual_map504_fresh_r1_volty_fractional_open0_drop0_cold_both_aspects() -> io::Result<()> {
    for wide in [false, true] {
        source_case(Route::Volty, wide)?;
    }
    Ok(())
}

#[test]
#[ignore = "requires actual USA source + LYCORIS_APP_TEST_OUTPUT; explicit Select flags, Preview Commands pad, Strict78 and cold codec"]
fn actual_map504_fresh_r1_commands_fractional_open0_close0_cold_both_aspects() -> io::Result<()> {
    for wide in [false, true] {
        source_case(Route::Commands, wide)?;
    }
    Ok(())
}
