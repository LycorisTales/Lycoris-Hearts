//! The touch-native camp menu: a tap becomes the pad presses a
//! player would make to get there. Nothing sets the cursor or picks an
//! entry directly; the overlay presses the D-pad toward the tapped stop,
//! waits for the drawn cursor to move, repeats, and confirms on arrival.
//!
//! The targets are the engine's own cursor stops (`CampCursorLayout`),
//! rebuilt on the presenter from the camp menu that was drawn, so a tap hits
//! what the player sees. The game's L1/R1 prompts are tagged with their
//! button as they are drawn.
use crate::camp_menu_draw::CampMenuPage;
use lycoris_engine::pad::{DOWN, LEFT, RIGHT, UP};
use lycoris_engine::world::camp_presentation::CampPresentation;
use lycoris_engine::world::game_mode::{CampCursorPoint, CampMenu, CampPage};
use lycoris_render::view::{DisplayMode, OVERLAY_WIDE_HORIZONTAL_SCALE};
use std::cell::RefCell;

/// A rectangle in the overlay plane: x -320..320, y -240..240, `[x, y, w, h]`.
pub(crate) type PlaneRect = [f32; 4];

/// One stop a tap can walk to; `then` continues on the page its confirm
/// opens (a Top party card: Status, then that member).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Stop {
    pub point: CampCursorPoint,
    pub then: Option<CampCursorPoint>,
    pub rect: PlaneRect,
}

/// A button prompt the game drew, and the button it names.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Prompt {
    pub bits: u16,
    pub rect: PlaneRect,
}

/// The camp as it was last drawn.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct CampTargets {
    pub tick: u64,
    pub page: CampPage,
    pub current: Option<CampCursorPoint>,
    /// The cursor is gliding between stops.
    pub busy: bool,
    pub stops: Vec<Stop>,
    pub prompts: Vec<Prompt>,
}

thread_local! {
    static PROMPTS: RefCell<Option<Vec<Prompt>>> = const { RefCell::new(None) };
}

/// Collect the prompts the camp draw code tags from here on (this thread).
pub(crate) fn begin_prompts() {
    PROMPTS.with(|prompts| *prompts.borrow_mut() = Some(Vec::new()));
}

/// The prompts tagged since [`begin_prompts`]; collecting stops.
pub(crate) fn take_prompts() -> Vec<Prompt> {
    PROMPTS.with(|prompts| prompts.borrow_mut().take().unwrap_or_default())
}

/// Called by the camp draw code where it draws a button prompt: `bits` is
/// the pad button, `icon` the prompt's member drawn at `translate`, squeezed
/// like the camp windows in 16:9 when `squeeze`.
pub(crate) fn tag_prompt(
    bits: u16,
    icon: &lycoris_formats::paf::Paf,
    translate: [i16; 2],
    mode: DisplayMode,
    squeeze: bool,
) {
    PROMPTS.with(|prompts| {
        let mut prompts = prompts.borrow_mut();
        let Some(prompts) = prompts.as_mut() else {
            return;
        };
        let (mut low, mut high) = ([f32::MAX; 2], [f32::MIN; 2]);
        for primitive in icon.evaluate(0.0, translate).primitives {
            let (Some(position), Some(size)) = (primitive.position, primitive.size) else {
                continue;
            };
            let scale = primitive.scale.unwrap_or([1.0; 2]);
            for axis in 0..2 {
                let from = f32::from(position[axis]);
                low[axis] = low[axis].min(from);
                high[axis] = high[axis].max(from + f32::from(size[axis]) * scale[axis].abs());
            }
        }
        if low[0] > high[0] || low[1] > high[1] {
            return;
        }
        let rect = [low[0], low[1], high[0] - low[0], high[1] - low[1]];
        prompts.push(Prompt {
            bits,
            rect: if squeeze { wide(rect, mode) } else { rect },
        });
    });
}

/// The 16:9 horizontal squeeze the camp windows get about the plane centre.
fn wide(rect: PlaneRect, mode: DisplayMode) -> PlaneRect {
    if mode == DisplayMode::SixteenNine {
        [
            rect[0] * OVERLAY_WIDE_HORIZONTAL_SCALE,
            rect[1],
            rect[2] * OVERLAY_WIDE_HORIZONTAL_SCALE,
            rect[3],
        ]
    } else {
        rect
    }
}

fn object_rect(object: crate::camp_cursor_draw::CursorObject, mode: DisplayMode) -> PlaneRect {
    wide(
        [
            f32::from(object.position[0]),
            f32::from(object.position[1]),
            f32::from(object.size[0]) * object.scale[0],
            f32::from(object.size[1]) * object.scale[1],
        ],
        mode,
    )
}

