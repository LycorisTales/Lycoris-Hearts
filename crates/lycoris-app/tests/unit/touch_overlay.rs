use super::*;
use crate::touch_context::MessageTouch;
use lycoris_engine::pad::InputContext;

/// An iPhone in landscape: 852×393 pt at 3×, 59 pt side and 21 pt home-bar
/// insets.
fn phone() -> Screen {
    Screen {
        full: Rect::from_min_size(Pos2::ZERO, vec2(2556.0, 1179.0)),
        safe: Rect::from_min_max(pos2(177.0, 0.0), pos2(2379.0, 1116.0)),
        scale: 3.0,
        mirrored: false,
        size: 1.0,
    }
}

struct Rig {
    overlay: TouchOverlay,
    start: Instant,
}

impl Rig {
    fn new() -> Self {
        let mut overlay = TouchOverlay::default();
        overlay.resize(phone(), 16.0 / 9.0);
        Self {
            overlay,
            start: Instant::now(),
        }
    }

    fn at(&mut self, ms: u64, tick: u64, facts: TouchFacts, input_context: InputContext) {
        self.overlay.update(
            self.start + Duration::from_millis(ms),
            tick,
            Some(facts),
            HostFacts {
                input_context,
                ..HostFacts::default()
            },
            None,
        );
    }

    /// Show `facts` long enough for the context to settle (§7 debounce).
    fn enter(&mut self, ms: u64, tick: u64, facts: TouchFacts, input_context: InputContext) {
        self.at(ms, tick, facts, input_context);
        self.at(ms + 100, tick, facts, input_context);
    }

    fn place(&self, place: Place) -> [f32; 2] {
        let center = self.overlay.circle(place).center;
        [center.x, center.y]
    }

    fn held(&self) -> u16 {
        self.overlay.output().held
    }
}

fn dialogue() -> TouchFacts {
    TouchFacts {
        message: MessageTouch::Open,
        ..TouchFacts::default()
    }
}

#[test]
fn actions_send_their_ps2_bits() {
    for (action, bits) in [
        (Action::Talk, CIRCLE),
        (Action::Kick, CROSS),
        (Action::Clock, L1),
        (Action::Map, R1),
        (Action::Camp, TRIANGLE),
        (Action::Pause, START),
        (Action::Attack, CIRCLE),
        (Action::Guard, CROSS),
        (Action::Volty, SQUARE),
        (Action::VoltyBlast, SQUARE | CROSS),
        (Action::LockOn, R1),
        (Action::ItemsOrders, L1),
        (Action::LinkSlot(0), LEFT),
        (Action::LinkSlot(3), DOWN),
        (Action::Skip, START),
        (Action::CloseCamp, TRIANGLE),
        (Action::More, 0),
    ] {
        assert_eq!(action.bits(), bits, "{action:?}");
    }
}

#[test]
fn the_field_stick_runs_toward_the_finger_from_anywhere_near_it() {
    let mut rig = Rig::new();
    rig.enter(0, 0, TouchFacts::default(), InputContext::Overworld);
    let origin = rig.overlay.screen.stick_origin();
    let radius = rig.overlay.screen.stick_radius();
    // Held off to the right of the ring, not on it: full deflection at once.
    assert!(
        rig.overlay
            .touch(1, Phase::Started, [origin.x + 2.0 * radius, origin.y])
    );
    let sticks = rig.overlay.output().sticks;
    assert!((sticks[0] - 1.0).abs() < 1e-5 && sticks[1].abs() < 1e-5);
    // Half way up: half deflection, Y up-negative.
    rig.overlay
        .touch(1, Phase::Moved, [origin.x, origin.y - 0.5 * radius]);
    let sticks = rig.overlay.output().sticks;
    assert!(sticks[0].abs() < 1e-5 && (sticks[1] + 0.5).abs() < 1e-5);
    assert_eq!(sector([0.3, 0.0]), 0, "inside the D-pad dead zone");
    assert_eq!(sector([0.0, -0.6]), UP);
    assert_eq!(sector([-0.9, 0.2]), LEFT);
}

