use super::name_disp::state;
use super::*;

fn roster_param(character: u16, mirror: bool) -> NameDispParam {
    NameDispParam {
        character,
        mirror,
        x: i16::MIN,
        y: 96,
        name: Some([0x006C; 16]),
        ..NameDispParam::default()
    }
}

/// `(width, corner alphas, text alpha, shadow alpha, state)` of one record.
type Row = (u16, [u8; 2], u8, u8, i32);

fn row(window: &NameDispWindow, record: usize) -> Row {
    let plate = window.plates[record];
    (
        plate.width,
        plate.plate_alpha,
        plate.text_alpha,
        plate.shadow_alpha,
        plate.state,
    )
}

fn shown_window(param: NameDispParam) -> NameDispWindow {
    let mut window = NameDispWindow::default();
    window.set_parameter(param);
    window.show();
    for _ in 0..32 {
        assert!(!window.run(1.0));
    }
    assert_eq!(window.plates[window.record as usize].state, state::SHOWN);
    window
}

/// USA Show 2F44A0 -> Disp 2F64D0 -> Appear 2F54D0, then Process 2F4A70 at
/// gfSyncCount 1: the sprite widens by 0x41AAAAAB a unit to 256 in 12 Runs
/// while the corner alphas climb to 0x78 and 0x78 - 8 * 12; the text ramp
/// starts at -8 and ends at 24, so the glyphs stay clear for 8 Runs and
/// reach 128 on the 32nd, which is the Run the state word becomes 3.
#[test]
fn name_plate_appear_wipes_in_twelve_runs_and_text_settles_on_the_thirty_second() {
    let mut window = NameDispWindow::default();
    window.set_parameter(roster_param(3, false));
    window.show();
    assert_eq!(window.record, 1, "the first Show draws on the other record");
    let plate = window.plates[1];
    assert_eq!((plate.state, plate.x, plate.y), (state::APPEAR, -300, 96));
    assert!(plate.shown);
    assert_eq!(row(&window, 1), (0, [0, 0], 0, 0, state::APPEAR));
    assert_eq!(window.result(), 1);

    let mut seen = Vec::new();
    for _ in 0..32 {
        assert!(!window.run(1.0));
        seen.push(row(&window, 1));
    }
    assert_eq!(seen[0], (21, [10, 9], 0, 0, state::APPEAR));
    assert_eq!(seen[5], (128, [60, 36], 0, 0, state::APPEAR));
    assert_eq!(seen[7], (170, [80, 37], 0, 0, state::APPEAR));
    assert_eq!(seen[8], (192, [90, 36], 5, 2, state::APPEAR));
    assert_eq!(seen[11], (256, [120, 24], 21, 8, state::APPEAR));
    assert_eq!(seen[12], (256, [120, 24], 26, 10, state::APPEAR));
    assert_eq!(seen[19], (256, [120, 24], 64, 25, state::APPEAR));
    assert_eq!(seen[30], (256, [120, 24], 122, 48, state::APPEAR));
    assert_eq!(seen[31], (256, [120, 24], 128, 51, state::SHOWN));
    assert_eq!(window.plates[1].wipe(), 12.0);
    assert!(!window.finished);
    assert_eq!(window.result(), 2);

    // A hold of zero (the talk's) never leaves by itself.
    for _ in 0..600 {
        assert!(!window.run(1.0));
    }
    assert_eq!(row(&window, 1), (256, [120, 24], 128, 51, state::SHOWN));
}

/// USA Init 2F61E8: the mirrored plate hangs from x 300 with base alpha 0x18
/// and slope +8, so the gradient runs the other way.
#[test]
fn name_plate_mirrored_side_reverses_the_gradient() {
    let mut window = NameDispWindow::default();
    window.set_parameter(roster_param(3, true));
    window.show();
    let plate = window.plates[1];
    assert_eq!((plate.x, plate.mirror), (300, true));
    let mut seen = Vec::new();
    for _ in 0..12 {
        window.run(1.0);
        seen.push(row(&window, 1));
    }
    assert_eq!(seen[0], (21, [2, 2], 0, 0, state::APPEAR));
    assert_eq!(seen[5], (128, [12, 36], 0, 0, state::APPEAR));
    assert_eq!(seen[11], (256, [24, 120], 21, 8, state::APPEAR));
}