/// The stops of the window the cursor is in: the same kind of stop, plus
/// the Items tabs beside the list and the Top party cards.
fn candidates(current: CampCursorPoint) -> Vec<CampCursorPoint> {
    use CampCursorPoint::*;
    match current {
        TopTag(_) => (1..=6).map(TopTag).collect(),
        StatusCard(_) => Vec::new(),
        Personal(_) => (1..=13).map(Personal).collect(),
        Volty(_) => (1..=2).map(Volty).collect(),
        TecRow(_) => (0..=10).map(TecRow).collect(),
        EquipmentRow(_) => (0..8).map(EquipmentRow).collect(),
        SkillRow(_) => (0..8).map(SkillRow).collect(),
        CommandRow(_) => (0..9).map(CommandRow).collect(),
        ItemsRow(_) | ItemsTab(_) => (0..4).map(ItemsTab).chain((0..8).map(ItemsRow)).collect(),
        ItemsAction(_) => (1..=2).map(ItemsAction).collect(),
        TopSaveLoad(_) => (1..=2).map(TopSaveLoad).collect(),
        AbilityRow(_) => (0..10).map(AbilityRow).collect(),
        ShortcutRow(_) => (0..4).map(ShortcutRow).collect(),
        ItemsCount(_) => vec![current],
        ItemsAsk(_) => (0..=1).map(ItemsAsk).collect(),
        ItemsUseCard(_) | ItemsUseAll => (0..5).map(ItemsUseCard).collect(),
        ItemsUseAsk(_) => (0..=1).map(ItemsUseAsk).collect(),
        LinkNavi(_) => (0..4).map(LinkNavi).collect(),
        LinkList(_) => (0..=24).map(LinkList).collect(),
        LinkRank(_) => (0..=4).map(LinkRank).collect(),
    }
}

/// The targets of the camp menu as drawn at `tick`.
pub(crate) fn targets(
    page: &CampMenuPage,
    items: Option<&crate::camp_items_draw::CampItemsPage>,
    menu: &CampMenu,
    presentation: Option<&CampPresentation>,
    mode: DisplayMode,
    tick: u64,
    prompts: Vec<Prompt>,
) -> CampTargets {
    let current = menu.cursor_point();
    let mut stops = Vec::new();
    let card = |slot: u8| {
        presentation.and_then(|presentation| {
            crate::camp_menu_draw::status_card_object(page, menu, presentation, slot, mode)
        })
    };
    if let Some(current) = current {
        for point in candidates(current) {
            if let Some(object) =
                crate::camp_cursor_draw::point_object(page, items, menu, presentation, point, mode)
            {
                stops.push(Stop {
                    point,
                    then: None,
                    rect: object_rect(object, mode),
                });
            }
        }
        // The party cards: on Top they open Status, then that member.
        if matches!(
            current,
            CampCursorPoint::TopTag(_) | CampCursorPoint::StatusCard(_)
        ) {
            for slot in 0..4 {
                if let Some(object) = card(slot) {
                    let status = CampCursorPoint::StatusCard(slot);
                    let top = matches!(current, CampCursorPoint::TopTag(_));
                    stops.push(Stop {
                        point: if top {
                            CampCursorPoint::TopTag(1)
                        } else {
                            status
                        },
                        then: top.then_some(status),
                        rect: object_rect(object, mode),
                    });
                }
            }
        }
    }
    CampTargets {
        tick,
        page: menu.page,
        current,
        busy: menu.native_cursor.moving(),
        stops,
        prompts,
    }
}

/// A window point in plane units, `plane` being the 2-D plane's rect in the
/// window: the picture in 4:3 and 16:9, the composed 16:9 frame inside the
/// canvas in Fit to window.
pub(crate) fn to_plane(plane: egui::Rect, point: egui::Pos2) -> [f32; 2] {
    [
        (point.x - plane.left()) / plane.width() * 640.0 - 320.0,
        (point.y - plane.top()) / plane.height() * 480.0 - 240.0,
    ]
}

/// How far `point` lies outside `rect`, 0 inside.
fn outside(rect: PlaneRect, point: [f32; 2]) -> f32 {
    let dx = (rect[0] - point[0])
        .max(point[0] - rect[0] - rect[2])
        .max(0.0);
    let dy = (rect[1] - point[1])
        .max(point[1] - rect[1] - rect[3])
        .max(0.0);
    dx.hypot(dy)
}

/// What a tap at plane `point` lands on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Hit {
    Prompt(u16),
    Stop(Stop),
}

