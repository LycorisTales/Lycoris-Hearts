//! The after-scene step runs, in one frame: the window list, the talk's
//! process, the bust-ups' process and the text output for the message slots,
//! whose callbacks are the talk commands. So what a talk command sends a
//! window or a bust-up in frame N is first acted on by that owner in frame
//! N+1, while the frame-N draw already sees the message.
use super::*;
use crate::message::{AttachMode, SpeakerEntry, TalkRmfRequest};

struct Assets;
impl EventAssets for Assets {}

fn speaker(character: u16) -> SpeakerEntry {
    SpeakerEntry {
        character,
        variant: 0,
    }
}

/// A talk whose one speaker is `character`, running `commands` right after
/// its first sentence record, then one glyph and `tail`.
fn talking_world(character: u16, commands: &[u8], tail: &[u8]) -> io::Result<World> {
    let policy = PlaybackPolicy {
        message_auto_advance: false,
        ..PlaybackPolicy::default()
    };
    let mut world = World::new(GameBuild::Usa, policy);
    let [low, high] = character.to_le_bytes();
    let mut packet = vec![1, 0, 0, 0, 1, 0, 0, 0, low, high, 0, 0];
    packet.extend_from_slice(&[0x0f, 0x25, 0, 0, 1, 0]); // _CbSentence
    packet.extend_from_slice(commands);
    packet.extend_from_slice(&[0x60, 0]); // one glyph
    packet.extend_from_slice(tail);
    packet.extend_from_slice(&[0, 0]); // _CbEnd
    let request = TalkRmfRequest {
        attach_mode: AttachMode::ScriptMessages,
        character: speaker(1),
        explicit_character: false,
        speaker_default: speaker(1),
        packet: 0,
        raise_obi: false,
        argument5: false,
    };
    assert!(world.talk.start(&request, packet.into(), 0, 1)?);
    Ok(world)
}

/// The name-window command (dispatch 0x1E): speaker 1, source 1, window 6, y 96.
const NAME_COMMAND: [u8; 10] = [0x0e, 0x4e, 1, 0, 1, 0, 0x60, 0, 0, 0];
/// The timed wait, for ever (0xFFFF).
const WAIT_FOR_EVER: [u8; 6] = [0x0f, 0x20, 0xff, 0xff, 0, 0];

/// Runs the message phase until `seen` holds; answers the frame count.
fn run_until(
    world: &mut World,
    random: &mut crate::rng::EngineRandom,
    mut seen: impl FnMut(&World) -> bool,
) -> io::Result<usize> {
    for run in 1..=200 {
        world.run_message(&mut Assets, 1.0, random)?;
        if seen(world) {
            return Ok(run);
        }
    }
    Err(io::Error::other("the effect never showed"))
}

fn live_plate(world: &World) -> Option<crate::message::window::NamePlateSnapshot> {
    let disp = world.talk.snapshot.windows.name_disp?;
    disp.plates[(disp.record & 1) as usize]
}

/// The name-window callback sends window 6 START, the parameter and OPEN
/// during text output: showing leaves the plate at wipe 0, and the window's
/// first process (wipe +1) is the next frame's window list.
#[test]
fn talk_name_plate_opens_on_the_command_run_and_first_wipes_on_the_next() -> io::Result<()> {
    use crate::message::window::name_disp::state;
    let mut world = talking_world(3, &NAME_COMMAND, &WAIT_FOR_EVER)?;
    let mut random = crate::rng::EngineRandom::from_seed(17);
    run_until(&mut world, &mut random, |world| live_plate(world).is_some())?;
    let plate = live_plate(&world).expect("published on the command's Run");
    assert_eq!(plate.state, state::APPEAR);
    assert_eq!(plate.width, 0, "no window Run after the command this frame");
    world.run_message(&mut Assets, 1.0, &mut random)?;
    let plate = live_plate(&world).expect("still shown");
    assert_eq!(plate.width, 21, "the first Process: 21.333 texels per unit");
    Ok(())
}

