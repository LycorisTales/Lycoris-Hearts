//! The touch controls (iOS, later Android): context-aware, in the style of
//! Genshin Impact's mobile layout.
//!
//! A faint fixed stick ring, a cluster of icon buttons at the bottom right
//! and bare glyphs along the top, all switching with what the game is doing
//! (`touch_context`); a camp menu you tap directly (`touch_camp`); and the
//! ••• toggle, which lays the whole pad over everything. Every control
//! becomes ordinary pad bits and stick values ([`TouchOutput`]), merged into
//! the host's input beside the keyboard; the overlay never writes game state.
//! It shows while "Touch controls" is the selected device; a controller
//! connecting takes over. Each finger owns what it first touched until it
//! lifts. Positions are window pixels.
use crate::touch_camp::{CampTargets, Goal, Hit, Walk};
use crate::touch_context::{
    BattleStage, BattleTouch, HostFacts, TouchContext, TouchFacts, context,
};
use crate::touch_icons::{TouchIcons, tile};
use crate::touch_layout::{Circle, PadControl, Screen, Slot, full_pad};
use egui::{Color32, Pos2, Rect, Stroke, pos2, vec2};
use lycoris_engine::combat::control::disable;
use lycoris_engine::pad::*;
use lycoris_input_windows::RawInputState;
use lycoris_render::view::CanvasExtent;
use std::time::{Duration, Instant};

/// The overlay exists on touch platforms.
pub(crate) const TOUCH_CONTROLS: bool = cfg!(target_os = "ios");
/// The virtual pad's device ID and name.
pub(crate) const DEVICE_ID: &str = "touch:overlay";
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
pub(crate) const DEVICE_NAME: &str = "Touch controls";

/// The desktop development preview (`LYCORIS_TOUCH_PREVIEW=1`): Windows and
/// macOS draw the overlay and treat the mouse as one finger.
pub(crate) fn preview() -> bool {
    static PREVIEW: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    !TOUCH_CONTROLS
        && *PREVIEW
            .get_or_init(|| std::env::var("LYCORIS_TOUCH_PREVIEW").is_ok_and(|value| value == "1"))
}

/// Whether this run has touch controls at all.
pub(crate) fn active() -> bool {
    TOUCH_CONTROLS || preview()
}

/// The finger the desktop preview's mouse is.
const MOUSE: u64 = u64::MAX;
/// The warm gold accent.
const ACCENT: Color32 = Color32::from_rgb(0xF0, 0xC4, 0x6E);
const PRESSED: Color32 = Color32::from_rgb(0xF4, 0xA4, 0x9E);
const SHADOW: Color32 = Color32::from_rgb(16, 20, 36);
/// Buttons that appear with a context change take no presses this long.
const REARM: Duration = Duration::from_millis(400);
/// Icons that change meaning fade in this long.
const FADE: Duration = Duration::from_millis(120);
/// ••• and Skip stay this long after a tap in dialogue, cutscenes and movies.
const REVEAL: Duration = Duration::from_secs(3);
const LONG_PRESS: Duration = Duration::from_millis(500);
/// A tap holds its bits at least this many ticks.
const MINIMUM_TICKS: u64 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    Started,
    Moved,
    Ended,
}

/// The Controls page's touch rows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TouchStyle {
    /// 0..=1, multiplying every control's alpha.
    pub opacity: f32,
    /// Multiplying every control's radius.
    pub size: f32,
    pub left_handed: bool,
    pub names: bool,
}

impl Default for TouchStyle {
    fn default() -> Self {
        Self {
            opacity: 1.0,
            size: 1.0,
            left_handed: false,
            names: false,
        }
    }
}

/// What a control does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Talk,
    Kick(u16),
    Jump,
    Clock,
    Map,
    Camp,
    Pause,
    /// ••• : the full pad.
    More,
    Confirm,
    Cancel,
    Up,
    Down,
    Attack,
    LockOn,
    Guard,
    Volty,
    VoltyBlast,
    Link,
    LinkSlot(u8),
    ItemsOrders,
    /// The paused Orders window's switch to the Items list (L1 again).
    Items,
    /// Camp's previous / next member or page (L1 / R1).
    PrevPage,
    NextPage,
    /// The camp map's jump to where the party is (L1).
    Here,
    Ok,
    Back,
    Detail,
    PageUp,
    PageDown,
    Skip,
    /// Starts an Event Skip.
    EventSkip,
    CampBack,
    CloseCamp,
}

impl Action {
    /// The pad bits it sends.
    fn bits(self) -> u16 {
        match self {
            Self::Talk | Self::Attack => CIRCLE,
            Self::Kick(bits) => bits,
            Self::Jump | Self::Guard => CROSS,
            // Whichever buttons confirm and go back now, so these keep their
            // meaning with either Confirm Button setting; the full pad sends
            // its own buttons.
            Self::Cancel | Self::Back | Self::CampBack => lycoris_engine::pad::cancel_button(),
            Self::Confirm | Self::Ok => lycoris_engine::pad::confirm_button(),
            Self::Clock | Self::ItemsOrders | Self::Items | Self::PrevPage => L1,
            Self::NextPage => R1,
            Self::Here => L1,
            Self::Map | Self::LockOn => R1,
            Self::Camp | Self::CloseCamp => TRIANGLE,
            Self::Pause | Self::Skip => START,
            Self::More | Self::EventSkip => 0,
            Self::Up | Self::Link => UP,
            Self::Down => DOWN,
            Self::Volty | Self::Detail => SQUARE,
            Self::VoltyBlast => SQUARE | CROSS,
            Self::LinkSlot(slot) => [LEFT, UP, RIGHT, DOWN][usize::from(slot & 3)],
            Self::PageUp => L2,
            Self::PageDown => R2,
        }
    }

    fn glyph(self, order_list: bool) -> Glyph {
        match self {
            Self::Talk => Glyph::Tile(tile::TALK),
            Self::Kick(_) => Glyph::Tile(tile::KICK),
            Self::Jump => Glyph::Arrow(1),
            Self::Clock => Glyph::Tile(tile::CLOCK),
            Self::Map => Glyph::Tile(tile::MAP),
            Self::Camp | Self::CloseCamp => Glyph::Tile(tile::CAMP),
            Self::Pause => Glyph::Pause,
            Self::More => Glyph::More,
            Self::Confirm | Self::Ok => Glyph::Tile(tile::OK),
            Self::Cancel | Self::Back => Glyph::Tile(tile::BACK),
            Self::Up => Glyph::Tile(tile::UP),
            Self::Down => Glyph::Tile(tile::DOWN),
            Self::Attack => Glyph::Tile(tile::ATTACK),
            Self::LockOn => Glyph::Tile(tile::LOCK_ON),
            Self::Guard => Glyph::Tile(tile::GUARD),
            Self::Volty => Glyph::Tile(tile::VOLTY),
            Self::VoltyBlast => Glyph::Tile(tile::VOLTY_BLAST),
            Self::Link => Glyph::Tile(tile::LINK),
            Self::LinkSlot(slot) => Glyph::Arrow(slot),
            Self::ItemsOrders if order_list => Glyph::Tile(tile::ORDERS),
            Self::ItemsOrders | Self::Items => Glyph::Tile(tile::ITEMS),
            Self::PrevPage | Self::Here => Glyph::Label("L1"),
            Self::NextPage => Glyph::Label("R1"),
            Self::Detail => Glyph::Tile(tile::DETAIL),
            Self::PageUp => Glyph::Label("L2"),
            Self::PageDown => Glyph::Label("R2"),
            Self::Skip | Self::EventSkip => Glyph::Skip,
            Self::CampBack => Glyph::Chevron,
        }
    }