impl CampTargets {
    /// A prompt or stop within `reach` plane units of `point`, nearest first;
    /// prompts win, being small and drawn over the windows.
    pub(crate) fn hit(&self, point: [f32; 2], reach: f32) -> Option<Hit> {
        let nearest = |rects: &mut dyn Iterator<Item = (PlaneRect, Hit)>| {
            rects
                .map(|(rect, hit)| (outside(rect, point), hit))
                .filter(|(distance, _)| *distance <= reach)
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .map(|(_, hit)| hit)
        };
        nearest(
            &mut self
                .prompts
                .iter()
                .map(|prompt| (prompt.rect, Hit::Prompt(prompt.bits))),
        )
        .or_else(|| nearest(&mut self.stops.iter().map(|stop| (stop.rect, Hit::Stop(*stop)))))
    }

    /// The height of a row of the current list, in plane units.
    pub(crate) fn row_height(&self) -> Option<f32> {
        let current = self.current?;
        let mut heights: Vec<f32> = self
            .stops
            .iter()
            .filter(|stop| family(stop.point) == family(current))
            .map(|stop| stop.rect[3])
            .filter(|height| *height >= 4.0)
            .collect();
        heights.sort_by(f32::total_cmp);
        heights.get(heights.len() / 2).copied()
    }
}

/// Stops of one family move along one axis.
fn family(point: CampCursorPoint) -> u8 {
    use CampCursorPoint::*;
    match point {
        TopTag(_) => 0,
        StatusCard(_) => 1,
        Personal(_) => 2,
        Volty(_) => 3,
        TecRow(_) => 4,
        EquipmentRow(_) => 5,
        SkillRow(_) => 6,
        CommandRow(_) => 7,
        ItemsRow(_) => 8,
        ItemsTab(_) => 9,
        ItemsAction(_) => 10,
        ItemsCount(_) => 11,
        ItemsAsk(_) => 12,
        ItemsUseCard(_) | ItemsUseAll => 13,
        ItemsUseAsk(_) => 14,
        LinkNavi(_) => 15,
        LinkList(_) => 16,
        LinkRank(_) => 17,
        TopSaveLoad(_) => 18,
        AbilityRow(_) => 19,
        ShortcutRow(_) => 20,
    }
}

fn index(point: CampCursorPoint) -> Option<u8> {
    use CampCursorPoint::*;
    match point {
        TopTag(n) | StatusCard(n) | Personal(n) | Volty(n) | TecRow(n) | EquipmentRow(n)
        | SkillRow(n) | CommandRow(n) | ItemsRow(n) | ItemsTab(n) | ItemsAction(n)
        | ItemsCount(n) | ItemsAsk(n) | ItemsUseCard(n) | ItemsUseAsk(n) | LinkNavi(n)
        | LinkList(n) | LinkRank(n) | TopSaveLoad(n) | AbilityRow(n) | ShortcutRow(n) => Some(n),
        ItemsUseAll => None,
    }
}

/// The D-pad press that moves the cursor from `current` toward `target`:
/// Up and Down within a window, Left and Right between the
/// Items list and its tabs, and Link's navigator by its fixed directions.
pub(crate) fn step(current: CampCursorPoint, target: CampCursorPoint) -> Option<u16> {
    use CampCursorPoint::*;
    if current == target {
        return None;
    }
    match (current, target) {
        (LinkNavi(_), LinkNavi(slot)) => [LEFT, UP, RIGHT, DOWN].get(usize::from(slot)).copied(),
        (ItemsRow(_), ItemsTab(_)) => Some(LEFT),
        (ItemsTab(_), ItemsRow(_)) => Some(RIGHT),
        _ if family(current) == family(target) && family(current) != family(ItemsCount(0)) => {
            let (from, to) = (index(current)?, index(target)?);
            Some(if to < from { UP } else { DOWN })
        }
        _ => None,
    }
}

/// What a walk is for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Goal {
    /// Walk to `target`, then press `confirm` (0: none); `then` walks on
    /// once the confirm opens the next page.
    Point {
        target: CampCursorPoint,
        then: Option<CampCursorPoint>,
        confirm: u16,
    },
    /// Press `bits` `count` times, each once the cursor moved (a drag
    /// browsing a list).
    Steps { bits: u16, count: u8 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum State {
    /// Choose the next press.
    Ready,
    /// Holding `bits` until `until`; `from` is the stop before it.
    Pressing {
        bits: u16,
        until: u64,
        from: Option<CampCursorPoint>,
        confirm: bool,
    },
    /// Released; the drawn cursor should leave `from` once a picture of
    /// tick `after` or later is drawn.
    Waiting {
        from: Option<CampCursorPoint>,
        after: u64,
    },
    /// Confirmed; waiting for the next page to continue.
    Opening { page: CampPage, deadline: u64 },
}

/// The walk-then-confirm macro.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Walk {
    goal: Goal,
    page: CampPage,
    state: State,
    steps: u8,
    stalls: u8,
    last: Option<u16>,
    /// The drawn tick the cursor last arrived at a stop.
    moved_at: Option<u64>,
}

