//! Original USA event500/5 reached through the native debug menu from the
//! executed R2 title seed. No event cursor, person schedule, or reward window
//! is installed by the fixture.
#[cfg(feature = "step2-debug")]
mod native_debug {
    use lycoris_core::GameBuild;
    use lycoris_engine::{
        debug_menu::DebugMenuItem,
        flags::EventFlags,
        message::window::WindowProcessState,
        pad::{CROSS, DOWN, InputContext, Ps2PadState, R1, R2, RIGHT, SELECT, UP},
        rng::EngineRandom,
        session::{
            DiscoveryLimits, EventEntry, LAYOUT_VERSION, PlaybackSession, PreparedEvent,
            PreparedIdentity, SessionOptions,
        },
        world::EventAssets,
    };
    use lycoris_session_assets::SourceAssets;
    use std::{io, path::Path};

    fn r2_field() -> io::Result<PlaybackSession> {
        let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
        let (mut assets, build, revision) = SourceAssets::open(Path::new(&path))?;
        assert_eq!(build, GameBuild::Usa);
        let (seed, report) = assets.session_initializer_assets()?.debug_r2_executed()?;
        assert!(
            report.finished,
            "original title R2 initializer must complete"
        );
        let map = seed.ready().unwrap().entry.active_map.unwrap();
        assert_eq!(map, 994);
        assets.prepare_map_for_script(map, || false)?;
        let payload = assets
            .map_script(map, 0)?
            .ok_or_else(|| io::Error::other("USA debug-room initializer absent"))?;
        let mut prepared = PreparedEvent::discover_with_files(
            PreparedIdentity {
                source_revision: revision,
                build,
                semantic_version: env!("CARGO_PKG_VERSION"),
                layout_version: LAYOUT_VERSION,
            },
            EventEntry {
                file: map as i32,
                script: 0,
                mode: 3,
                schedule_percent: 0.0,
            },
            payload,
            DiscoveryLimits::default(),
            |entry| match (entry.map, entry.mode) {
                (nested, 3) => assets.map_script(nested.unwrap_or(map), entry.script),
                (_, 1) => assets.event_script(entry.file.unwrap_or(map as i32), entry.script),
                _ => Ok(None),
            },
        )?;
        prepared.add_map_dependency(map);
        assets.prewarm(&prepared.dependencies, || false)?;
        let mut options = SessionOptions::new(
            EventFlags::from_words([0; 256]),
            EngineRandom::from_seed(17),
        );
        options.checkpoints.interval = 30;
        // The user's normal playtest launch explicitly selects Preview.
        // Schedule-list loading bit10 remains a separately declared limit.
        options.policy.accuracy = lycoris_engine::accuracy::AccuracyPolicy::Preview;
        options.policy.message_auto_advance = true;
        options.policy.window_auto_confirm = None;
        PlaybackSession::start_field(prepared, Box::new(assets), options, &seed)
    }

    fn run_pad(
        session: &mut PlaybackSession,
        pad: &mut Ps2PadState,
        buttons: u16,
    ) -> io::Result<()> {
        // CPU fixtures acknowledge the published dissolve capture at the
        // same recorded boundary used by the application's presenter.
        if let Some(frame) = session
            .world()
            .dissolve_frame
            .filter(|frame| frame.capture_pending)
        {
            session.set_dissolve_capture_ready(frame.id);
        }
        pad.sample(true, buttons, [128; 4], [0; 12]);
        session.set_pad_state(*pad);
        session.run()?;
        assert!(
            session.accuracy_stop().is_none(),
            "reward source route stopped at tick {}: {:?}",
            session.tick().0,
            session.accuracy_stop()
        );
        Ok(())
    }

    fn press(session: &mut PlaybackSession, pad: &mut Ps2PadState, buttons: u16) -> io::Result<()> {
        run_pad(session, pad, buttons)?;
        run_pad(session, pad, 0)
    }