    /// The "Show button names" label.
    fn name(self, order_list: bool) -> &'static str {
        match self {
            Self::Talk => "Talk",
            Self::Kick(_) => "Kick",
            Self::Jump => "Jump",
            Self::Clock => "Clock",
            Self::Map => "Map",
            Self::Camp => "Camp",
            Self::Pause => "Pause",
            Self::More => "Pad",
            Self::Confirm => "Confirm",
            Self::Cancel => "Cancel",
            Self::Up => "Up",
            Self::Down => "Down",
            Self::Attack => "Attack",
            Self::LockOn => "Lock-on",
            Self::Guard => "Guard",
            Self::Volty => "Volty",
            Self::VoltyBlast => "Volty Blast",
            Self::Link => "Link",
            Self::LinkSlot(_) => "",
            Self::ItemsOrders if order_list => "Orders",
            Self::ItemsOrders | Self::Items => "Items",
            Self::PrevPage => "Previous",
            Self::Here => "Here",
            Self::NextPage => "Next",
            Self::Ok => "OK",
            Self::Back | Self::CampBack => "Back",
            Self::Detail => "Detail",
            Self::PageUp => "Page up",
            Self::PageDown => "Page down",
            Self::Skip | Self::EventSkip => "Skip",
            Self::CloseCamp => "Close",
        }
    }
}

/// How a control is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Glyph {
    /// A tile of the disc's icon page.
    Tile(u8),
    Pause,
    More,
    Skip,
    Chevron,
    /// Direction arrows: Left, Up, Right, Down.
    Arrow(u8),
    Label(&'static str),
}

/// Where a control sits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    Slot(Slot),
    /// Top row, 0 the rightmost.
    Top(usize),
    TopLeft,
    /// Link shortcut arrows around slot E.
    Arrow(u8),
    /// ••• while the full pad is up.
    Centre,
}

/// A button's state.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Look {
    Normal,
    Unavailable,
    /// Charging: the gauge ring fills, the icon greyed.
    Gauge(f32),
    /// The gauge is full: white icon, full glowing ring.
    Ready,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Button {
    action: Action,
    place: Place,
    look: Look,
}

/// The stick's mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StickMode {
    Analog,
    /// Four 90° sectors stepping the D-pad (menus).
    Dpad,
}

/// What a finger holds, fixed when it touched down (hold-over).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Grip {
    Button(Action),
    Stick(StickMode),
    /// A dialogue tap: the decide button while down.
    Tap(u16),
    /// Touches that only reveal ••• (or press nothing).
    Inert,
    /// Battle camera drag, from the camera's yaw when it touched down.
    Camera {
        yaw: Option<f32>,
    },
    Pad(PadControl),
    /// Camp Back: Circle on a tap, the full pad on a long press.
    CampBack {
        fired: bool,
    },
    Camp(CampGesture),
    /// Map camp: the left stick follows the drag.
    MapPan,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct CampGesture {
    moved: bool,
    horizontal: bool,
    /// Rows stepped by this drag so far, signed.
    rows: i32,
    swiped: bool,
    long_fired: bool,
}

#[derive(Clone, Copy, Debug)]
struct Finger {
    id: u64,
    grip: Grip,
    start: Pos2,
    position: Pos2,
    started: Instant,
    /// The game tick it pressed at, for the minimum press.
    tick: u64,
}

/// Bits held after their finger lifted, until the minimum press is served.
#[derive(Clone, Copy, Debug)]
struct Pulse {
    bits: u16,
    until_tick: u64,
    deadline: Instant,
}

/// A button on screen and when it appeared.
#[derive(Clone, Copy, Debug)]
struct Shown {
    button: Button,
    since: Instant,
    /// It appeared with a context change: takes no presses for `REARM`.
    rearm: bool,
}

impl Shown {
    fn armed(&self, now: Instant) -> bool {
        !self.rearm || now.duration_since(self.since) >= REARM
    }

    fn fade(&self, now: Instant) -> f32 {
        let span = if self.rearm { REARM } else { FADE };
        (now.duration_since(self.since).as_secs_f32() / span.as_secs_f32()).min(1.0)
    }
}

/// Where a camera drag wants the battle camera's yaw; `until` once the
/// finger lifted.
#[derive(Clone, Copy, Debug, PartialEq)]
struct CameraGoal {
    yaw: f32,
    until: Option<Instant>,
}

/// Radians turned per short side of drag.
const CAMERA_TURN: f32 = std::f32::consts::FRAC_PI_2;

/// The L2/R2 press that brings the battle camera `error` radians further,
/// at `velocity` radians per frame (R2 positive). The orbit has momentum
/// (`BattleCameraControl` Orbit: 0.5° a frame while held, up to 2°, then
/// 0.1° of friction), so it pushes toward the goal, lets friction carry it
/// in once that alone would stop it there, and brakes with the other button
/// (which stops the orbit at once) when it would overshoot.
fn camera_press(error: f32, velocity: f32) -> u16 {
    let degree = std::f32::consts::PI / 180.0;
    let (step, friction) = (0.5 * degree, 0.1 * degree);
    // The press lands a frame or two after the Run these facts are from.
    let error = (error - 1.5 * velocity + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU)
        - std::f32::consts::PI;
    let against = if velocity > 0.0 { L2 } else { R2 };
    if error.abs() < degree {
        return if velocity.abs() > step { against } else { 0 };
    }
    let coasting = velocity * error > 0.0;
    let stops_in = velocity * velocity / (2.0 * friction);
    if coasting && stops_in > error.abs() + 2.0 * degree {
        against
    } else if coasting && stops_in >= error.abs() - step {
        0
    } else if error > 0.0 {
        R2
    } else {
        L2
    }
}

/// The pad input the overlay sends this frame: bits and sticks
/// `[lx, ly, rx, ry]`, -1..1 with Y down-positive.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct TouchOutput {
    pub held: u16,
    pub sticks: [f32; 4],
}

impl TouchOutput {
    /// Add to the keyboard's input: bits ORed, each stick axis the larger.
    pub(crate) fn merge_into(&self, input: &mut crate::game_actions::ResolvedInput) {
        input.held |= self.held;
        for (value, touch) in input.sticks.iter_mut().zip(self.sticks) {
            if touch.abs() > value.abs() {
                *value = touch;
            }
        }
    }
}

pub(crate) struct TouchOverlay {
    /// The whole window and its safe area, as the host gives it.
    window: Screen,
    /// Where the controls lie: the window, or on a tall shape the band below
    /// the picture ([`Self::set_band`]).
    screen: Screen,
    /// The composed frame's aspect (4:3 or 16:9) and Fit to window's canvas
    /// around it: the picture shows the canvas, the 2-D plane (camp) is the
    /// composed frame centred inside it.
    aspect: f32,
    canvas: CanvasExtent,
    /// Tall shapes may put the controls in the band below the picture.
    band: bool,
    /// The picture and the 2-D plane in window pixels.
    picture: Rect,
    plane: Rect,
    banded: bool,
    style: TouchStyle,
    fingers: Vec<Finger>,
    pulses: Vec<Pulse>,
    facts: TouchFacts,
    shown: TouchContext,
    pending: Option<(TouchContext, Instant)>,
    buttons: Vec<Shown>,
    full_pad: bool,
    /// A scene that may be skipped holds control: Skip shows with •••.
    event_skip: bool,
    event_skip_tapped: bool,
    revealed_until: Option<Instant>,
    now: Instant,
    tick: u64,
    camp: Option<CampTargets>,
    walk: Option<Walk>,
    walk_bits: u16,
    last_camera_tap: Option<Instant>,
    camera_goal: Option<CameraGoal>,
    camera_bits: u16,
    /// The desktop preview's pointer and whether its button is down.
    mouse: Option<Pos2>,
    mouse_down: bool,
    haptic: bool,
}