/// The end callback sends window 6 0x0C (hide, then disappear: state 4, a
/// delay of 4 process calls). The calls run in the window list of frames
/// N+1..N+4; the fourth arms the 3-unit exit ramp and steps it.
#[test]
fn talk_end_hides_the_name_plate_and_its_ramp_moves_on_the_fourth_run_after() -> io::Result<()> {
    use crate::message::window::name_disp::state;
    let wait_sixty = [0x0f, 0x20, 60, 0, 0, 0];
    let mut world = talking_world(3, &NAME_COMMAND, &wait_sixty)?;
    let mut random = crate::rng::EngineRandom::from_seed(17);
    run_until(&mut world, &mut random, |world| {
        live_plate(world).is_some_and(|plate| plate.state == state::DISAPPEAR)
    })?;
    let hidden = live_plate(&world).expect("the plate is leaving");
    for run in 1..=3 {
        world.run_message(&mut Assets, 1.0, &mut random)?;
        let plate = live_plate(&world).expect("still leaving");
        assert_eq!(
            (plate.plate_alpha, plate.text_alpha),
            (hidden.plate_alpha, hidden.text_alpha),
            "process call {run} only counts the delay down"
        );
    }
    world.run_message(&mut Assets, 1.0, &mut random)?;
    let plate = live_plate(&world).expect("the exit ramp runs");
    assert_ne!(plate.text_alpha, hidden.text_alpha);
    Ok(())
}

/// Bust-up visibility mode 2 creates the bust-up during text output. Its init
/// leaves erase count 2; the bust-ups' process counts it in frames N+1 and
/// N+2, and the clone is rendered from the call that reaches 0.
#[test]
fn talk_bustup_create_renders_two_runs_after_the_command() -> io::Result<()> {
    use crate::message::bustup::{FLAG_ERASE_MASK, FLAG_VISIBLE};
    let create = [0x0e, 0x21, 1, 0, 2, 0];
    let mut world = talking_world(7, &create, &WAIT_FOR_EVER)?;
    world.actors.create(7, 0, None, 0)?;
    let id = world.actors.find(7, 0).unwrap();
    world.actors.get_mut(id).unwrap().data_attached = true;
    let mut random = crate::rng::EngineRandom::from_seed(17);
    let flags = |world: &World| {
        world
            .talk
            .snapshot
            .bustup
            .search(speaker(7))
            .map(|slot| slot.flags)
    };
    run_until(&mut world, &mut random, |world| flags(world).is_some())?;
    let mut counts = Vec::new();
    for run in 0..3 {
        if run > 0 {
            world.run_message(&mut Assets, 1.0, &mut random)?;
        }
        let word = flags(&world).expect("the bust-up stays");
        assert_ne!(word & FLAG_VISIBLE, 0);
        counts.push((word & FLAG_ERASE_MASK) >> 1);
    }
    assert_eq!(counts, [2, 1, 0]);
    Ok(())
}

/// Bust-up visibility mode 0 releases the bust-up and starts its erase
/// (count, 5.0) during text output: a count of 0 starts the fade at once, and
/// the bust-ups' process first advances it in frame N+1.
#[test]
fn talk_bustup_release_starts_its_fade_on_the_command_run_and_steps_it_next() -> io::Result<()> {
    let release = [0x0e, 0x21, 1, 0, 0, 0];
    let mut world = talking_world(7, &release, &WAIT_FOR_EVER)?;
    world.actors.create(7, 0, None, 0)?;
    let id = world.actors.find(7, 0).unwrap();
    world.actors.get_mut(id).unwrap().data_attached = true;
    let clone = world.attach_bustup_clone(speaker(7), 0, 0, None).unwrap();
    assert!(
        world
            .messages
            .bustup
            .create(0, speaker(7), 0, 0, Some(clone))
    );
    let mut random = crate::rng::EngineRandom::from_seed(17);
    let fade = |world: &World| {
        world
            .talk
            .snapshot
            .bustup
            .search(speaker(7))
            .filter(|slot| slot.fading)
            .map(|slot| slot.fade_clock)
    };
    run_until(&mut world, &mut random, |world| fade(world).is_some())?;
    assert_eq!(fade(&world), Some(0.0), "no Process after the release");
    world.run_message(&mut Assets, 1.0, &mut random)?;
    assert_eq!(fade(&world), Some(1.0));
    Ok(())
}

