//! Focused real-source footstep trace over Jack's house exit and map-740 stairs.
use super::playback::{DEFAULT_WORLD_CLOCK_TICKS, PlayRequest, start_session};
use lycoris_engine::{game_state::SeedSource, pad::Ps2PadState, world::AudioRequestKind};
use std::{io, path::PathBuf};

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
    })
}
fn encode(v: f32) -> u8 {
    if v.abs() < 0.5 {
        128
    } else {
        (128.0 + v.signum() * (32.0 + v.abs()))
            .round()
            .clamp(0.0, 255.0) as u8
    }
}

#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn jack_stair_route_keeps_publishing_surface_footsteps() -> io::Result<()> {
    const HOUSE: [[f32; 2]; 6] = [
        [-168., 208.],
        [-144., 144.],
        [-64., 88.],
        [20., 88.],
        [96., 16.],
        [100., 8.],
    ];
    const STREET: [[f32; 2]; 8] = [
        [-3347.36, -803.36],
        [-3360.82, -878.20],
        [-3340., -900.],
        [-3340., -980.],
        [-3310., -1030.],
        [-3342.20, -1191.20],
        [-3271.30, -1394.10],
        [-3171.10, -1386.],
    ];
    const RETURN: [[f32; 2]; 7] = [
        [-3271.30, -1394.10],
        [-3342.20, -1191.20],
        [-3310., -1030.],
        [-3340., -980.],
        [-3340., -900.],
        [-3360.82, -878.20],
        [-3347.36, -803.36],
    ];
    let (mut session, _) = start_session(&request()?, || false)?;
    let mut pad = Ps2PadState::default();
    let (mut hw, mut sw, mut rw) = (0usize, 0usize, 0usize);
    let mut arrived = None;
    let mut returning = false;
    let mut turn_tick = None;
    let mut footsteps = Vec::new();
    let mut observed = Vec::new();
    for tick in 0usize..3200 {
        let map = session.world().map.displayed;
        if map == Some(740) && arrived.is_none() {
            arrived = Some(tick);
        }
        let actor_id = session.world().actors.find_any_variant(1);
        let snapshot = actor_id
            .and_then(|id| session.world().actors.get(id))
            .map(|a| {
                (
                    a.placement.position,
                    a.floor.land_normal,
                    a.ground_airborne_mask,
                )
            });
        let mut sticks = [128; 4];
        if let Some((pos, _, _)) = snapshot {
            let ready = session.world().field_transition.is_none()
                && match arrived {
                    Some(a) => map == Some(740) && tick >= a + 180,
                    None => map == Some(754) && tick >= 180,
                };
            if ready {
                let (wps, wi, tol) = if returning {
                    (&RETURN[..], &mut rw, 8.)
                } else if arrived.is_some() {
                    (&STREET[..], &mut sw, 8.)
                } else {
                    (&HOUSE[..], &mut hw, 4.)
                };
                if *wi < wps.len() {
                    let mut goal = wps[*wi];
                    if (pos.x - goal[0]).hypot(pos.z - goal[1]) <= tol {
                        *wi += 1;
                        if *wi < wps.len() {
                            goal = wps[*wi];
                        }
                    }
                    if *wi < wps.len() {
                        let c = session.world().camera;
                        let base = lycoris_engine::field_control::camera_base_yaw(
                            c.target.x - c.position.x,
                            c.target.z - c.position.z,
                        );
                        let angle = (goal[0] - pos.x).atan2(goal[1] - pos.z) - base
                            + std::f32::consts::FRAC_PI_2;
                        sticks[0] = encode(24. * angle.cos());
                        sticks[1] = encode(24. * angle.sin());
                    }
                }
            }
        }
        pad.sample(true, 0, sticks, [0; 12]);
        session.set_pad_state(pad);
        let outcome = session.run()?;
        let ids = outcome
            .audio
            .requests
            .iter()
            .filter_map(|r| match r.kind {
                AudioRequestKind::SePlay { bank: 8, id, .. } if id < 180 => Some(id),
                _ => None,
            })
            .collect::<Vec<_>>();
        if map == Some(740) {
            if let Some((pos, payload, mask)) = snapshot {
                if !ids.is_empty() || tick % 15 == 0 {
                    observed.push((tick, pos, payload, mask, ids.clone()));
                }
            }
        }
        footsteps.extend(ids.into_iter().map(|id| (tick, id)));
        if !returning && sw >= STREET.len() {
            returning = true;
            turn_tick = Some(tick);
        }
        if returning && rw >= RETURN.len() {
            break;
        }
    }
    eprintln!(
        "STAIR_FOOTSTEP_TRACE arrived={arrived:?} waypoint={sw} return_waypoint={rw} turn_tick={turn_tick:?} footsteps={footsteps:?} observed={observed:?}"
    );
    assert!(
        arrived.is_some() && sw >= STREET.len() && rw >= RETURN.len(),
        "stair route did not complete both directions"
    );
    assert!(
        observed
            .iter()
            .any(|(_, _, payload, _, _)| payload & 0x0f != 0),
        "stair floor never published a native surface"
    );
    assert!(
        observed
            .iter()
            .any(|(tick, _, _, _, ids)| *tick > 930 && !ids.is_empty()),
        "footsteps stopped after entering the long stair descent"
    );
    assert!(
        observed.iter().any(|(tick, position, _, _, ids)| {
            *tick > 1215 && position.y < -230.0 && !ids.is_empty()
        }),
        "footsteps did not recover on the lower flat landing"
    );
    let turn_tick = turn_tick.ok_or_else(|| io::Error::other("stair route never turned uphill"))?;
    assert!(
        observed.iter().any(|(tick, position, _, _, ids)| {
            *tick > turn_tick && position.y > -220.0 && !ids.is_empty()
        }),
        "uphill stair traversal produced no footsteps"
    );
    Ok(())
}