impl Default for TouchOverlay {
    fn default() -> Self {
        Self {
            window: Screen::default(),
            screen: Screen::default(),
            aspect: 16.0 / 9.0,
            canvas: CanvasExtent::NONE,
            band: false,
            picture: Rect::ZERO,
            plane: Rect::ZERO,
            banded: false,
            style: TouchStyle::default(),
            fingers: Vec::new(),
            pulses: Vec::new(),
            facts: TouchFacts::default(),
            shown: TouchContext::Cutscene,
            pending: None,
            buttons: Vec::new(),
            full_pad: false,
            event_skip: false,
            event_skip_tapped: false,
            revealed_until: None,
            now: Instant::now(),
            tick: 0,
            camp: None,
            walk: None,
            walk_bits: 0,
            last_camera_tap: None,
            camera_goal: None,
            camera_bits: 0,
            mouse: None,
            mouse_down: false,
            haptic: false,
        }
    }
}

/// Camp's touch-native mode: taps on tabs, cards and rows walk
/// the cursor there and confirm, and a drag pans the camp map and the Warp
/// window. Off: every camp window uses plain controls, the stick and
/// buttons. Turning this on restores the touch-native mode.
const TOUCH_NATIVE_CAMP: bool = false;

/// The controls of a context. Every battle button hides while the
/// battle has disabled it and greys while the battle takes no press.
fn buttons(
    context: TouchContext,
    facts: &TouchFacts,
    revealed: bool,
    event_skip: bool,
) -> Vec<Button> {
    let button = |action, place, look| Button {
        action,
        place,
        look,
    };
    let normal = |action, place| button(action, place, Look::Normal);
    let more = normal(Action::More, Place::Top(0));
    match context {
        TouchContext::Field => {
            let movement = if facts.kick_disabled {
                Look::Unavailable
            } else {
                Look::Normal
            };
            let mut shown = vec![
                button(
                    Action::Talk,
                    Place::Slot(Slot::P),
                    if facts.talk_disabled {
                        Look::Unavailable
                    } else {
                        Look::Normal
                    },
                ),
                button(
                    Action::Kick(if facts.square_kick { SQUARE } else { CROSS }),
                    Place::Slot(Slot::C),
                    movement,
                ),
                normal(Action::Clock, Place::Slot(Slot::A)),
                more,
                normal(Action::Pause, Place::Top(1)),
                normal(Action::Camp, Place::Top(2)),
                normal(Action::Map, Place::Top(3)),
            ];
            if facts.square_kick {
                shown.push(button(Action::Jump, Place::Slot(Slot::B), movement));
            }
            shown
        }
        TouchContext::Dialogue | TouchContext::Cutscene => {
            let mut shown = Vec::new();
            if revealed {
                shown.push(more);
                if event_skip {
                    shown.push(normal(Action::EventSkip, Place::Top(1)));
                }
            }
            shown
        }
        TouchContext::Movie { skippable } => {
            let mut shown = Vec::new();
            if revealed {
                shown.push(more);
                if skippable {
                    shown.push(normal(Action::Skip, Place::Top(1)));
                }
            }
            shown
        }
        TouchContext::Choice { cancel } => {
            let mut shown = vec![
                normal(Action::Confirm, Place::Slot(Slot::P)),
                normal(Action::Up, Place::Slot(Slot::A)),
                normal(Action::Down, Place::Slot(Slot::B)),
                more,
            ];
            if cancel {
                shown.push(normal(Action::Cancel, Place::Slot(Slot::C)));
            }
            shown
        }
        TouchContext::Battle | TouchContext::BattleQuick => {
            let battle = facts.battle.unwrap_or_default();
            let mut shown = battle_buttons(&battle);
            if context == TouchContext::BattleQuick {
                shown.extend((0..4).map(|slot| normal(Action::LinkSlot(slot), Place::Arrow(slot))));
            }
            shown
        }
        TouchContext::BattleMenu => {
            let mut shown = vec![
                normal(Action::Ok, Place::Slot(Slot::P)),
                normal(Action::Back, Place::Slot(Slot::C)),
                normal(Action::PageUp, Place::Slot(Slot::A)),
                normal(Action::PageDown, Place::Slot(Slot::B)),
                more,
            ];
            // Orders' recipient step switches to Items with L1, as on the
            // pad; it sits where the Items/Orders button opened the window.
            if facts.battle.is_some_and(|battle| battle.items_switch) {
                shown.push(normal(Action::Items, Place::Top(2)));
            }
            shown
        }
        TouchContext::Results => vec![
            button(
                Action::Confirm,
                Place::Slot(Slot::P),
                if facts.battle.is_some_and(|battle| battle.results_accepting) {
                    Look::Normal
                } else {
                    Look::Unavailable
                },
            ),
            more,
        ],
        TouchContext::Camp if TOUCH_NATIVE_CAMP => vec![
            normal(Action::CampBack, Place::TopLeft),
            normal(Action::CloseCamp, Place::Top(0)),
        ],
        // Camp as a plain menu: the D-pad stick, OK,
        // Back and Detail, L1/R1 for the member or page, and Close.
        TouchContext::Camp => vec![
            normal(Action::Ok, Place::Slot(Slot::P)),
            normal(Action::Back, Place::Slot(Slot::C)),
            normal(Action::Detail, Place::Slot(Slot::A)),
            more,
            normal(Action::CloseCamp, Place::Top(1)),
            normal(Action::NextPage, Place::Top(2)),
            normal(Action::PrevPage, Place::Top(3)),
        ],
        TouchContext::MapCamp if TOUCH_NATIVE_CAMP => {
            vec![normal(Action::CampBack, Place::TopLeft)]
        }
        // The camp map and the field Warp window as plain controls: the stick
        // moves the free cursor; OK, Back, Here (L1) and, on the map with
        // floors, Up/Down to step them.
        TouchContext::MapCamp => {
            let mut shown = vec![
                normal(Action::Ok, Place::Slot(Slot::P)),
                normal(Action::Back, Place::Slot(Slot::C)),
                normal(Action::Here, Place::Slot(Slot::A)),
                more,
            ];
            if facts.camp.is_some_and(|camp| camp.floors) {
                shown.push(normal(Action::Up, Place::Slot(Slot::E)));
                shown.push(normal(Action::Down, Place::Slot(Slot::B)));
            }
            shown
        }
        TouchContext::Menus => vec![
            normal(Action::Ok, Place::Slot(Slot::P)),
            normal(Action::Back, Place::Slot(Slot::C)),
            normal(Action::Detail, Place::Slot(Slot::A)),
            more,
        ],
    }
}

fn battle_buttons(battle: &BattleTouch) -> Vec<Button> {
    let mask = battle.disable_mask;
    let busy = battle.stage != BattleStage::Loop;
    let look = |look| if busy { Look::Unavailable } else { look };
    let allowed = |bit: u32| mask & bit == 0;
    let mut shown = Vec::new();
    let mut add = |action, place, look| {
        shown.push(Button {
            action,
            place,
            look,
        })
    };
    if allowed(disable::COMBO) {
        add(Action::Attack, Place::Slot(Slot::P), look(Look::Normal));
    }
    if allowed(disable::LOCK_ON) {
        add(Action::LockOn, Place::Slot(Slot::A), look(Look::Normal));
    }
    if allowed(disable::GUARD) {
        add(Action::Guard, Place::Slot(Slot::B), look(Look::Normal));
    }
    if allowed(disable::VOLTY_ATTACK) {
        add(Action::Volty, Place::Slot(Slot::C), look(Look::Normal));
    }
    // Decision 15: shown once learned, the ring filling with the gauge.
    if let Some(volty) = battle.volty
        && volty.blast_learned
        && allowed(disable::VOLTY_BREAK)
    {
        let percent = volty.percent.clamp(0.0, 1.0);
        add(
            Action::VoltyBlast,
            Place::Slot(Slot::D),
            if percent >= 1.0 && !busy {
                Look::Ready
            } else {
                Look::Gauge(percent)
            },
        );
    }
    if battle.formations_available && allowed(disable::PAUSED_TACTICS) {
        add(Action::Link, Place::Slot(Slot::E), look(Look::Normal));
    }
    add(Action::More, Place::Top(0), Look::Normal);
    if allowed(disable::CAMP) {
        add(Action::Camp, Place::Top(1), look(Look::Normal));
    }
    // L1 opens the pause window only while it could (`can_pause`); with
    // items restricted and no order list it opens nothing.
    if allowed(disable::QUICK_TACTICS)
        && battle.can_pause
        && !(battle.item_restriction != 0 && !battle.order_list)
    {
        add(Action::ItemsOrders, Place::Top(2), look(Look::Normal));
    }
    shown
}