#[test]
fn a_short_tap_holds_for_the_minimum_press() {
    let mut rig = Rig::new();
    rig.enter(0, 10, TouchFacts::default(), InputContext::Overworld);
    let kick = rig.place(Place::Slot(Slot::C));
    // Past the re-arm of the cluster that came with the context.
    rig.at(600, 10, TouchFacts::default(), InputContext::Overworld);
    assert!(rig.overlay.touch(1, Phase::Started, kick));
    assert_eq!(rig.held(), CROSS);
    rig.overlay.touch(1, Phase::Ended, kick);
    assert_eq!(rig.held(), CROSS, "still held within its two ticks");
    rig.at(610, 11, TouchFacts::default(), InputContext::Overworld);
    assert_eq!(rig.held(), CROSS);
    rig.at(620, 12, TouchFacts::default(), InputContext::Overworld);
    assert_eq!(rig.held(), 0);
}

#[test]
fn dialogue_taps_never_turn_into_talk() {
    let mut rig = Rig::new();
    rig.enter(0, 0, dialogue(), InputContext::DialogueEvents);
    assert_eq!(rig.overlay.shown, TouchContext::Dialogue);
    let talk = rig.place(Place::Slot(Slot::P));
    // A tap anywhere is the advance, where Talk will be included.
    assert!(rig.overlay.touch(1, Phase::Started, talk));
    assert_eq!(rig.held(), CROSS);
    // The window closes into the field while the finger is still down.
    rig.enter(200, 12, TouchFacts::default(), InputContext::Overworld);
    assert_eq!(rig.overlay.shown, TouchContext::Field);
    assert_eq!(rig.held(), CROSS, "hold-over: the finger keeps its advance");
    rig.overlay.touch(1, Phase::Ended, talk);
    // The field cluster takes no press while it fades in.
    rig.at(400, 18, TouchFacts::default(), InputContext::Overworld);
    assert!(rig.overlay.touch(2, Phase::Started, talk));
    assert_eq!(rig.held(), 0, "re-arming");
    rig.overlay.touch(2, Phase::Ended, talk);
    rig.at(800, 40, TouchFacts::default(), InputContext::Overworld);
    assert!(rig.overlay.touch(3, Phase::Started, talk));
    assert_eq!(rig.held(), CIRCLE);
}

#[test]
fn a_choice_takes_no_tap_anywhere() {
    let mut rig = Rig::new();
    let choice = TouchFacts {
        message: MessageTouch::Choice {
            cancel_allowed: false,
        },
        ..TouchFacts::default()
    };
    rig.enter(0, 0, choice, InputContext::DialogueEvents);
    rig.at(600, 30, choice, InputContext::DialogueEvents);
    assert!(!rig.overlay.touch(1, Phase::Started, [1278.0, 400.0]));
    assert_eq!(rig.held(), 0);
    let confirm = rig.place(Place::Slot(Slot::P));
    assert!(rig.overlay.touch(2, Phase::Started, confirm));
    assert_eq!(rig.held(), CROSS);
}

#[test]
fn more_lays_the_full_pad_over_everything() {
    let mut rig = Rig::new();
    rig.enter(0, 0, TouchFacts::default(), InputContext::Overworld);
    let more = rig.place(Place::Top(0));
    assert!(rig.overlay.touch(1, Phase::Started, more));
    rig.overlay.touch(1, Phase::Ended, more);
    assert!(rig.overlay.full_pad);
    rig.at(116, 1, TouchFacts::default(), InputContext::Overworld);
    let select = full_pad(&rig.overlay.screen)
        .into_iter()
        .find(|(control, _)| *control == PadControl::Button(SELECT))
        .map(|(_, circle)| [circle.center.x, circle.center.y])
        .unwrap();
    assert!(rig.overlay.touch(2, Phase::Started, select));
    assert_eq!(rig.held(), SELECT);
    rig.overlay.touch(2, Phase::Ended, select);
    let centre = rig.place(Place::Centre);
    assert!(rig.overlay.touch(3, Phase::Started, centre));
    assert!(!rig.overlay.full_pad);
}