/// USA Hide 2F4470 -> Disappear 2F54A0 (`+0x198 = 4`): three Process calls
/// do nothing, the fourth arms the exit ramps at `+0x1A0` = 3 and takes the
/// first step, the sixth reaches alpha 0 and the seventh Clears the record;
/// Run 2F43C0 answers 1 on that Run and forgets the shown name.
#[test]
fn name_plate_hide_waits_then_fades_in_three_and_closes_on_the_seventh_run() {
    let mut window = shown_window(roster_param(3, false));
    window.hide();
    assert_eq!(window.plates[1].state, state::DISAPPEAR);
    assert_eq!(window.result(), 3);
    let mut seen = Vec::new();
    let mut closed = Vec::new();
    for _ in 0..7 {
        closed.push(window.run(1.0));
        seen.push(row(&window, 1));
    }
    let held: Row = (256, [120, 24], 128, 51, state::DISAPPEAR);
    assert_eq!(seen[..3], [held; 3]);
    assert_eq!(seen[3], (256, [80, 16], 85, 34, state::DISAPPEAR));
    assert_eq!(seen[4], (256, [40, 8], 42, 16, state::DISAPPEAR));
    assert_eq!(seen[5], (256, [0, 0], 0, 0, state::DISAPPEAR));
    assert_eq!(seen[6].4, state::DEAD);
    assert_eq!(closed, [false, false, false, false, false, false, true]);
    assert!(window.finished);
    assert_eq!(window.result(), 0);
    assert_eq!(window.snapshot(), None);
    assert_eq!(window.shown_param.character, 0xFFFF);
    assert_eq!(window.shown_param.simple_packet, 0xFFFF);

    // The same name is new again after the close (2F4428, 2F442C).
    window.show();
    assert_eq!(window.record, 0);
    assert_eq!(window.plates[0].state, state::APPEAR);
    assert!(!window.finished);
}

/// USA Show 2F4510..2F4558: the same name on the same spot leaves the plate
/// alone; another name sends the live record out and draws on the other one,
/// so both are published until the old one Clears.
#[test]
fn name_plate_same_name_holds_and_a_new_name_swaps_records() {
    let mut window = shown_window(roster_param(3, false));
    let before = window;
    window.show();
    assert_eq!(window, before);

    window.set_parameter(roster_param(4, false));
    window.show();
    assert_eq!(window.record, 0);
    assert_eq!(window.plates[0].state, state::APPEAR);
    assert_eq!(window.plates[0].text.character, 4);
    assert_eq!(window.plates[1].state, state::DISAPPEAR);
    let published = window.snapshot().expect("both plates");
    assert_eq!(published.record, 0);
    assert!(published.plates[0].is_some() && published.plates[1].is_some());
    for _ in 0..7 {
        assert!(!window.run(1.0), "the live record is still appearing");
    }
    assert_eq!(window.plates[1].state, state::DEAD);
    let published = window.snapshot().expect("the new plate");
    assert_eq!(published.plates[1], None);
    assert_eq!(published.plates[0].map(|plate| plate.width), Some(149));

    // The same name moved (2F4620..2F4638) is redrawn on the other record.
    let mut moved = roster_param(4, false);
    moved.y = 0xB8;
    window.set_parameter(moved);
    window.show();
    assert_eq!(window.record, 1);
    assert_eq!(window.plates[1].y, 0xB8);
    assert_eq!(window.plates[0].state, state::DISAPPEAR);
}