fn stick_mode(context: TouchContext, facts: &TouchFacts) -> Option<StickMode> {
    match context {
        TouchContext::Field => Some(StickMode::Analog),
        TouchContext::Battle | TouchContext::BattleQuick => facts
            .battle
            .is_none_or(|battle| battle.disable_mask & disable::MOVEMENT == 0)
            .then_some(StickMode::Analog),
        TouchContext::BattleMenu | TouchContext::Menus => Some(StickMode::Dpad),
        TouchContext::Camp if !TOUCH_NATIVE_CAMP => Some(StickMode::Dpad),
        TouchContext::MapCamp if !TOUCH_NATIVE_CAMP => Some(StickMode::Analog),
        _ => None,
    }
}

/// The deflection from the rest ring, clamped to the unit circle.
fn deflection(screen: &Screen, finger: Pos2) -> [f32; 2] {
    let offset = (finger - screen.stick_origin()) / screen.stick_radius();
    let length = offset.length();
    let offset = if length > 1.0 {
        offset / length
    } else {
        offset
    };
    [offset.x, offset.y]
}

/// The D-pad sector of a deflection, past 0.4 of the radius.
fn sector(value: [f32; 2]) -> u16 {
    let [x, y] = value;
    if x.hypot(y) < 0.4 {
        0
    } else if x.abs() > y.abs() {
        if x > 0.0 { RIGHT } else { LEFT }
    } else if y > 0.0 {
        DOWN
    } else {
        UP
    }
}

/// The full pad's D-pad: eight directions past a small dead zone.
fn dpad_bits(position: Pos2, circle: &Circle) -> u16 {
    let offset = position - circle.center;
    if offset.length() < 0.25 * circle.radius {
        return 0;
    }
    let degrees = offset.x.atan2(-offset.y).to_degrees().rem_euclid(360.0);
    let eighth = ((degrees / 45.0).round() as usize) % 8;
    [
        UP,
        UP | RIGHT,
        RIGHT,
        RIGHT | DOWN,
        DOWN,
        DOWN | LEFT,
        LEFT,
        LEFT | UP,
    ][eighth]
}

fn pad_stick(position: Pos2, circle: &Circle) -> [f32; 2] {
    let offset = (position - circle.center) / circle.radius;
    let length = offset.length();
    let offset = if length > 1.0 {
        offset / length
    } else {
        offset
    };
    [offset.x, offset.y]
}

impl TouchOverlay {
    /// The window and its safe area, the composed frame's aspect (the shown
    /// picture's 4:3 or 16:9) and the canvas Fit to window draws around it
    /// (`CanvasExtent::NONE` otherwise).
    pub(crate) fn resize(&mut self, window: Screen, aspect: f32, canvas: CanvasExtent) {
        self.window = window;
        self.aspect = aspect;
        self.canvas = canvas;
        self.layout();
    }

    pub(crate) fn set_style(&mut self, style: TouchStyle) {
        self.style = style;
        self.layout();
    }

    /// Tall shapes: lay the controls out in the
    /// band below the picture when the window leaves one, the host placing
    /// the picture at [`Self::band_picture`].
    pub(crate) fn set_band(&mut self, band: bool) {
        self.band = band;
        self.layout();
    }

    /// The picture's place in window pixels while the controls take the band
    /// below it; None while they lie over the centred picture.
    pub(crate) fn band_picture(&self) -> Option<Rect> {
        self.banded.then_some(self.picture)
    }

    /// Where the controls, the picture and the 2-D plane lie. Controls keep
    /// to the window's edges (or the band's), so in Fit to window they use
    /// the canvas's extra space; camp taps map through the composed frame,
    /// where the camp is drawn.
    fn layout(&mut self) {
        let window = Screen {
            mirrored: self.style.left_handed,
            size: self.style.size,
            ..self.window
        };
        let aspect = self.canvas.display_aspect(self.aspect);
        let band = if self.band {
            window.band_below(aspect)
        } else {
            None
        };
        self.banded = band.is_some();
        (self.picture, self.screen) = band.unwrap_or_else(|| {
            let full = window.full;
            let size = vec2(
                (full.height() * aspect).min(full.width()),
                (full.width() / aspect).min(full.height()),
            );
            (Rect::from_center_size(full.center(), size), window)
        });
        let [x0, y0, x1, y1] = self.canvas.composed_fraction();
        let picture = self.picture;
        let at = |x: f32, y: f32| {
            pos2(
                picture.left() + x * picture.width(),
                picture.top() + y * picture.height(),
            )
        };
        self.plane = Rect::from_min_max(at(x0, y0), at(x1, y1));
    }

    /// Lift every finger (the overlay hid, or the app went to the background).
    pub(crate) fn release(&mut self) {
        self.fingers.clear();
        self.pulses.clear();
        self.walk = None;
        self.walk_bits = 0;
        self.camera_goal = None;
        self.camera_bits = 0;
        self.mouse_down = false;
    }

    /// Whether a scene that may be skipped holds control.
    pub(crate) fn set_event_skip(&mut self, offered: bool) {
        self.event_skip = offered;
    }

    /// Whether Skip was tapped for an Event Skip since the last call.
    pub(crate) fn take_event_skip(&mut self) -> bool {
        std::mem::take(&mut self.event_skip_tapped)
    }

    /// The full pad shows in place of the context's controls.
    pub(crate) fn full_pad_shown(&self) -> bool {
        self.full_pad
    }

    /// Whether a button was pressed since the last call (haptics).
    pub(crate) fn take_haptic(&mut self) -> bool {
        std::mem::take(&mut self.haptic)
    }

    /// Advance with the newest facts: the context (debounced), the
    /// buttons it shows, long presses and the camp walk.
    pub(crate) fn update(
        &mut self,
        now: Instant,
        tick: u64,
        facts: Option<TouchFacts>,
        host: HostFacts,
        camp: Option<&CampTargets>,
    ) {
        self.now = now;
        self.tick = tick;
        self.facts = facts.unwrap_or_default();
        let candidate = context(&self.facts, host);
        let mut switched = false;
        if candidate == self.shown {
            self.pending = None;
        } else {
            let since = match self.pending {
                Some((pending, since)) if pending == candidate => since,
                _ => {
                    self.pending = Some((candidate, now));
                    now
                }
            };
            let wait = if candidate.immediate() {
                Duration::ZERO
            } else if self.shown == TouchContext::Dialogue && candidate == TouchContext::Cutscene {
                // The window closes briefly between pages; a tap there
                // still counts as an advance.
                Duration::from_millis(250)
            } else {
                Duration::from_millis(67)
            };
            if now.duration_since(since) >= wait {
                self.shown = candidate;
                self.pending = None;
                self.revealed_until = None;
                switched = true;
            }
        }
        self.camp = camp.filter(|_| self.shown == TouchContext::Camp).cloned();
        self.pulses
            .retain(|pulse| tick < pulse.until_tick && now < pulse.deadline);
        if self.revealed_until.is_some_and(|until| now >= until) {
            self.revealed_until = None;
        }
        self.long_presses(now);
        self.camera_bits = 0;
        match (self.camera_goal, self.facts.battle) {
            (Some(goal), Some(battle))
                if matches!(self.shown, TouchContext::Battle | TouchContext::BattleQuick)
                    && goal.until.is_none_or(|until| now < until) =>
            {
                let [yaw, velocity] = battle.camera;
                self.camera_bits = camera_press(goal.yaw - yaw, velocity);
                if goal.until.is_some() && self.camera_bits == 0 && velocity == 0.0 {
                    self.camera_goal = None;
                }
            }
            _ => self.camera_goal = None,
        }
        self.walk_bits = 0;
        if let Some(walk) = &mut self.walk {
            match self.camp.as_ref().and_then(|camp| walk.update(camp, tick)) {
                Some(bits) => self.walk_bits = bits,
                None => self.walk = None,
            }
        }
        self.relayout(now, switched);
    }