    fn selected_number(session: &PlaybackSession, expected: DebugMenuItem) -> i32 {
        let page = session
            .world()
            .debug_menu_frame()
            .and_then(|frame| frame.page)
            .unwrap_or_else(|| panic!("native debug page absent: {}", route_state(session)));
        let row = &page.rows[usize::from(page.row)];
        assert_eq!(row.item, expected);
        row.value.parse().unwrap()
    }

    fn open_debug(session: &mut PlaybackSession, pad: &mut Ps2PadState) -> io::Result<()> {
        // InputContext can already say Overworld during field startup while
        // native pause admission still refuses SELECT. Wait using real inputs.
        for _ in 0..100 {
            press(session, pad, SELECT)?;
            if session
                .world()
                .debug_menu_frame()
                .is_some_and(|frame| frame.page.is_some())
            {
                return Ok(());
            }
            for _ in 0..10 {
                run_pad(session, pad, 0)?;
            }
        }
        Err(io::Error::other(format!(
            "R2 field never admitted native debug SELECT: {}",
            route_state(session)
        )))
    }

    fn choose_number(
        session: &mut PlaybackSession,
        pad: &mut Ps2PadState,
        item: DebugMenuItem,
        target: i32,
    ) -> io::Result<()> {
        press(session, pad, CROSS)?;
        for _ in 0..100 {
            let current = selected_number(session, item);
            if current == target {
                press(session, pad, CROSS)?;
                return Ok(());
            }
            let difference = target - current;
            let amount = difference.unsigned_abs();
            let modifier = if amount >= 100 {
                R2
            } else if amount >= 10 {
                R1
            } else {
                0
            };
            press(
                session,
                pad,
                if difference > 0 { UP } else { DOWN } | modifier,
            )?;
        }
        Err(io::Error::other("native debug numeric selection failed"))
    }

    fn item_quantity(session: &PlaybackSession, item: u32) -> u32 {
        let seed = session.world().session_seed.as_ref().unwrap();
        seed.state
            .people
            .get(u32::from(seed.state.config.current_character()))
            .unwrap()
            .inventory
            .entries()
            .filter(|row| u32::from(row.item()) == item)
            .map(|row| u32::from(row.quantity()))
            .sum()
    }

    fn route_state(session: &PlaybackSession) -> String {
        let world = session.world();
        let slots: Vec<_> = session
            .interpreter()
            .slots()
            .iter()
            .filter(|slot| slot.live())
            .map(|slot| (slot.mode(), slot.script_number, slot.cursor.0))
            .collect();
        let windows: Vec<_> = world
            .messages
            .windows
            .processes()
            .iter()
            .map(|window| (window.id, window.result()))
            .collect();
        let person96 = world.persons.get(96).map(|p| {
            (
                p.list,
                p.map,
                p.phase,
                p.flags,
                p.action_script,
                p.schedule.as_ref().and_then(|s| s.cursor.0),
            )
        });
        format!(
            "tick={} map={:?} control_lock={} windows={windows:?} live={slots:?} person96={person96:?}",
            session.tick().0,
            world.map.displayed,
            session.interpreter().flags.get(0)
        )
    }