/// USA Appear 2F5528: a plate called back after its exit ramp started
/// returns whole; the next Process settles both ramps and shows it.
#[test]
fn name_plate_returns_whole_when_shown_again_while_leaving() {
    let mut window = shown_window(roster_param(3, false));
    window.hide();
    for _ in 0..5 {
        window.run(1.0);
    }
    assert_eq!(row(&window, 1), (256, [40, 8], 42, 16, state::DISAPPEAR));
    window.show();
    assert_eq!(window.record, 1);
    assert_eq!(window.plates[1].state, state::APPEAR);
    assert!(!window.run(1.0));
    assert_eq!(row(&window, 1), (256, [120, 24], 128, 51, state::SHOWN));
}

/// USA Command_1b 2CA8FC..2CA928 and Show 2F44B8..2F4508: the script's two
/// words carry x/y and packet/frames, the sentinels take Show's defaults,
/// and Process 2F52B0 counts a non-zero hold down before Disappear.
#[test]
fn name_plate_script_parameter_resolves_sentinels_and_holds_for_its_frames() {
    let script = |words| WindowParam::Name {
        character: 5,
        variant: 0,
        explicit_character: true,
        flag_1: false,
        attach_mode: 0,
        flag_7: false,
        words,
    };
    let mut window = NameDispWindow::default();
    assert!(window.send(
        message::SET_PARAMETER,
        Some(&script([0x8000_8000, 0xFFFF_0007]))
    ));
    assert!(window.send(message::OPEN, None));
    assert_eq!(
        (window.param.x, window.param.y, window.param.frames),
        (-300, 0x5C, 0)
    );
    assert_eq!(window.param.simple_packet, 7);
    assert!(window.param.simple);

    let mut window = NameDispWindow::default();
    window.send(
        message::SET_PARAMETER,
        Some(&script([0x0060_FF00, 0x0002_0007])),
    );
    window.send(message::OPEN, None);
    let plate = window.plates[1];
    assert_eq!((plate.x, plate.y), (-256, 96));
    for _ in 0..33 {
        assert!(!window.run(1.0));
    }
    assert_eq!(window.plates[1].state, state::SHOWN);
    assert!(!window.run(1.0));
    assert_eq!(window.plates[1].state, state::DISAPPEAR);
    let closed: Vec<bool> = (0..7).map(|_| window.run(1.0)).collect();
    assert_eq!(closed, [false, false, false, false, false, false, true]);
}

/// USA SendMessage 2F4780: 3 and 4 are SetShow on the live record, 8 and 9
/// the suspend byte Run tests first, 6 and 10 answer 0; OnGetWindowStatus
/// 2F4280 publishes the shown bit and the suspend byte.
#[test]
fn name_plate_messages_show_hide_and_suspend() {
    let mut window = shown_window(roster_param(3, false));
    assert_eq!(window.window_status(), 1);
    assert!(window.send(message::HIDE, None));
    assert_eq!(window.snapshot(), None);
    assert_eq!(window.window_status(), 0);
    assert!(window.send(message::SHOW, None));
    assert!(window.snapshot().is_some());
    assert!(!window.send(6, None));
    assert!(!window.send(10, None));

    assert!(window.send(message::SUSPEND, None));
    assert_eq!(window.window_status(), 3);
    window.send(message::CLOSE, None);
    for _ in 0..10 {
        assert!(!window.run(1.0));
    }
    assert_eq!(window.plates[1].state, state::DISAPPEAR);
    assert!(window.send(message::RESUME, None));
    let closed: Vec<bool> = (0..7).map(|_| window.run(1.0)).collect();
    assert_eq!(closed, [false, false, false, false, false, false, true]);
}