    fn relayout(&mut self, now: Instant, switched: bool) {
        let next = if self.full_pad {
            vec![Button {
                action: Action::More,
                place: Place::Centre,
                look: Look::Normal,
            }]
        } else {
            buttons(
                self.shown,
                &self.facts,
                self.revealed_until.is_some(),
                self.event_skip,
            )
        };
        let previous = std::mem::take(&mut self.buttons);
        self.buttons = next
            .into_iter()
            .map(|button| {
                match previous.iter().find(|old| {
                    old.button.place == button.place && old.button.action == button.action
                }) {
                    Some(old) => Shown { button, ..*old },
                    None => Shown {
                        button,
                        since: now,
                        rearm: switched && button.action != Action::More,
                    },
                }
            })
            .collect();
    }

    fn long_presses(&mut self, now: Instant) {
        let mut toggle = false;
        let mut detail = None;
        for finger in &mut self.fingers {
            if now.duration_since(finger.started) < LONG_PRESS {
                continue;
            }
            match &mut finger.grip {
                Grip::CampBack { fired } if !*fired => {
                    *fired = true;
                    toggle = true;
                }
                Grip::Camp(gesture) if !gesture.moved && !gesture.long_fired => {
                    gesture.long_fired = true;
                    detail = Some(finger.start);
                }
                _ => {}
            }
        }
        if toggle {
            self.full_pad = !self.full_pad;
            self.haptic = true;
        }
        // A long press on a row: walk there, then Square (detail).
        if let Some(start) = detail
            && let Some(Hit::Stop(stop)) = self.camp_hit(start)
        {
            self.start_walk(Goal::Point {
                target: stop.point,
                then: None,
                confirm: SQUARE,
            });
        }
    }

    fn circle(&self, place: Place) -> Circle {
        match place {
            Place::Slot(slot) => self.screen.slot(slot),
            Place::Top(index) => self.screen.top(index),
            Place::TopLeft => self.screen.top_left(),
            Place::Arrow(slot) => self.screen.link_arrows()[usize::from(slot & 3)],
            Place::Centre => {
                let top = self.screen.top(0);
                Circle {
                    center: pos2(self.screen.safe.center().x, top.center.y),
                    radius: top.radius,
                }
            }
        }
    }

    fn camp_hit(&self, point: Pos2) -> Option<Hit> {
        let camp = self.camp.as_ref()?;
        // The minimum touch size, in plane units.
        let reach = (22.0 * self.screen.scale) / self.plane.height() * 480.0;
        camp.hit(
            crate::touch_camp::to_plane(self.plane, point),
            reach.clamp(4.0, 24.0),
        )
    }

    fn start_walk(&mut self, goal: Goal) {
        if let Some(camp) = &self.camp {
            self.walk = Some(Walk::new(goal, camp.page));
        }
    }

    fn pulse(&mut self, bits: u16) {
        self.pulses.push(Pulse {
            bits,
            until_tick: self.tick + MINIMUM_TICKS,
            deadline: self.now + Duration::from_millis(250),
        });
    }

    /// The desktop preview's pointer moved; true while it holds a finger.
    pub(crate) fn pointer_moved(&mut self, position: [f32; 2]) -> bool {
        self.mouse = Some(pos2(position[0], position[1]));
        self.mouse_down && self.touch(MOUSE, Phase::Moved, position)
    }

    /// The desktop preview's left button; true when the overlay takes it.
    pub(crate) fn pointer_button(&mut self, pressed: bool) -> bool {
        let Some(position) = self.mouse else {
            return false;
        };
        let position = [position.x, position.y];
        if pressed {
            self.mouse_down = self.touch(MOUSE, Phase::Started, position);
            self.mouse_down
        } else {
            self.mouse_down = false;
            self.touch(MOUSE, Phase::Ended, position)
        }
    }

    /// One touch event; true when it belongs to the overlay, which then keeps
    /// it from the menus.
    pub(crate) fn touch(&mut self, id: u64, phase: Phase, position: [f32; 2]) -> bool {
        let point = pos2(position[0], position[1]);
        match phase {
            Phase::Started => {
                self.fingers.retain(|finger| finger.id != id);
                let Some(grip) = self.grip(point) else {
                    return false;
                };
                self.fingers.push(Finger {
                    id,
                    grip,
                    start: point,
                    position: point,
                    started: self.now,
                    tick: self.tick,
                });
                true
            }
            Phase::Moved => {
                let Some(index) = self.fingers.iter().position(|finger| finger.id == id) else {
                    return false;
                };
                self.fingers[index].position = point;
                self.moved(index);
                true
            }
            Phase::Ended => {
                let Some(index) = self.fingers.iter().position(|finger| finger.id == id) else {
                    return false;
                };
                let finger = self.fingers.remove(index);
                self.lifted(finger);
                true
            }
        }
    }

    /// What a finger landing at `point` takes hold of.
    fn grip(&mut self, point: Pos2) -> Option<Grip> {
        let scale = self.screen.scale;
        if self.full_pad {
            if self.circle(Place::Centre).hit(point, scale) {
                self.full_pad = false;
                return Some(Grip::Inert);
            }
            return full_pad(&self.screen)
                .into_iter()
                .filter(|(_, circle)| circle.hit(point, scale))
                .min_by(|a, b| {
                    a.1.center
                        .distance(point)
                        .total_cmp(&b.1.center.distance(point))
                })
                .map(|(control, _)| Grip::Pad(control));
        }
        let hit = self
            .buttons
            .iter()
            .map(|shown| (*shown, self.circle(shown.button.place)))
            .filter(|(_, circle)| circle.hit(point, scale))
            .min_by(|a, b| {
                a.1.center
                    .distance(point)
                    .total_cmp(&b.1.center.distance(point))
            })
            .map(|(shown, _)| shown);
        if let Some(shown) = hit {
            if !shown.armed(self.now) {
                return Some(Grip::Inert);
            }
            self.haptic = true;
            return Some(match shown.button.action {
                Action::More => {
                    self.full_pad = true;
                    self.walk = None;
                    Grip::Inert
                }
                Action::EventSkip => {
                    self.event_skip_tapped = true;
                    Grip::Inert
                }
                Action::CampBack => Grip::CampBack { fired: false },
                action => Grip::Button(action),
            });
        }
        if let Some(mode) = stick_mode(self.shown, &self.facts)
            && self.screen.stick_zone().contains(point)
        {
            return Some(Grip::Stick(mode));
        }
        let reveal = |overlay: &mut Self| overlay.revealed_until = Some(overlay.now + REVEAL);
        match self.shown {
            TouchContext::Battle | TouchContext::BattleQuick
                if self.screen.camera_zone().contains(point)
                    && self
                        .facts
                        .battle
                        .is_none_or(|battle| battle.disable_mask & disable::CAMERA == 0) =>
            {
                Some(Grip::Camera {
                    yaw: self.facts.battle.map(|battle| battle.camera[0]),
                })
            }
            TouchContext::Dialogue => {
                reveal(self);
                Some(Grip::Tap(match self.facts.decide_bits {
                    0 => lycoris_engine::pad::confirm_button(),
                    bits => bits,
                }))
            }
            TouchContext::Cutscene | TouchContext::Movie { .. } => {
                reveal(self);
                Some(Grip::Inert)
            }
            TouchContext::Camp if TOUCH_NATIVE_CAMP => Some(Grip::Camp(CampGesture::default())),
            TouchContext::MapCamp if TOUCH_NATIVE_CAMP => Some(Grip::MapPan),
            _ => None,
        }
    }

