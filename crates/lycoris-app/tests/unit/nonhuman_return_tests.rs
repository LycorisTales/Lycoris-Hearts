//! Focused actual-source continuation probe for the nonhuman halfway branch.
//!
//! The seed reproduces only the persistent story writes at the end of 750/1.
//! Event 750/2 is then admitted from its authored map-305 field origin so the
//! test covers the retail 305 -> cinematic 174 -> controllable 288 lifecycle.

use super::playback::{DEFAULT_WORLD_CLOCK_TICKS, PlayRequest, start_session};
use lycoris_engine::{
    game_state::{ReturnLocation, SeedSource, SessionSeed},
    pad::{self, Ps2PadState},
    world::EventAssets,
};
use std::{io, path::PathBuf};

const ORIGIN_MAP: u32 = 305;
const ORIGIN_CONTACT_SCRIPT: u32 = 100;

fn request() -> io::Result<PlayRequest> {
    let game_path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH USA source is required"))?;
    Ok(PlayRequest {
        dialogue_mode: Default::default(),
        sound_output: 0,
        accuracy_preview: false,
        game_path,
        file: 990,
        script: 256,
        mode: 3,
        seed: 0,
        fast_seed: Some(0),
        current_character: 1,
        widescreen: false,
        world_clock_start_ticks: DEFAULT_WORLD_CLOCK_TICKS,
        ticks: None,
        witness: None,
        fast_forward: None,
        capture_hold: None,
        window_capture_holds: Vec::new(),
        window_capture_fast_forward_lead: None,
        preload_trigger_map: false,
        starting_map: Some(990),
        session_seed: None,
        field_entry: Some(SeedSource::DebugR2),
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
    })
}

fn authored_exit(game_path: &std::path::Path) -> io::Result<([f32; 4], u32, u16, u16, u8)> {
    let (mut source, build, _) = lycoris_session_assets::SourceAssets::open(game_path)?;
    assert_eq!(build, lycoris_core::GameBuild::Usa);
    source.prepare_map_for_script(ORIGIN_MAP, || false)?;

    let records = source.map_exit_records(ORIGIN_MAP)?;
    let scripted = records
        .iter()
        .copied()
        .filter(|record| record.destination == 0 && record.script == ORIGIN_CONTACT_SCRIPT as u8)
        .collect::<Vec<_>>();
    let [exit] = scripted.as_slice() else {
        return Err(io::Error::other(format!(
            "map305 RBAD expected one destination0/script100 exit, found {scripted:?}"
        )));
    };
    let expected_gate = lycoris_engine::field_transition::ExitCondition {
        id: 1,
        operand: (1u64 << 32) | 1637,
    };
    if exit.exit_id != 2
        || exit.conditions[0] != expected_gate
        || exit.conditions[1..]
            .iter()
            .any(|condition| condition.id != 0)
    {
        return Err(io::Error::other(format!(
            "map305 script100 exit differs from authored exit2/flag1637 gate: {exit:?}"
        )));
    }
    let fallback = records.iter().copied().find(|record| {
        record.exit_id == exit.exit_id
            && record.destination == 288
            && record.entrance == 1
            && record.script == 0
            && record.conditions.iter().all(|condition| condition.id == 0)
    });
    if fallback.is_none() {
        return Err(io::Error::other(format!(
            "map305 RBAD lacks the unconditional exit2 -> map288/entrance1 fallback: {records:?}"
        )));
    }

    let raw_source = lycoris_formats::source::open_source(
        game_path,
        lycoris_formats::source::DEFAULT_READ_LIMIT,
    )?;
    let archive = lycoris_assets::map_archive::PreparedMapArchive::load_in_session(
        raw_source.as_ref(),
        ORIGIN_MAP,
        lycoris_formats::source::DEFAULT_READ_LIMIT as usize,
    )?
    .ok_or_else(|| io::Error::other("map305 archive missing"))?;
    let rlf_bytes = archive
        .decode_attachment(5, 32 * 1024 * 1024)?
        .ok_or_else(|| io::Error::other("map305 RLF attachment missing"))?;
    let landscape = lycoris_formats::rlf::parse(&rlf_bytes, 256, 1_000_000)?;
    let vertex = |index: u16| -> io::Result<[f32; 4]> {
        let bytes = lycoris_formats::reader::Reader::new(landscape.vertices)
            .bytes(usize::from(index) * 16, 16)
            .map_err(io::Error::other)?;
        let reader = lycoris_formats::reader::Reader::new(bytes);
        let mut result = [0.0; 4];
        for (lane, value) in result.iter_mut().enumerate() {
            *value = f32::from_bits(reader.u32(lane * 4).map_err(io::Error::other)?);
        }
        Ok(result)
    };

    for group in &landscape.groups {
        if group.flags & 7 != 0 || group.flags & 0x8000 != 0 {
            continue;
        }
        let state = lycoris_assets::landscape::GroupState::from_authored(group)?;
        for triangle in group.triangles.as_chunks::<12>().0 {
            let reader = lycoris_formats::reader::Reader::new(triangle);
            let payload = reader.u32(8).map_err(io::Error::other)?;
            if ((payload >> 16) & 0xff) as u8 != exit.exit_id {
                continue;
            }
            let points = [
                vertex(reader.u16(0).map_err(io::Error::other)?)?,
                vertex(reader.u16(2).map_err(io::Error::other)?)?,
                vertex(reader.u16(4).map_err(io::Error::other)?)?,
            ];
            let local = |lane| points.iter().map(|point| point[lane]).sum::<f32>() / 3.0;
            let candidate = [
                local(0) + state.origin[0],
                local(1) + state.origin[1],
                local(2) + state.origin[2],
                1.0,
            ];
            let Some(hit) = source
                .ground_height(Some(ORIGIN_MAP), [candidate[0], candidate[1], candidate[2]])?
            else {
                continue;
            };
            if !hit.accepted || ((hit.payload >> 16) & 0xff) as u8 != exit.exit_id {
                continue;
            }
            return Ok((
                [candidate[0], hit.height, candidate[2], 1.0],
                hit.payload,
                group.flags,
                u16::from(group.id),
                exit.exit_id,
            ));
        }
    }
    Err(io::Error::other(format!(
        "map305 RLF has no visible normal triangle for raw RBAD exit {} (not preload {})",
        exit.exit_id,
        exit.exit_id + 100
    )))
}