#[test]
fn battle_hides_what_the_battle_refuses() {
    use crate::touch_context::{BattleTouch, VoltyTouch};
    let battle = |mask, volty: Option<VoltyTouch>| TouchFacts {
        battle: Some(BattleTouch {
            disable_mask: mask,
            can_pause: true,
            volty,
            ..BattleTouch::default()
        }),
        ..TouchFacts::default()
    };
    let actions = |facts: &TouchFacts| -> Vec<(Action, Look)> {
        buttons(TouchContext::Battle, facts, false)
            .into_iter()
            .map(|button| (button.action, button.look))
            .collect()
    };
    let all = actions(&battle(0, None));
    assert!(all.contains(&(Action::Attack, Look::Normal)));
    assert!(all.contains(&(Action::ItemsOrders, Look::Normal)));
    assert!(!all.iter().any(|(action, _)| *action == Action::VoltyBlast));
    let refused = actions(&battle(disable::COMBO | disable::CAMP, None));
    assert!(
        !refused
            .iter()
            .any(|(action, _)| matches!(action, Action::Attack | Action::Camp))
    );
    let charging = actions(&battle(
        0,
        Some(VoltyTouch {
            percent: 0.4,
            blast_learned: true,
        }),
    ));
    assert!(charging.contains(&(Action::VoltyBlast, Look::Gauge(0.4))));
    let ready = actions(&battle(
        0,
        Some(VoltyTouch {
            percent: 1.0,
            blast_learned: true,
        }),
    ));
    assert!(ready.contains(&(Action::VoltyBlast, Look::Ready)));
}

#[test]
fn a_camera_drag_settles_on_the_fingers_goal() {
    use lycoris_engine::camera_runtime::orbit::{OrbitCamera, wrap};
    let degree = std::f32::consts::PI / 180.0;
    let step = f32::from_bits(0x3c0e_fa35);
    // The engine's own orbit, driven as the battle's Orbit effect drives it,
    // at the 60 Hz step and at the console's 30 Hz one.
    for sync in [1.0, 0.5] {
        for turn in [40.0, -25.0, 3.0, 170.0] {
            let mut orbit = OrbitCamera::default();
            orbit.limits = [
                f32::from_bits(0x3d0e_fa35),
                -f32::from_bits(0x3d0e_fa35),
                f32::from_bits(0x3ae4_c388),
            ];
            orbit.yaw = 1.0;
            let goal = 1.0 + turn * degree;
            let miss = |orbit: &OrbitCamera| {
                (wrap(orbit.yaw - goal + std::f32::consts::PI) - std::f32::consts::PI).abs()
            };
            let mut settled = 0;
            for tick in 1..=360 {
                match camera_press(goal - orbit.yaw, orbit.velocity) {
                    R2 => orbit.add_acceleration_reset_direction(step),
                    L2 => orbit.add_acceleration_reset_direction(-step),
                    _ => {}
                }
                orbit.advance(sync);
                if orbit.velocity != 0.0 || miss(&orbit) >= 2.0 * degree {
                    settled = tick;
                }
            }
            assert!(
                miss(&orbit) < 2.0 * degree,
                "{turn}° at sync {sync}: missed by {}°",
                miss(&orbit) / degree
            );
            // No hunting: settled about as soon as the top speed allows.
            let frames = settled as f32 * sync;
            assert!(
                frames < 30.0 + turn.abs() / 2.0,
                "{turn}° at sync {sync}: settled after {frames} frames"
            );
        }
    }
    // Dragging right turns the view right: R2.
    assert_eq!(camera_press(30.0 * degree, 0.0), R2);
    assert_eq!(camera_press(-30.0 * degree, 0.0), L2);
}