    fn moved(&mut self, index: usize) {
        let u = self.screen.u();
        let finger = self.fingers[index];
        let delta = finger.position - finger.start;
        match finger.grip {
            Grip::Camera { yaw: Some(yaw) } => {
                // The view turns with the finger, as a mouse turns it: a
                // quarter turn per short side dragged.
                self.camera_goal = Some(CameraGoal {
                    yaw: yaw + delta.x / u * CAMERA_TURN,
                    until: None,
                });
            }
            Grip::Camp(mut gesture) => {
                if !gesture.moved && delta.length() > 0.03 * u {
                    gesture.moved = true;
                    gesture.horizontal = delta.x.abs() > delta.y.abs();
                }
                let counting = self
                    .camp
                    .as_ref()
                    .and_then(|camp| camp.current)
                    .is_some_and(|point| {
                        matches!(
                            point,
                            lycoris_engine::world::game_mode::CampCursorPoint::ItemsCount(_)
                        )
                    });
                if gesture.moved {
                    let row = self
                        .camp
                        .as_ref()
                        .and_then(CampTargets::row_height)
                        .map_or(0.07 * u, |height| height / 480.0 * self.plane.height())
                        .max(0.03 * u);
                    if gesture.horizontal && !counting {
                        // A sideways swipe: L1/R1 (change member, switch list).
                        if !gesture.swiped && delta.x.abs() > 0.08 * u {
                            gesture.swiped = true;
                            self.walk = None;
                            self.pulse(if delta.x < 0.0 { R1 } else { L1 });
                        }
                    } else {
                        // Browse a list (or step a count): one press per row.
                        let along = if gesture.horizontal { delta.x } else { delta.y };
                        let rows = (along / row) as i32;
                        let change = rows - gesture.rows;
                        if change != 0 {
                            gesture.rows = rows;
                            let bits = match (gesture.horizontal, change > 0) {
                                (true, true) => RIGHT,
                                (true, false) => LEFT,
                                (false, true) => DOWN,
                                (false, false) => UP,
                            };
                            let count = change.unsigned_abs().min(8) as u8;
                            if !self
                                .walk
                                .as_mut()
                                .is_some_and(|walk| walk.add_steps(bits, count))
                            {
                                self.start_walk(Goal::Steps { bits, count });
                            }
                        }
                    }
                }
                self.fingers[index].grip = Grip::Camp(gesture);
            }
            _ => {}
        }
    }

    fn lifted(&mut self, finger: Finger) {
        let held = self.now.duration_since(finger.started);
        let short = finger.tick + MINIMUM_TICKS > self.tick;
        let serve = |overlay: &mut Self, bits: u16| {
            if bits != 0 && short {
                overlay.pulses.push(Pulse {
                    bits,
                    until_tick: finger.tick + MINIMUM_TICKS,
                    deadline: overlay.now + Duration::from_millis(250),
                });
            }
        };
        match finger.grip {
            Grip::Button(action) => serve(self, action.bits()),
            Grip::Tap(bits) => serve(self, bits),
            Grip::Pad(PadControl::Button(bits)) => serve(self, bits),
            Grip::CampBack { fired: false } => self.pulse(lycoris_engine::pad::cancel_button()),
            Grip::Camera { .. } => {
                // The turn finishes after the finger lifts.
                if let Some(goal) = &mut self.camera_goal {
                    goal.until = Some(self.now + Duration::from_secs(1));
                }
                // A double tap snaps the camera behind the hero (R3).
                let still = (finger.position - finger.start).length() < 0.02 * self.screen.u();
                if still && held < Duration::from_millis(250) {
                    if self.last_camera_tap.is_some_and(|last| {
                        self.now.duration_since(last) < Duration::from_millis(350)
                    }) {
                        self.last_camera_tap = None;
                        self.pulse(R3);
                    } else {
                        self.last_camera_tap = Some(self.now);
                    }
                }
            }
            Grip::Camp(gesture) => {
                let delta = finger.position - finger.start;
                let u = self.screen.u();
                if gesture.long_fired {
                } else if !gesture.moved {
                    match self.camp_hit(finger.start) {
                        Some(Hit::Prompt(bits)) => {
                            self.walk = None;
                            self.pulse(bits);
                        }
                        Some(Hit::Stop(stop)) => self.start_walk(Goal::Point {
                            target: stop.point,
                            then: stop.then,
                            confirm: lycoris_engine::pad::confirm_button(),
                        }),
                        // A page with no stops (the friends dictionary):
                        // a tap is the confirm.
                        None if self.camp.as_ref().is_some_and(|camp| camp.stops.is_empty()) => {
                            self.pulse(lycoris_engine::pad::confirm_button())
                        }
                        None => {}
                    }
                } else if !gesture.horizontal
                    && held < Duration::from_millis(250)
                    && delta.y.abs() > 0.12 * u
                {
                    // A flick pages.
                    self.walk = None;
                    self.pulse(if delta.y > 0.0 { R2 } else { L2 });
                }
            }
            _ => {}
        }
    }

    /// The pad as the input layer reads it while "Touch controls" is the
    /// selected device: connected, at rest. The bits go through
    /// [`Self::output`] instead, beside the bindings.
    #[cfg_attr(not(target_os = "ios"), allow(dead_code))]
    pub(crate) fn state(&self) -> RawInputState {
        let mut state = RawInputState {
            connected: true,
            ..RawInputState::default()
        };
        state.axes[3] = -1.0;
        state.axes[4] = -1.0;
        state
    }

    /// The pad input of this frame.
    pub(crate) fn output(&self) -> TouchOutput {
        let mut output = TouchOutput {
            held: self.walk_bits | self.camera_bits,
            sticks: [0.0; 4],
        };
        for pulse in &self.pulses {
            output.held |= pulse.bits;
        }
        let pad = if self.fingers.iter().any(|f| matches!(f.grip, Grip::Pad(_))) {
            full_pad(&self.screen)
        } else {
            Vec::new()
        };
        let widget = |control| pad.iter().find(|(c, _)| *c == control).map(|(_, w)| *w);
        for finger in &self.fingers {
            match finger.grip {
                Grip::Button(action) => output.held |= action.bits(),
                Grip::Tap(bits) => output.held |= bits,
                Grip::Stick(StickMode::Analog) => {
                    [output.sticks[0], output.sticks[1]] =
                        deflection(&self.screen, finger.position);
                }
                Grip::Stick(StickMode::Dpad) => {
                    output.held |= sector(deflection(&self.screen, finger.position));
                }
                Grip::MapPan => {
                    let offset = (finger.position - finger.start) / self.screen.stick_radius();
                    let length = offset.length().max(1.0);
                    [output.sticks[0], output.sticks[1]] = [offset.x / length, offset.y / length];
                }
                Grip::Pad(control) => {
                    let Some(circle) = widget(control) else {
                        continue;
                    };
                    match control {
                        PadControl::Button(bits) => output.held |= bits,
                        PadControl::Dpad => output.held |= dpad_bits(finger.position, &circle),
                        PadControl::LeftStick => {
                            [output.sticks[0], output.sticks[1]] =
                                pad_stick(finger.position, &circle);
                        }
                        PadControl::RightStick => {
                            [output.sticks[2], output.sticks[3]] =
                                pad_stick(finger.position, &circle);
                        }
                    }
                }
                Grip::Inert | Grip::CampBack { .. } | Grip::Camp(_) | Grip::Camera { .. } => {}
            }
        }
        output
    }