/// A press is held this many ticks, as the minimum press.
const PRESS_TICKS: u64 = 2;
/// Steps before a walk gives up.
const STEP_CAP: u8 = 32;
/// Presses the cursor ignored before a walk gives up.
const STALL_CAP: u8 = 4;
/// Ticks to wait for an ignored press before trying again.
const STALL_TICKS: u64 = 10;
/// Ticks after the cursor arrives before the next press: the windows take
/// no input while their selection animation runs (6 to 9 frames).
const SETTLE_TICKS: u64 = 9;

impl Walk {
    pub(crate) fn new(goal: Goal, page: CampPage) -> Self {
        Self {
            goal,
            page,
            state: State::Ready,
            steps: 0,
            stalls: 0,
            last: None,
            moved_at: None,
        }
    }

    /// Advance with the latest drawn camp and the current tick; the bits to
    /// hold now, or None once the walk is over.
    pub(crate) fn update(&mut self, targets: &CampTargets, tick: u64) -> Option<u16> {
        loop {
            match self.state {
                State::Pressing {
                    bits,
                    until,
                    from,
                    confirm,
                } => {
                    if tick < until {
                        return Some(bits);
                    }
                    if confirm {
                        if let Goal::Point { then: Some(_), .. } = self.goal {
                            self.state = State::Opening {
                                page: self.page,
                                deadline: tick + 120,
                            };
                            return Some(0);
                        }
                        return None;
                    }
                    self.state = State::Waiting {
                        from,
                        after: tick + 1,
                    };
                    return Some(0);
                }
                State::Waiting { from, after } => {
                    if targets.page != self.page {
                        return None;
                    }
                    if targets.tick < after || targets.busy {
                        if targets.tick > after + 3 * STALL_TICKS {
                            return None;
                        }
                        return Some(0);
                    }
                    if targets.current != from {
                        self.stalls = 0;
                        self.moved_at = Some(targets.tick);
                        self.state = State::Ready;
                    } else if targets.tick >= after + STALL_TICKS {
                        self.stalls += 1;
                        if self.stalls > STALL_CAP {
                            return None;
                        }
                        // Pressed while the window still took no input:
                        // the same press again.
                        self.last = None;
                        self.steps = self.steps.saturating_sub(1);
                        self.state = State::Ready;
                    } else {
                        return Some(0);
                    }
                }
                State::Opening { page, deadline } => {
                    if targets.page != page && !targets.busy && targets.current.is_some() {
                        let Goal::Point {
                            then: Some(next), ..
                        } = self.goal
                        else {
                            return None;
                        };
                        self.goal = Goal::Point {
                            target: next,
                            then: None,
                            confirm: lycoris_engine::pad::confirm_button(),
                        };
                        self.page = targets.page;
                        self.last = None;
                        self.moved_at = Some(targets.tick);
                        self.state = State::Ready;
                    } else if targets.tick > deadline {
                        return None;
                    } else {
                        return Some(0);
                    }
                }
                State::Ready => {
                    if targets.page != self.page || self.steps >= STEP_CAP {
                        return None;
                    }
                    if targets.busy
                        || self
                            .moved_at
                            .is_some_and(|at| targets.tick < at + SETTLE_TICKS)
                    {
                        return Some(0);
                    }
                    let current = targets.current;
                    let (bits, confirm) = match &mut self.goal {
                        Goal::Point {
                            target, confirm, ..
                        } => {
                            if current == Some(*target) {
                                if *confirm == 0 {
                                    return None;
                                }
                                (*confirm, true)
                            } else {
                                let bits = step(current?, *target)?;
                                // A reversal means the stop was skipped over
                                // (a locked or absent entry): stop there.
                                if self.last.is_some_and(|last| (last | bits) == (UP | DOWN)) {
                                    return None;
                                }
                                self.last = Some(bits);
                                (bits, false)
                            }
                        }
                        Goal::Steps { bits, count } => {
                            if *count == 0 {
                                return None;
                            }
                            *count -= 1;
                            (*bits, false)
                        }
                    };
                    self.steps += 1;
                    self.state = State::Pressing {
                        bits,
                        until: tick + PRESS_TICKS,
                        from: current,
                        confirm,
                    };
                    return Some(bits);
                }
            }
        }
    }

    /// More drag steps for a browsing walk; false when this walk is not one.
    pub(crate) fn add_steps(&mut self, more_bits: u16, more: u8) -> bool {
        match &mut self.goal {
            Goal::Steps { bits, count } if *bits == more_bits => {
                *count = count.saturating_add(more);
                true
            }
            _ => false,
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/touch_camp.rs"]
mod tests;