fn answer_live_prompt(session: &lycoris_engine::session::PlaybackSession, tick: usize) -> u16 {
    if tick % 8 != 0 {
        return 0;
    }
    let windows = session.world().messages.windows.publish();
    if windows.accepting_input
        || session.world().talk.runtime.balloon_accepting_input()
        || session.world().talk.runtime.waits_forever()
    {
        pad::CROSS
    } else {
        0
    }
}

fn run_with_capture_feedback(
    session: &mut lycoris_engine::session::PlaybackSession,
    pad_state: &mut Ps2PadState,
    held: u16,
) -> io::Result<()> {
    let mut pressure = [0; 12];
    pressure[6] = if held & pad::CROSS != 0 { 255 } else { 0 };
    pad_state.sample(true, held, [128; 4], pressure);
    session.set_pad_state(*pad_state);
    session.run()?;
    if let Some(frame) = session
        .world()
        .dissolve_frame
        .filter(|frame| frame.capture_pending)
    {
        session.set_dissolve_capture_ready(frame.id);
    }
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source and the actual 750 event chain"]
fn real_native_nonhuman_return_uses_174_then_returns_288() -> io::Result<()> {
    let mut request = request()?;
    let (contact, contact_payload, contact_group_flags, contact_group_id, exit_id) =
        authored_exit(request.game_path.as_path())?;
    let (seed_session, _) = start_session(&request, || false)?;
    let mut seed = SessionSeed::Ready(Box::new(
        seed_session
            .world()
            .session_seed
            .clone()
            .ok_or_else(|| io::Error::other("missing native DebugR2 seed"))?,
    ));
    let ready = seed
        .ready_mut()
        .ok_or_else(|| io::Error::other("native DebugR2 seed is not ready"))?;

    // 750/1 offsets 13416..13456: this is the branch state which arms map
    // 305 script 100. Keep the test tied to those authored writes.
    ready.state.flags.set(1637, true);
    for flag in [1638, 1639, 1640, 1642] {
        ready.state.flags.set(flag, false);
    }
    ready.state.flags.set(1641, true);
    ready.state.flags.set(8000, false);
    ready.state.flags.set(0, false);
    ready.state.flags.set(99, false);
    let location = ReturnLocation {
        map: ORIGIN_MAP,
        position: [
            contact[0].round() as i32,
            contact[1].round() as i32,
            contact[2].round() as i32,
        ],
    };
    ready.entry.active_map = Some(ORIGIN_MAP);
    ready.entry.return_location = Some(location);
    ready.entry.hero_position = contact.map(f32::to_bits);
    ready.state.config.set_return_location(location);
    ready.state.config.set_hero_position(contact);
    request.session_seed = Some(seed);

    let (mut session, _) = start_session(&request, || false)?;
    let mut pad_state = Ps2PadState::default();
    let mut maps = Vec::new();
    let mut saw_750_2 = false;
    let mut saw_750_3 = false;
    let mut saw_contact_100 = false;
    let mut saw_305 = false;
    let mut saw_174 = false;
    let mut saw_174_camera = false;
    let mut first_174_camera = None;
    let mut moving_174_camera = false;

    for tick in 0usize..18_000 {
        let held = answer_live_prompt(&session, tick);
        run_with_capture_feedback(&mut session, &mut pad_state, held)?;
        let world = session.world();
        saw_305 |= world.map.displayed == Some(305);
        saw_contact_100 |= session
            .interpreter()
            .trace()
            .iter()
            .any(|entry| entry.mode == 3 && entry.script == ORIGIN_CONTACT_SCRIPT);
        if maps.last() != Some(&world.map.displayed) {
            maps.push(world.map.displayed);
            eprintln!(
                "NONHUMAN_RETURN tick={} map={:?} event={:?}",
                session.tick().0,
                world.map.displayed,
                world.event_file
            );
        }

        saw_750_2 |= session
            .interpreter()
            .slots()
            .iter()
            .any(|slot| slot.live() && slot.mode() == 1 && slot.script_number == 2);
        saw_750_3 |= session
            .interpreter()
            .slots()
            .iter()
            .any(|slot| slot.live() && slot.mode() == 1 && slot.script_number == 3);

        if world.map.displayed == Some(174) {
            saw_174 = true;
            if let Some(frame) = world.camera_system.frame {
                saw_174_camera = true;
                let pose = (frame.eye.map(f32::to_bits), frame.target.map(f32::to_bits));
                if let Some(first) = first_174_camera {
                    moving_174_camera |= first != pose;
                } else {
                    first_174_camera = Some(pose);
                }
            }
        }

        let event_live = session
            .interpreter()
            .slots()
            .iter()
            .any(|slot| slot.live() && slot.mode() == 1 && matches!(slot.script_number, 2 | 3));
        if saw_750_3
            && !event_live
            && !session.interpreter().flags.get(0)
            && world.field_transition.is_none()
            && world.map.transition.is_none()
        {
            assert_eq!(world.map.displayed, Some(288), "wrong endpoint: {maps:?}");
            assert!(
                saw_305,
                "source-seeded map305 was never displayed: {maps:?}"
            );
            assert!(
                saw_contact_100,
                "map305's authored contact script100 never ran"
            );
            assert!(saw_750_2, "map-305 origin never admitted 750/2");
            assert!(
                saw_174,
                "750/2 never displayed its authored cinematic map: {maps:?}"
            );
            assert!(saw_174_camera, "map 174 had no render camera frame");
            assert!(moving_174_camera, "map 174 camera frame remained frozen");
            let hero = world
                .actors
                .find_any_variant(1)
                .and_then(|id| world.actors.get(id))
                .ok_or_else(|| io::Error::other("returned field hero absent"))?;
            assert!(
                hero.render.drawn(hero.data_attached),
                "returned field hero invisible"
            );
            eprintln!(
                "NONHUMAN_RETURN_END tick={} maps={maps:?} hero={:?} contact={contact:?} group={contact_group_id}/{contact_group_flags:#06x} payload={contact_payload:#010x} exit={exit_id}:flag1637->script100;fallback->288/entrance1",
                session.tick().0,
                hero.placement.position
            );
            return Ok(());
        }
    }

    let slots = session
        .interpreter()
        .slots()
        .iter()
        .filter(|slot| slot.live())
        .map(|slot| (slot.mode(), slot.script_number, slot.cursor.0))
        .collect::<Vec<_>>();
    Err(io::Error::other(format!(
        "750/2 did not return field control; maps={maps:?} saw_contact100={saw_contact_100} \
         saw_750_2={saw_750_2} saw_750_3={saw_750_3} saw_174={saw_174} slots={slots:?}"
    )))
}