/// The window a talk command starts (window 6, START) is in the list, and
/// published, from the command's own frame; its first run is the next frame's
/// window list, so its plate's wipe is still 0.
#[test]
fn a_window_the_talk_starts_is_listed_at_once_and_runs_from_the_next_run() -> io::Result<()> {
    let mut world = talking_world(3, &NAME_COMMAND, &WAIT_FOR_EVER)?;
    let mut random = crate::rng::EngineRandom::from_seed(17);
    let wipe = |world: &World| {
        world
            .messages
            .windows
            .get(6)
            .and_then(|process| match &process.state {
                crate::message::window::WindowProcessState::NameDisp(window) => {
                    Some(window.plates[(window.record & 1) as usize].wipe())
                }
                _ => None,
            })
    };
    run_until(&mut world, &mut random, |world| wipe(world).is_some())?;
    assert!(world.talk.snapshot.windows.open.contains(&6));
    assert!(world.messages.open_windows.contains(&6));
    assert_eq!(wipe(&world), Some(0.0));
    world.run_message(&mut Assets, 1.0, &mut random)?;
    assert_eq!(wipe(&world), Some(1.0));
    Ok(())
}

#[test]
fn releasing_a_bound_speaker_closes_dialogue_but_a_different_variant_does_not() -> io::Result<()> {
    let mut world = talking_world(7, &[], &WAIT_FOR_EVER)?;
    let mut interpreter = crate::interpreter::Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(1),
    );
    for variant in [0, 1] {
        world.actors.create(7, variant, None, 0)?;
        let id = world.actors.find(7, variant).unwrap();
        world.actors.get_mut(id).unwrap().data_attached = true;
    }
    world.talk.runtime.config.suppress_obi = true;
    world.calc_cam_side();
    for variant in [1, 0] {
        let id = world.actors.find(7, variant).unwrap();
        world.remove_actor_with_scripts(&mut Assets, Some(&mut interpreter), id)?;
        assert_eq!(world.talk.runtime.window_open(), variant != 0);
        assert_eq!(world.messages.obi.running, variant == 0);
    }
    Ok(())
}

#[test]
fn name_packets_share_cells_and_live_until_their_own_clear() -> io::Result<()> {
    use crate::message::{MessageAsset, MessageEvent, NameWindow, window::Overlay};
    let mut world = talking_world(3, &[], &WAIT_FOR_EVER)?;
    let mut asset = MessageAsset::packet_only(Arc::from([]));
    let bytes: Arc<[u8]> = Arc::from([3, 0, 0, 0, 0, 0, 0, 0, 0x70, 0, 0x71, 0, 0x70, 0, 0, 0]);
    asset.simple_packets = Arc::new([(7, bytes.clone())].into_iter().collect());
    world.talk.message_asset = Some(asset);
    world
        .messages
        .windows
        .set_overlay_running(Overlay::Field, true);
    world.messages.windows.set_session(&[], 0, 12);
    let name = NameWindow {
        mode: 2,
        window: 6,
        y: 96,
        message: 7,
        speaker: Some(0),
        name: None,
        flipped: false,
    };
    world.route_message_event(&MessageEvent::NameWindow(name));
    let snap = world.messages.windows.publish();
    assert_eq!(snap.name_packets[1].as_ref().unwrap().packet, bytes);
    assert_eq!(world.talk.runtime.text_pool.held_cells(), 2);
    let before = world.talk.runtime.text_pool.live_slots();
    world.route_message_event(&MessageEvent::NameWindow(NameWindow {
        mode: 10,
        window: 5,
        ..name
    }));
    assert_eq!(world.talk.runtime.text_pool.live_slots(), before + 1);
    assert_eq!(world.talk.runtime.text_pool.held_cells(), 2);
    assert_eq!(
        (world.talk.runtime.text_pool.cell(0).unwrap() >> 24) & 0xffff,
        0x0c0e
    );
    world.messages.windows.set_session(&[], 0, 13);
    world.messages.windows.run(1, 1.0, None, None);
    world.apply_window_text(None);
    assert_eq!(world.talk.runtime.text_pool.live_slots(), before);
    assert_eq!(world.talk.runtime.text_pool.held_cells(), 2);
    assert!(world.messages.windows.publish().name_packets[2].is_none());
    world.talk.message_asset = None;
    world.route_message_event(&MessageEvent::NameWindow(NameWindow { mode: 1, ..name }));
    let mut restored = world.clone();
    for tick in 2..=4 {
        restored.messages.windows.run(tick, 1.0, None, None);
        restored.apply_window_text(None);
        assert!(restored.messages.windows.publish().name_packets[1].is_some());
    }
    for tick in 5..=12 {
        restored.messages.windows.run(tick, 1.0, None, None);
        restored.apply_window_text(None);
    }
    assert!(restored.messages.windows.publish().name_packets[1].is_none());
    assert_eq!(restored.talk.runtime.text_pool.held_cells(), 0);
    Ok(())
}