    #[test]
    #[ignore = "requires original USA ISO through LYCORIS_GAME_PATH and step2-debug"]
    fn usa_debug_event500_5_completes_both_rewards_and_recovers_field_control() -> io::Result<()> {
        let mut session = r2_field()?;
        let mut pad = Ps2PadState::default();
        for _ in 0..1000 {
            run_pad(&mut session, &mut pad, 0)?;
            if session.world().input_context() == InputContext::Overworld
                && !session.interpreter().flags.get(0)
            {
                break;
            }
        }
        assert_eq!(session.world().map.displayed, Some(994));
        assert!(
            !session.interpreter().flags.get(0),
            "{}",
            route_state(&session)
        );
        let before = [item_quantity(&session, 339), item_quantity(&session, 8)];

        // SELECT, page2, Load Script500, then Execute Script5. Every command
        // reaches the ordinary recorded pad boundary and native menu owner.
        open_debug(&mut session, &mut pad)?;
        press(&mut session, &mut pad, RIGHT)?;
        press(&mut session, &mut pad, DOWN)?;
        choose_number(&mut session, &mut pad, DebugMenuItem::LoadScript, 500)?;
        press(&mut session, &mut pad, DOWN)?;
        choose_number(&mut session, &mut pad, DebugMenuItem::ExecuteScript, 5)?;
        assert_eq!(session.world().script_files.file(), Some(500));
        assert!(session.interpreter().script_running(1, 5));

        let mut shown = Vec::new();
        let mut active_boundaries = Vec::new();
        let mut last_status = None;
        for _ in 0..12000 {
            let reward = session
                .world()
                .messages
                .windows
                .processes()
                .iter()
                .find_map(|p| {
                    if p.id != 24 {
                        return None;
                    }
                    let WindowProcessState::CampStyle(window) = &p.state else {
                        return None;
                    };
                    window
                        .card
                        .filter(|card| card.working && card.clock() >= 20.0)
                        .map(|_| window.item)
                });
            let confirm = reward.is_some() || session.world().messages.windows.processes().iter().any(|p| {
                matches!(&p.state, WindowProcessState::MessageBox(window) if window.accepting_input())
            });
            if let Some(item) = reward {
                if !shown.contains(&item) {
                    shown.push(item);
                    active_boundaries.push((session.tick(), session.last_digest().to_owned()));
                    eprintln!("REWARD_SOURCE card={item} {}", route_state(&session));
                }
            }
            let buttons = if confirm && pad.held == 0 { CROSS } else { 0 };
            run_pad(&mut session, &mut pad, buttons)?;
            let status = (
                session.interpreter().script_running(1, 5),
                item_quantity(&session, 339),
                item_quantity(&session, 8),
                session
                    .world()
                    .messages
                    .windows
                    .processes()
                    .iter()
                    .any(|p| p.id == 24),
            );
            if last_status != Some(status) {
                eprintln!("REWARD_SOURCE state={status:?} {}", route_state(&session));
                last_status = Some(status);
            }
            if shown.len() == 2
                && !session.interpreter().script_running(1, 5)
                && !session.interpreter().script_running(1, 18)
                && !session.interpreter().flags.get(0)
                && session.world().input_context() == InputContext::Overworld
            {
                break;
            }
        }
        assert_eq!(shown, [339, 8], "{}", route_state(&session));
        assert_eq!(item_quantity(&session, 339), before[0] + 1);
        assert_eq!(item_quantity(&session, 8), before[1] + 1);
        assert!(
            !session.interpreter().script_running(1, 5),
            "both granted rewards must finish the original source script: {}",
            route_state(&session)
        );
        assert!(
            !session.interpreter().script_running(1, 18),
            "the authored reward follow-up must finish: {}",
            route_state(&session)
        );
        assert!(
            !session
                .world()
                .messages
                .windows
                .processes()
                .iter()
                .any(|p| p.id == 24),
            "{}",
            route_state(&session)
        );
        assert!(
            !session.interpreter().flags.get(0),
            "{}",
            route_state(&session)
        );
        assert_eq!(session.world().input_context(), InputContext::Overworld);
        let end = session.tick();
        let digest = session.last_digest().to_owned();
        for (tick, expected) in active_boundaries {
            assert_eq!(session.seek(tick, |_| false)?.digest, expected);
            assert_eq!(session.seek(end, |_| false)?.digest, digest);
            assert_eq!(item_quantity(&session, 339), before[0] + 1);
            assert_eq!(item_quantity(&session, 8), before[1] + 1);
        }
        eprintln!("REWARD_SOURCE completed at {} digest={digest}", end.0);
        Ok(())
    }
}