/// USA _CbNameWindow 2F27C0: the side flag is `slot != 1`, inverted by the
/// Voice Only modes; source 1 names the character, the others a packet of
/// the talk's own file.
#[test]
fn talk_name_parameter_follows_the_bustup_side_and_the_source() {
    use crate::message::{NameWindow, SpeakerEntry};
    let entry = SpeakerEntry {
        character: 3,
        variant: 1,
    };
    let name = NameWindow {
        mode: 1,
        window: 6,
        y: 96,
        message: 9,
        speaker: Some(0),
        name: Some([0x006C; 16]),
        flipped: false,
    };
    let param = NameDispParam::from_talk(&name, entry, Some(1), 2);
    assert!(!param.mirror && !param.simple && !param.anonymous);
    assert_eq!((param.character, param.variant), (3, 1));
    assert_eq!((param.x, param.y, param.frames), (i16::MIN, 96, 0));
    assert!(NameDispParam::from_talk(&name, entry, Some(0), 2).mirror);
    assert!(!NameDispParam::from_talk(&name, entry, None, 2).mirror);
    let flipped = NameWindow {
        flipped: true,
        y: 0xB8,
        ..name
    };
    assert!(NameDispParam::from_talk(&flipped, entry, Some(1), 2).mirror);
    assert!(!NameDispParam::from_talk(&flipped, entry, Some(0), 2).mirror);
    let packet = NameWindow { mode: 6, ..name };
    let param = NameDispParam::from_talk(&packet, entry, None, 2);
    assert!(param.simple && param.anonymous);
    assert_eq!((param.simple_file, param.simple_packet), (2, 9));
    assert_eq!(param.character, 0);
}

/// The manager form of USA _CbNameWindow 2F29A0..2F2A04: START, the
/// parameter and OPEN reach window 6, whose Run then publishes the plate;
/// source 0 sends CLOSE, and a Voice Only command with no bust-up sends
/// nothing.
#[test]
fn talk_name_command_drives_window_6_through_the_manager() {
    use crate::message::window_manager::WindowRuntime;
    use crate::message::{NameWindow, SpeakerEntry};
    let entry = SpeakerEntry {
        character: 3,
        variant: 0,
    };
    let name = NameWindow {
        mode: 1,
        window: 6,
        y: 96,
        message: 0,
        speaker: Some(0),
        name: Some([0x006C; 16]),
        flipped: false,
    };
    let mut manager = WindowRuntime::default();
    assert!(!manager.publish().name_disp_routed);
    assert_eq!(manager.publish().name_disp, None);

    assert!(manager.talk_name_command(1, &name, Some(entry), Some(0), 2));
    manager.run(1, 1.0, None, None);
    let published = manager.publish();
    assert!(published.name_disp_routed);
    let disp = published.name_disp.expect("window 6 plate");
    assert_eq!(disp.record, 1);
    let plate = disp.plates[1].expect("live record");
    assert!(plate.mirror, "bust-up slot 0 is the mirrored side");
    assert_eq!((plate.x, plate.y, plate.width), (300, 96, 21));
    assert_eq!(plate.plate_alpha, [2, 2]);
    assert_eq!(plate.text.character, 3);
    assert_eq!(plate.text.name, Some([0x006C; 16]));

    let flipped = NameWindow {
        flipped: true,
        y: 0xB8,
        ..name
    };
    assert!(!manager.talk_name_command(2, &flipped, Some(entry), None, 2));
    assert_eq!(manager.publish().name_disp, Some(disp));

    let frame_out = NameWindow { mode: 0, ..name };
    assert!(manager.talk_name_command(3, &frame_out, Some(entry), Some(0), 2));
    for tick in 0..6 {
        manager.run(4 + tick, 1.0, None, None);
        assert!(manager.publish().name_disp.is_some());
        assert!(manager.get(6).is_some());
    }
    manager.run(10, 1.0, None, None);
    assert_eq!(manager.publish().name_disp, None);
    assert!(manager.publish().name_disp_routed);
    // Run answered 1 (2F4444), so the list deleted the window that Run
    // (USA CRadiSceneAfter::Run 2C4D10..2C4D44).
    assert!(manager.get(6).is_none());
    assert_eq!(manager.closed, 1);

    // A window 5 request (cmd[4] bit 3) goes to window 5, never window 6;
    // with the field overlay not running it cannot start.
    let field = NameWindow {
        mode: 9,
        window: 5,
        ..name
    };
    let mut other = WindowRuntime::default();
    assert!(other.talk_name_command(1, &field, Some(entry), None, 2));
    assert!(!other.publish().name_disp_routed);
    assert!(other.get(6).is_none());
}