    /// Draw the controls over everything, `points_per_pixel` converting from
    /// window pixels. Unclipped, so nothing is ever cut.
    pub(crate) fn paint(&self, painter: &egui::Painter, points_per_pixel: f32, icons: &TouchIcons) {
        let painter = painter.with_clip_rect(Rect::EVERYTHING);
        let k = points_per_pixel;
        let output = self.output();
        let alpha = self.style.opacity.clamp(0.0, 1.0);
        if self.full_pad {
            self.paint_full_pad(&painter, k, output, alpha);
        } else if let Some(mode) = stick_mode(self.shown, &self.facts) {
            let finger = self
                .fingers
                .iter()
                .find(|finger| matches!(finger.grip, Grip::Stick(_)))
                .map(|finger| finger.position);
            self.paint_stick(&painter, k, finger, mode, alpha);
        }
        let order_list = self.facts.battle.is_some_and(|battle| battle.order_list);
        for shown in &self.buttons {
            let button = shown.button;
            let circle = self.circle(button.place);
            let pressed = self.fingers.iter().any(|finger| {
                finger.grip == Grip::Button(button.action)
                    || (matches!(finger.grip, Grip::CampBack { .. })
                        && button.action == Action::CampBack)
            });
            let bare = matches!(button.place, Place::Top(_) | Place::TopLeft | Place::Centre);
            paint_button(
                &painter,
                icons,
                Circle {
                    center: circle.center * k,
                    radius: circle.radius * k,
                },
                button,
                order_list,
                pressed,
                bare,
                alpha * shown.fade(self.now),
                self.style.names,
            );
        }
    }

    fn paint_stick(
        &self,
        painter: &egui::Painter,
        k: f32,
        finger: Option<Pos2>,
        mode: StickMode,
        alpha: f32,
    ) {
        let u = self.screen.u() * k;
        let origin = self.screen.stick_origin().to_vec2() * k;
        let origin = origin.to_pos2();
        let small = 0.022 * u;
        let ink = Color32::from_white_alpha(120).gamma_multiply(alpha);
        painter.circle_stroke(origin, small, Stroke::new(0.0028 * u, ink));
        for quarter in 0..4 {
            let angle = quarter as f32 * std::f32::consts::FRAC_PI_2;
            painter.circle_filled(
                origin + vec2(angle.cos(), angle.sin()) * small * 0.55,
                0.0023 * u,
                ink,
            );
        }
        let Some(finger) = finger else {
            return;
        };
        let offset = finger.to_vec2() * k - origin.to_vec2();
        if offset.length() < small * 0.5 {
            return;
        }
        let mut angle = offset.y.atan2(offset.x);
        if mode == StickMode::Dpad {
            let quarter = std::f32::consts::FRAC_PI_2;
            angle = (angle / quarter).round() * quarter;
        }
        let radius = 0.095 * u;
        let span = 46f32.to_radians();
        let arc: Vec<Pos2> = (0..=24)
            .map(|step| {
                let at = angle - span + 2.0 * span * step as f32 / 24.0;
                origin + vec2(at.cos(), at.sin()) * radius
            })
            .collect();
        let width = 0.0065 * u;
        for (grow, glow) in [(4.0, 0.10), (2.5, 0.18), (1.6, 0.30)] {
            painter.line(
                arc.clone(),
                Stroke::new(width * grow, ACCENT.gamma_multiply(glow * alpha)),
            );
        }
        painter.line(arc, Stroke::new(width, ACCENT.gamma_multiply(alpha)));
        let normal = vec2(angle.cos(), angle.sin());
        let across = vec2(-normal.y, normal.x);
        let base = origin + normal * (radius + width * 0.5);
        painter.add(egui::Shape::convex_polygon(
            vec![
                base + normal * 0.022 * u,
                base + across * 0.011 * u,
                base - across * 0.011 * u,
            ],
            ACCENT.gamma_multiply(alpha),
            Stroke::NONE,
        ));
    }

    /// The whole pad, sending pad bits directly.
    fn paint_full_pad(&self, painter: &egui::Painter, k: f32, output: TouchOutput, alpha: f32) {
        let ink = |pressed: bool| {
            Color32::from_white_alpha(if pressed { 200 } else { 90 }).gamma_multiply(alpha)
        };
        let fill = |pressed: bool| {
            Color32::from_white_alpha(if pressed { 70 } else { 22 }).gamma_multiply(alpha)
        };
        for (control, circle) in full_pad(&self.screen) {
            let center = circle.center * k;
            let radius = circle.radius * k;
            match control {
                PadControl::Dpad => {
                    let arm = radius * 0.42;
                    for (bit, offset) in [
                        (UP, vec2(0.0, -1.0)),
                        (RIGHT, vec2(1.0, 0.0)),
                        (DOWN, vec2(0.0, 1.0)),
                        (LEFT, vec2(-1.0, 0.0)),
                    ] {
                        let pressed = output.held & bit != 0;
                        let rect =
                            Rect::from_center_size(center + offset * radius * 0.62, vec2(arm, arm));
                        painter.rect_filled(rect, 4.0, fill(pressed));
                        painter.rect_stroke(
                            rect,
                            4.0,
                            Stroke::new(2.0, ink(pressed)),
                            egui::StrokeKind::Inside,
                        );
                    }
                }
                PadControl::LeftStick | PadControl::RightStick => {
                    let axes = if control == PadControl::LeftStick {
                        [output.sticks[0], output.sticks[1]]
                    } else {
                        [output.sticks[2], output.sticks[3]]
                    };
                    painter.circle(center, radius, fill(false), Stroke::new(2.0, ink(false)));
                    painter.circle_filled(
                        center + vec2(axes[0], axes[1]) * radius * 0.6,
                        radius * 0.42,
                        ink(axes != [0.0, 0.0]).gamma_multiply(0.6),
                    );
                }
                PadControl::Button(bits) => {
                    let pressed = self
                        .fingers
                        .iter()
                        .any(|finger| finger.grip == Grip::Pad(control));
                    painter.circle(
                        center,
                        radius,
                        fill(pressed),
                        Stroke::new(2.0, ink(pressed)),
                    );
                    ps2_glyph(painter, bits, center, radius * 0.5, ink(pressed));
                }
            }
        }
    }
}

/// One button: an outline-less navy disc and a white icon, or a bare
/// glyph on the top row; pressed, unavailable, gauge and ready looks.
#[allow(clippy::too_many_arguments)]
fn paint_button(
    painter: &egui::Painter,
    icons: &TouchIcons,
    circle: Circle,
    button: Button,
    order_list: bool,
    pressed: bool,
    bare: bool,
    alpha: f32,
    names: bool,
) {
    let Circle { center, radius } = circle;
    let ready = button.look == Look::Ready;
    if !bare {
        let disc = if ready {
            Color32::from_rgba_unmultiplied(200, 150, 60, 72)
        } else {
            Color32::from_rgba_unmultiplied(12, 18, 36, 64)
        };
        painter.circle_filled(center, radius, disc.gamma_multiply(alpha));
    }
    let opacity = match button.look {
        _ if pressed => 0.55,
        Look::Unavailable | Look::Gauge(_) => 0.32,
        Look::Ready => 0.98,
        Look::Normal => 0.94,
    } * alpha;
    let size = radius * if bare { 1.95 } else { 1.25 };
    paint_glyph(
        painter,
        icons,
        button.action.glyph(order_list),
        button.action.bits(),
        Rect::from_center_size(center, vec2(size, size)),
        opacity,
        bare,
    );
    let ring = |colour: Color32, width: f32, glow: bool| {
        if glow {
            for (grow, strength) in [(3.0, 0.12), (2.0, 0.22)] {
                painter.circle_stroke(
                    center,
                    radius - 2.0,
                    Stroke::new(width * grow, colour.gamma_multiply(strength * alpha)),
                );
            }
        }
        painter.circle_stroke(
            center,
            radius - 2.0,
            Stroke::new(width, colour.gamma_multiply(alpha)),
        );
    };
    if pressed {
        ring(PRESSED, (radius * 0.045).max(3.0), true);
    }
    if ready {
        ring(ACCENT, (radius * 0.09).max(4.0), true);
    }
    if let Look::Gauge(level) = button.look
        && level > 0.0
    {
        let steps = (48.0 * level).ceil().max(1.0) as usize;
        let arc: Vec<Pos2> = (0..=steps)
            .map(|step| {
                let at = -std::f32::consts::FRAC_PI_2
                    + std::f32::consts::TAU * level * step as f32 / steps as f32;
                center + vec2(at.cos(), at.sin()) * (radius - 3.0)
            })
            .collect();
        painter.line(
            arc,
            Stroke::new((radius * 0.06).max(3.0), ACCENT.gamma_multiply(0.9 * alpha)),
        );
    }
    if names {
        let label = button.action.name(order_list);
        if !label.is_empty() {
            let at = center + vec2(0.0, radius + radius.max(18.0) * 0.35);
            let font = egui::FontId::proportional((radius * 0.34).clamp(9.0, 15.0));
            painter.text(
                at + vec2(0.0, 1.0),
                egui::Align2::CENTER_TOP,
                label,
                font.clone(),
                SHADOW.gamma_multiply(0.7 * alpha),
            );
            painter.text(
                at,
                egui::Align2::CENTER_TOP,
                label,
                font,
                Color32::WHITE.gamma_multiply(0.9 * alpha),
            );
        }
    }
}

/// The skip icon: two arrowheads and a bar, `r` half its width.
pub(crate) fn paint_skip_icon(painter: &egui::Painter, c: Pos2, r: f32, colour: Color32) {
    for dx in [-0.95, -0.12] {
        painter.add(egui::Shape::convex_polygon(
            vec![
                c + vec2(dx * r, -0.7 * r),
                c + vec2((dx + 0.85) * r, 0.0),
                c + vec2(dx * r, 0.7 * r),
            ],
            colour,
            Stroke::NONE,
        ));
    }
    painter.rect_filled(
        Rect::from_min_max(c + vec2(0.78 * r, -0.7 * r), c + vec2(0.95 * r, 0.7 * r)),
        0.0,
        colour,
    );
}

/// A glyph in `rect`: a disc icon when read, else a white vector shape with
/// a faint shadow (the pad button it sends for a missing tile).
fn paint_glyph(
    painter: &egui::Painter,
    icons: &TouchIcons,
    glyph: Glyph,
    bits: u16,
    rect: Rect,
    opacity: f32,
    bare: bool,
) {
    if let Glyph::Tile(id) = glyph
        && let Some((texture, uv)) = icons.get(id)
    {
        painter.image(texture, rect, uv, Color32::WHITE.gamma_multiply(opacity));
        return;
    }
    let drop = vec2(0.0, (rect.width() / 30.0).max(1.0));
    let shadow = SHADOW.gamma_multiply(opacity * if bare { 0.55 } else { 0.38 });
    let white = Color32::WHITE.gamma_multiply(opacity);
    for (offset, colour) in [(drop, shadow), (vec2(0.0, 0.0), white)] {
        vector_glyph(painter, glyph, bits, rect.translate(offset), colour);
    }
}

fn vector_glyph(painter: &egui::Painter, glyph: Glyph, bits: u16, rect: Rect, colour: Color32) {
    let c = rect.center();
    let r = rect.width() * 0.40;
    let stroke = Stroke::new((rect.width() * 0.085).max(1.5), colour);
    match glyph {
        Glyph::Pause => {
            for side in [-1.0, 1.0] {
                painter.rect_filled(
                    Rect::from_center_size(c + vec2(side * r * 0.52, 0.0), vec2(r * 0.36, r * 1.7)),
                    r * 0.08,
                    colour,
                );
            }
        }
        Glyph::More => {
            for dx in [-0.7, 0.0, 0.7] {
                painter.circle_filled(c + vec2(dx * r, 0.0), r * 0.19, colour);
            }
        }
        Glyph::Skip => paint_skip_icon(painter, c, r, colour),
        Glyph::Chevron => {
            painter.line(
                vec![
                    c + vec2(0.25 * r, -0.65 * r),
                    c + vec2(-0.4 * r, 0.0),
                    c + vec2(0.25 * r, 0.65 * r),
                ],
                Stroke::new(stroke.width * 1.3, colour),
            );
        }
        Glyph::Arrow(slot) => {
            let direction = [
                vec2(-1.0, 0.0),
                vec2(0.0, -1.0),
                vec2(1.0, 0.0),
                vec2(0.0, 1.0),
            ][usize::from(slot & 3)];
            let across = vec2(-direction.y, direction.x);
            painter.add(egui::Shape::convex_polygon(
                vec![
                    c + direction * r * 0.8,
                    c - direction * r * 0.5 + across * r * 0.7,
                    c - direction * r * 0.5 - across * r * 0.7,
                ],
                colour,
                Stroke::NONE,
            ));
        }
        Glyph::Label(text) => {
            painter.text(
                c,
                egui::Align2::CENTER_CENTER,
                text,
                egui::FontId::proportional(r * 0.9),
                colour,
            );
        }
        Glyph::Tile(_) => ps2_glyph(painter, bits, c, r, colour),
    }
}

/// The pad shape or name of `bits` (the full pad, and icons not yet read).
fn ps2_glyph(painter: &egui::Painter, bits: u16, center: Pos2, size: f32, colour: Color32) {
    let stroke = Stroke::new(2.5, colour);
    if let Some(slot) = [LEFT, UP, RIGHT, DOWN].iter().position(|&bit| bits == bit) {
        let rect = Rect::from_center_size(center, vec2(size * 2.5, size * 2.5));
        vector_glyph(painter, Glyph::Arrow(slot as u8), bits, rect, colour);
    } else if bits & TRIANGLE != 0 {
        let points = vec![
            center + vec2(0.0, -size),
            center + vec2(size * 0.87, size * 0.5),
            center + vec2(-size * 0.87, size * 0.5),
        ];
        painter.add(egui::Shape::closed_line(points, stroke));
    } else if bits & SQUARE != 0 {
        let rect = Rect::from_center_size(center, vec2(size * 1.4, size * 1.4));
        painter.rect_stroke(rect, 0.0, stroke, egui::StrokeKind::Middle);
    } else if bits & CIRCLE != 0 {
        painter.circle_stroke(center, size * 0.8, stroke);
    } else if bits & CROSS != 0 {
        let d = size * 0.75;
        painter.line_segment([center + vec2(-d, -d), center + vec2(d, d)], stroke);
        painter.line_segment([center + vec2(-d, d), center + vec2(d, -d)], stroke);
    } else {
        let label = match bits {
            L1 => "L1",
            L2 => "L2",
            R1 => "R1",
            R2 => "R2",
            L3 => "L3",
            R3 => "R3",
            SELECT => "SELECT",
            START => "START",
            _ => "",
        };
        let font = if label.len() > 3 { size * 0.55 } else { size };
        painter.text(
            center,
            egui::Align2::CENTER_CENTER,
            label,
            egui::FontId::proportional(font),
            colour,
        );
    }
}

#[cfg(test)]
#[path = "../tests/unit/touch_overlay.rs"]
mod tests;
