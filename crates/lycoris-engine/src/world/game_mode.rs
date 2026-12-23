use super::application::ApplicationTasks;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ModeRequest {
    Accepted,
    Busy,
    Invalid,
    BackgroundBusy,
    AppTransitionBusy,
    UnsupportedMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ModeEffect {
    SaveAndHalt,

    BeginCamp,

    StopMapNameAndLoadCampAssets,

    RunCampTask,
    /// Camp stage 3, task 3 readiness 0 or 6: unpause status-3 scripts, pop
    /// audio/environment and clear the scene's pending mode words.
    RestoreField,

    BeginExitFade,
    /// Camp Loading starts a black-to-visible 15-frame fade.
    CampFadeIn,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ModeInputs {
    pub task_2_ready: u8,
    pub task_3_ready: u8,
    pub fade_running: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CampPage {
    #[default]
    Top,

    Status,
    PersonalStatus,
    Items,
    Link,
    /// Tag 4 enters the friend dictionary member state.
    Dictionary,

    Map,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MapCamp {
    pub location_code: u32,
    /// Internal OtherData 8 selector: town 0, world 1, castle 2.
    pub region: Option<u8>,

    pub working: bool,

    cursor_bits: Option<[u32; 2]>,
    pub cursor_orbit: crate::cursor_orbit::CampOrbit,

    pub covers: u16,

    pub marker: Option<MapMarker>,
    /// The current point record's floor.
    pub floor: i8,
    /// Base icons, main goal and sub goal.
    pub icons: [Option<MapIcon>; 4],

    pub warp_icons: [Option<[i16; 2]>; 24],

    pub anim_clock_bits: u32,
    /// The current-map record's map number (0 when none matched).
    pub current_map: u16,

    pub field_map: u32,

    pub hover: Option<MapHover>,
    /// The update chose the current-map record.
    pub on_current: bool,

    pub home: Option<[i16; 2]>,

    move_from_bits: [u32; 2],
    move_to: [i16; 2],
    move_frames_bits: u32,
    move_remaining_bits: u32,
    /// The castle floor number display, created at init for a nonzero floor.
    pub floor_number: Option<FloorNumber>,
}

/// Floor-number slide length: PAF5 0x2A2/0x2A4/0x2A6/0x2A8 each run 7 frames.
pub const FLOOR_SLIDE_FRAMES: f32 = 7.0;

/// The castle floor number display (camp and field copies).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FloorNumber {
    /// The floor whose number is shown.
    pub shown: i8,
    /// The floor the setter asked for.
    pub wanted: i8,
    /// The slide the last PAF play started, and its clock.
    slide: Option<(u16, u32)>,
    /// The slide before it, already composed into the primitive pool.
    pub settled_slide: Option<u16>,
    /// The castle floor plan display: its floor and its `plan + 2` fade clock.
    plan: Option<(i8, u32)>,
}

impl FloorNumber {
    /// Init: shown and wanted are the floor; no slide plays, and the floor plan
    /// is created (its init plays the `plan + 2` fade).
    #[must_use]
    pub fn new(floor: i8) -> Self {
        Self {
            shown: floor,
            wanted: floor,
            slide: None,
            settled_slide: None,
            plan: Some((floor, 0f32.to_bits())),
        }
    }

    #[must_use]
    pub fn slide(&self) -> Option<(u16, f32)> {
        self.slide.map(|(id, bits)| (id, f32::from_bits(bits)))
    }

    #[must_use]
    pub fn plan(&self) -> Option<(i8, f32)> {
        self.plan.map(|(floor, bits)| (floor, f32::from_bits(bits)))
    }

    fn play(&mut self, id: u16) {
        if let Some((previous, _)) = self.slide {
            self.settled_slide = Some(previous);
        }
        self.slide = Some((id, 0f32.to_bits()));
    }

    /// A changed floor plays the exit slide (0x2A8 down, 0x2A4 up) and deletes
    /// the plan at once.
    pub fn set_floor(&mut self, floor: i8) {
        self.wanted = floor;
        if self.wanted == self.shown {
            return;
        }
        self.play(if self.wanted < self.shown {
            0x2A8
        } else {
            0x2A4
        });
        self.plan = None;
    }

    /// Once the slide stops, a pending floor plays the entry slide (0x2A6 down,
    /// 0x2A2 up), adopts it and recreates an absent plan. A floor stepped back
    /// during the exit slide therefore leaves the plan deleted until the next
    /// change. Then the window update advances clocks.
    pub fn run(&mut self, sync: f32) {
        let moving = self
            .slide()
            .is_some_and(|(_, clock)| clock < FLOOR_SLIDE_FRAMES);
        if !moving && self.wanted != self.shown {
            self.play(if self.wanted < self.shown {
                0x2A6
            } else {
                0x2A2
            });
            self.shown = self.wanted;
            if self.plan.is_none() {
                self.plan = Some((self.shown, 0f32.to_bits()));
            }
        }
        let step = sync.max(0.0);
        if let Some((_, bits)) = &mut self.slide {
            *bits = (f32::from_bits(*bits) + step).to_bits();
        }
        if let Some((_, bits)) = &mut self.plan {
            *bits = (f32::from_bits(*bits) + step).to_bits();
        }
    }

    pub(crate) fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(u32::from(self.shown as u8) | (u32::from(self.wanted as u8) << 8));
        match self.slide {
            Some((id, bits)) => {
                fold(u32::from(id));
                fold(bits);
            }
            None => fold(u32::MAX),
        }
        fold(self.settled_slide.map_or(u32::MAX, u32::from));
        match self.plan {
            Some((floor, bits)) => {
                fold(floor as u32);
                fold(bits);
            }
            None => fold(u32::MAX),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MapHover {
    pub map: u16,
    pub position: [i16; 2],
    /// The map point record's kind byte (`+0x0A`).
    pub kind: u8,
}

impl MapHover {
    #[must_use]
    pub fn from_point(point: &crate::message::warp::WarpPoint) -> Self {
        Self {
            map: point.map,
            position: [point.x, point.y],
            kind: point.kind,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum MapName {
    Field(u32),

    Point(u16),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MapMarker {
    pub position: [i16; 2],
    pub floor: i8,
    /// Object 2's rotation bits, or `None` while it is hidden (record
    /// arrow byte zero, or no current-hero character slot).
    pub arrow_bits: Option<u32>,
}

impl MapMarker {
    #[must_use]
    pub fn arrow(&self) -> Option<f32> {
        self.arrow_bits.map(f32::from_bits)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MapIcon {
    pub setup: u16,
    pub anim: u16,
    pub position: [i16; 2],
    pub floor: i8,
    /// The point record it was made from. Each icon is its own window, made
    /// in record order, and at their shared depth a later one draws on top.
    pub record: u32,
}

impl MapIcon {
    #[must_use]
    pub fn ids(slot: usize, map: u16) -> (u16, u16) {
        let (world, town, castle, anim) = match slot {
            0 | 1 => (694, 692, 696, 698),
            2 => (738, 736, 740, 742),
            _ => (746, 744, 748, 750),
        };
        let setup = if map < 1000 {
            world
        } else if map < 2000 {
            town
        } else {
            castle
        };
        (setup, anim)
    }

    /// The two base icons, the main goal and the sub goal, by record order.
    /// A kind-4 record fills the first base slot when its id is the first
    /// target, otherwise the second base slot when its id is the second; kinds
    /// 5 and 6 keep their first match. Id 0 never matches.
    #[must_use]
    pub fn select(
        points: &[crate::message::warp::WarpPoint],
        targets: [u32; 4],
    ) -> [Option<Self>; 4] {
        let mut icons: [Option<Self>; 4] = [None; 4];
        for (record, point) in points.iter().enumerate() {
            let id = u32::from(point.id);
            if id == 0 {
                continue;
            }
            let slot = match point.kind {
                4 if icons[0].is_none() && id == targets[0] => 0,
                4 if icons[1].is_none() && id == targets[1] => 1,
                5 if icons[2].is_none() && id == targets[2] => 2,
                6 if icons[3].is_none() && id == targets[3] => 3,
                _ => continue,
            };
            let (setup, anim) = Self::ids(slot, point.map);
            icons[slot] = Some(Self {
                setup,
                anim,
                position: [point.x, point.y],
                floor: point.floor,
                record: u32::try_from(record).unwrap_or(u32::MAX),
            });
        }
        icons
    }

    /// The present icons with their slots, in drawing order: the order their
    /// windows were made, which is record order.
    #[must_use]
    pub fn draw_order(icons: &[Option<Self>; 4]) -> [Option<(usize, Self)>; 4] {
        let mut order: [Option<(usize, Self)>; 4] =
            std::array::from_fn(|slot| icons[slot].map(|icon| (slot, icon)));
        order.sort_unstable_by_key(|entry| entry.map_or(u32::MAX, |(_, icon)| icon.record));
        order
    }
}

impl MapCamp {
    /// Per-display ownership shared by both callers (field and Camp init).
    pub fn new(location_code: u32) -> Self {
        Self {
            location_code,
            region: crate::message::warp::region(location_code),
            working: true,
            cursor_bits: None,
            cursor_orbit: crate::cursor_orbit::CampOrbit::default(),
            covers: 0,
            marker: None,
            floor: 0,
            icons: [None; 4],
            warp_icons: [None; 24],
            anim_clock_bits: 0.0f32.to_bits(),
            current_map: 0,
            field_map: 0,
            hover: None,
            on_current: false,
            home: None,
            move_from_bits: [0; 2],
            move_to: [0; 2],
            move_frames_bits: 0,
            move_remaining_bits: 0,
            floor_number: None,
        }
    }

    /// Original point records, config and hero orientation, never save-state pose data.
    pub fn attach_source(
        &mut self,
        points: &crate::message::warp::WarpRegion,
        field_map: u32,
        hero_yaw: Option<f32>,
        targets: [u32; 4],
        flag: impl Fn(u32) -> bool,
    ) {
        let covers = crate::message::warp::world_map_covers(&flag);
        let map = &mut *self;
        let region = map.region.unwrap_or(0);
        let current = map.location_code % 1000;
        let here = points
            .points
            .iter()
            .find(|point| u32::from(point.map) % 1000 == current);
        let position = here.map_or([0.0; 2], |point| [f32::from(point.x), f32::from(point.y)]);

        let tau = f32::from_bits(0x40C9_0FDB);
        let wrap = |angle: f32| {
            let angle = angle % tau;
            if angle < 0.0 { angle + tau } else { angle }
        };
        let marker = here.map(|point| MapMarker {
            position: [point.x, point.y],
            floor: point.floor,

            // A zero arrow byte hides object 2, and so does a current character
            // with no slot; otherwise its rotation is fmod(tau - (yaw +
            // bearing), tau).
            arrow_bits: (point.arrow != 0).then_some(hero_yaw).flatten().map(|yaw| {
                let bearing = wrap(f32::from_bits(0x3C8E_FA35) * f32::from(point.bearing));
                wrap(tau - (yaw + bearing)).to_bits()
            }),
        });
        let icons = MapIcon::select(&points.points, targets);

        let mut warp_icons = [None; 24];
        // With flag 0x313 clear, every kind-1 record (in record order) whose id
        // is 1..=25 and whose flag 0x63F+id is set creates a warp icon at its
        // own x/y, up to 0x18 icons.
        if region == 1 && !flag(787) {
            for (slot, point) in points
                .points
                .iter()
                .filter(|point| {
                    point.kind == 1
                        && (1..=25).contains(&point.id)
                        && flag(0x63F + u32::from(point.id))
                })
                .take(24)
                .enumerate()
            {
                warp_icons[slot] = Some([point.x, point.y]);
            }
        }
        {
            map.place_cursor(position);

            map.current_map = here.map_or(0, |point| point.map);
            map.hover = here.map(MapHover::from_point);
            map.home = here.map(|point| [point.x, point.y]);
            map.field_map = field_map;
            map.covers = covers;
            map.floor = marker.map_or(0, |marker| marker.floor);
            // A nonzero floor byte creates the number display.
            map.floor_number = (region == 2 && map.floor != 0).then(|| FloorNumber::new(map.floor));
            map.marker = marker;
            map.icons = icons;
            map.warp_icons = warp_icons;
        }
    }

    pub(crate) fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        let map = self;
        fold(map.location_code);
        fold(map.region.map_or(u32::MAX, u32::from));
        fold(u32::from(map.working));
        match map.cursor_bits {
            Some([x, y]) => {
                fold(x);
                fold(y);
            }
            None => fold(u32::MAX),
        }
        fold(u32::from(map.covers));
        fold(map.floor as u32);
        fold(map.anim_clock_bits);
        match map.marker {
            Some(marker) => {
                fold(u32::from(marker.position[0] as u16));
                fold(u32::from(marker.position[1] as u16));
                fold(marker.floor as u32);
                fold(marker.arrow_bits.unwrap_or(u32::MAX));
            }
            None => fold(u32::MAX),
        }
        for icon in map.icons {
            match icon {
                Some(icon) => {
                    fold(u32::from(icon.setup) | (u32::from(icon.anim) << 16));
                    fold(u32::from(icon.position[0] as u16));
                    fold(u32::from(icon.position[1] as u16));
                    fold(icon.floor as u32);
                    fold(icon.record);
                }
                None => fold(u32::MAX),
            }
        }
        for icon in map.warp_icons {
            fold(icon.map_or(u32::MAX, |[x, y]| {
                u32::from(x as u16) | (u32::from(y as u16) << 16)
            }));
        }
        fold(u32::from(map.current_map));
        fold(map.field_map);
        match map.hover {
            Some(hover) => {
                fold(u32::from(hover.map));
                fold(
                    u32::from(hover.position[0] as u16)
                        | (u32::from(hover.position[1] as u16) << 16),
                );
                fold(u32::from(hover.kind));
            }
            None => fold(u32::MAX),
        }
        fold(u32::from(map.on_current));
        fold(map.home.map_or(u32::MAX, |[x, y]| {
            u32::from(x as u16) | (u32::from(y as u16) << 16)
        }));
        fold(map.move_from_bits[0]);
        fold(map.move_from_bits[1]);
        fold(u32::from(map.move_to[0] as u16) | (u32::from(map.move_to[1] as u16) << 16));
        fold(map.move_frames_bits);
        fold(map.move_remaining_bits);
        match &map.floor_number {
            Some(number) => number.fold_digest(fold),
            None => fold(u32::MAX),
        }
        map.cursor_orbit.fold_digest(fold);
    }

    #[must_use]
    pub fn anim_clock(&self) -> f32 {
        f32::from_bits(self.anim_clock_bits)
    }
    #[must_use]
    pub fn cursor(&self) -> Option<[f32; 2]> {
        self.cursor_bits.map(|bits| bits.map(f32::from_bits))
    }
    pub fn place_cursor(&mut self, position: [f32; 2]) {
        self.cursor_bits = Some(position.map(f32::to_bits));
    }

    #[must_use]
    pub fn move_remaining(&self) -> f32 {
        f32::from_bits(self.move_remaining_bits)
    }
    /// Where the feather is drawn this frame, a running move included.
    #[must_use]
    pub fn cursor_draw_position(&self) -> Option<[f32; 2]> {
        self.cursor()
    }

    pub fn start_move(&mut self, to: [i16; 2], frames: f32) {
        let from = self.cursor().unwrap_or(to.map(f32::from));
        self.move_from_bits = from.map(f32::to_bits);
        self.move_to = to;
        self.move_frames_bits = frames.to_bits();
        self.move_remaining_bits = frames.to_bits();
    }

    pub fn run_cursor(&mut self, axis: [i16; 2], sync: f32) -> bool {
        let remaining = self.move_remaining();
        if remaining > 0.0 {
            if let Some(current) = self.cursor() {
                self.place_cursor(crate::cursor_orbit::moving_position(
                    current,
                    self.move_to.map(f32::from),
                    remaining,
                    sync,
                ));
            }
            let next = (remaining - sync.max(0.0)).max(0.0);
            self.move_remaining_bits = next.to_bits();
            if next == 0.0 {
                self.place_cursor(self.move_to.map(f32::from));
            }
            return false;
        }
        if let Some(position) = self.cursor() {
            self.place_cursor(crate::message::warp::free_cursor_step(
                position, axis, true, sync,
            ));
        }
        true
    }

    /// Up/Down step the shown floor over -2..=6, skipping 0. A fresh press
    /// wraps past either end; a held repeat stops there. Returns whether the
    /// floor changed.
    pub fn step_floor(&mut self, up: bool, fresh: bool) -> bool {
        let before = self.floor;
        let step = if up { 1 } else { -1 };
        let mut floor = before + step;
        if floor == 0 {
            floor += step;
        }
        if floor > 6 {
            floor = if fresh { -2 } else { 6 };
        } else if floor < -2 {
            floor = if fresh { 6 } else { -2 };
        }
        self.floor = floor;
        // The floor number follows the icon display change when the number
        // exists.
        if let Some(number) = &mut self.floor_number {
            number.set_floor(floor);
        }
        floor != before
    }

    /// The number display's Run, one child of the castle map display.
    pub fn run_floor_number(&mut self, sync: f32) {
        if let Some(number) = &mut self.floor_number {
            number.run(sync);
        }
    }

    pub fn shortcut_move(&mut self) {
        if let Some(home) = self.home {
            self.start_move(home, crate::message::warp::SHOULDER_MOVE_FRAMES);
        }
    }

    fn admits(&self, point: &crate::message::warp::WarpPoint, flag: &impl Fn(u32) -> bool) -> bool {
        let base = point.map == self.current_map || matches!(point.kind, 2 | 3);
        match self.region {
            Some(1) => {
                point.map == self.current_map
                    || point.kind == 3
                    || (point.kind == 2
                        && point.cover < 0x25
                        && flag(1500 + u32::from(point.cover)))
            }
            Some(2) => base && point.floor == self.floor,
            _ => base,
        }
    }

    pub fn work(&mut self, points: &[crate::message::warp::WarpPoint], flag: impl Fn(u32) -> bool) {
        if self.move_remaining() > 0.0 {
            return;
        }
        let Some(position) = self.cursor() else {
            return;
        };
        use crate::camera_runtime::r5900;
        let old = self.hover.map_or(0, |hover| hover.map);
        // cvt.w.s, a halfword, back to a float.
        let cursor = position.map(|value| f32::from(r5900::cvt_w_s(value) as i16));
        // EE sub/mul/add (mula/madd), then sqrt.s.
        let distance = |x: i16, y: i16, at: [f32; 2]| {
            let dx = r5900::sub(f32::from(x), at[0]);
            let dy = r5900::sub(f32::from(y), at[1]);
            r5900::add(r5900::mul(dx, dx), r5900::mul(dy, dy)).sqrt()
        };
        let mut current: Option<&crate::message::warp::WarpPoint> = None;
        let mut named: Option<&crate::message::warp::WarpPoint> = None;
        for point in points {
            if !self.admits(point, &flag)
                || distance(point.x, point.y, cursor) >= f32::from(point.radius)
            {
                continue;
            }
            if point.map == self.current_map {
                current = Some(point);
            }
            if point.kind == 2 {
                named = Some(point);
            } else if point.kind == 3 && named.is_none_or(|held| held.kind != 2) {
                named = Some(point);
            }
        }
        let current = current.filter(|point| point.map != 0);
        let named = named.filter(|point| point.map != 0);
        self.on_current = false;
        self.hover = match (named, current) {
            (Some(named), Some(current)) if named.kind == 2 => {
                self.on_current = true;
                let apart = distance(
                    named.x,
                    named.y,
                    [f32::from(current.x), f32::from(current.y)],
                );
                Some(MapHover::from_point(if apart < f32::from(current.radius) {
                    named
                } else {
                    current
                }))
            }
            (_, Some(current)) => {
                self.on_current = true;
                Some(MapHover::from_point(current))
            }
            (Some(named), None) => {
                let map = u32::from(named.map);
                let unvisited = match named.map {
                    1..=0xDD => Some(6999 + map),
                    0x3E9..=0x475 => Some(3791 + map),
                    0x7D1..=0x885 => Some(5219 + map),
                    _ => None,
                };
                (!unvisited.is_some_and(&flag)).then(|| MapHover::from_point(named))
            }
            (None, None) => None,
        };
        if let Some(hover) = self.hover
            && hover.kind == 2
            && hover.map != old
        {
            self.start_move(hover.position, crate::message::warp::HOVER_MOVE_FRAMES);
        }
    }

    #[must_use]
    pub fn name(&self) -> Option<MapName> {
        let hover = self.hover.filter(|hover| hover.map != 0)?;
        if hover.kind == 0 || self.on_current {
            Some(MapName::Field(self.field_map))
        } else {
            (hover.map < 3000).then_some(MapName::Point(hover.map))
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CampItemsFocus {
    Tabs,
    List,
    Action,
    Count,
    LastAsk,
    AskResult,
    CountResult,
    ActionResult,
    Use,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampItemsAction {
    pub facts: super::camp_item_actions::CampItemActions,
    pub use_source: Option<super::camp_item_use::CampUseSelection>,
    /// Action cursor userdata 1 is Use and userdata 2 is Discard.
    pub selected: u8,
    pub count: u8,

    pub step: u8,
    /// LastAsk starts at No (userdata 2).
    pub ask_yes: bool,
    /// 1=No, 2=Yes, consumed by the next parent Work.
    pub result: u8,
    action_clock_bits: u32,
    count_clock_bits: u32,
    ask_clock_bits: u32,
    /// Current Count PAF: entry370 or directional374/376/378/380.
    pub count_paf: u16,
}

/// An item action window deleted with its exit PAF still playing: the action
/// (PAF90), its count (PAF372) or the count's last ask (PAF94).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampItemsWindowExit {
    pub window: CampItemsAction,
    /// The count's list row object: the selected row less the first shown.
    pub row: usize,
    clock_bits: u32,
}

impl CampItemsWindowExit {
    #[must_use]
    pub fn new(window: CampItemsAction, row: usize) -> Self {
        Self {
            window,
            row,
            clock_bits: 0.0f32.to_bits(),
        }
    }
    #[must_use]
    pub fn clock(&self) -> f32 {
        f32::from_bits(self.clock_bits)
    }
}

/// The item action windows still playing their exits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CampItemsActionExits {
    pub action: Option<CampItemsWindowExit>,
    pub count: Option<CampItemsWindowExit>,
    pub ask: Option<CampItemsWindowExit>,
}

impl CampItemsActionExits {
    pub const ACTION_FRAMES: f32 = 9.0;
    pub const COUNT_FRAMES: f32 = 11.0;
    pub const ASK_FRAMES: f32 = 9.0;
    fn tick(&mut self, delta: f32) {
        for (slot, frames) in [
            (&mut self.action, Self::ACTION_FRAMES),
            (&mut self.count, Self::COUNT_FRAMES),
            (&mut self.ask, Self::ASK_FRAMES),
        ] {
            if let Some(exit) = slot.as_mut() {
                exit.clock_bits = (exit.clock() + delta).to_bits();
                if exit.clock() >= frames {
                    *slot = None;
                }
            }
        }
    }
    fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        for exit in [self.action, self.count, self.ask] {
            fold(exit.map_or(u32::MAX, |exit| exit.clock_bits));
        }
    }
}

impl CampItemsAction {
    pub fn new(facts: super::camp_item_actions::CampItemActions) -> Self {
        Self {
            facts,
            use_source: None,
            selected: 1,
            count: 1,
            step: 1,
            ask_yes: false,
            result: 0,
            action_clock_bits: 0.0f32.to_bits(),
            count_clock_bits: 0.0f32.to_bits(),
            ask_clock_bits: 0.0f32.to_bits(),
            count_paf: 370,
        }
    }
    #[must_use]
    pub fn action_clock(&self) -> f32 {
        f32::from_bits(self.action_clock_bits)
    }
    #[must_use]
    pub fn count_clock(&self) -> f32 {
        f32::from_bits(self.count_clock_bits)
    }
    #[must_use]
    pub fn ask_clock(&self) -> f32 {
        f32::from_bits(self.ask_clock_bits)
    }
    #[must_use]
    pub fn ask_moving(&self) -> bool {
        self.ask_clock() < 9.0
    }
    #[must_use]
    pub fn count_moving(&self) -> bool {
        self.count_clock() < if self.count_paf == 370 { 11.0 } else { 7.0 }
    }
    fn tick_animation(&mut self, focus: CampItemsFocus, sync: f32) {
        let delta = sync.max(0.0);
        match focus {
            CampItemsFocus::Action => {
                self.action_clock_bits = (self.action_clock() + delta).min(9.0).to_bits()
            }
            CampItemsFocus::Count => {
                self.count_clock_bits = (self.count_clock() + delta)
                    .min(if self.count_paf == 370 { 11.0 } else { 7.0 })
                    .to_bits()
            }
            CampItemsFocus::LastAsk => {
                self.ask_clock_bits = (self.ask_clock() + delta).min(9.0).to_bits()
            }
            _ => {}
        }
    }
    /// Action PAF86 cursor points are userdata1 Use and userdata2 Discard.
    pub fn select_action(&mut self, discard: bool) {
        self.selected = if discard { 2 } else { 1 };
    }

    /// A held direction stops at the end, a fresh press wraps. Every push past
    /// that guard replays the arrow PAF and plays Cursor, even when a quantity
    /// of 1 wraps onto itself.
    pub fn adjust_count(&mut self, increment: bool, newly_pressed: bool) -> bool {
        let maximum = self.facts.quantity.max(1);
        let step = self.step;
        let edge = if increment { maximum } else { 1 };
        if self.count == edge && !newly_pressed {
            return false;
        }
        self.count = if increment {
            if self.count == maximum && newly_pressed {
                1
            } else {
                self.count.saturating_add(step).min(maximum)
            }
        } else if self.count == 1 && newly_pressed {
            maximum
        } else {
            self.count.saturating_sub(step).max(1)
        };
        self.count_paf = if increment { 374 } else { 376 };
        self.count_clock_bits = 0.0f32.to_bits();
        true
    }
    /// Returns whether the cursor moved to the other digit point.
    pub fn select_digit(&mut self, tens: bool) -> bool {
        let next = if tens { 10 } else { 1 };
        if self.step == next {
            return false;
        }
        self.step = next;
        self.count_paf = if tens { 380 } else { 378 };
        self.count_clock_bits = 0.0f32.to_bits();
        true
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        self.facts.fold_digest(fold);
        fold(u32::from(self.use_source.is_some()));
        if let Some(source) = self.use_source {
            source.fold_digest(fold);
        }
        for value in [
            self.selected,
            self.count,
            self.step,
            u8::from(self.ask_yes),
            self.result,
        ] {
            fold(u32::from(value));
        }
        fold(self.action_clock_bits);
        fold(self.count_clock_bits);
        fold(self.ask_clock_bits);
        fold(u32::from(self.count_paf));
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampItemDetail {
    pub item: u16,
    entry_clock_bits: u32,
    /// Which detail window this is, kept through its exit, so its Camp text
    /// stays its own.
    #[serde(default)]
    pub serial: u32,
}
impl CampItemDetail {
    #[must_use]
    pub fn entry_clock(&self) -> f32 {
        f32::from_bits(self.entry_clock_bits)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CampItemsTabView {
    /// A Catch not yet undone, before `anim`.
    pub caught: bool,
    /// A Hide not yet undone, before `anim`.
    pub hidden: bool,
    /// The last animation played and its clock.
    anim: Option<(u16, u32)>,
}

impl CampItemsTabView {
    #[must_use]
    pub fn anim(&self) -> Option<(u16, f32)> {
        self.anim.map(|(id, bits)| (id, f32::from_bits(bits)))
    }
    fn play(&mut self, id: u16) {
        if let Some((previous, _)) = self.anim {
            match previous {
                120 => self.caught = true,
                122 | 124 => self.caught = false,
                118 => self.hidden = true,
                116 => self.hidden = false,
                _ => {}
            }
        }
        self.anim = Some((id, 0.0f32.to_bits()));
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CampItemsView {
    /// The list's bank switch, PAF82 (to the special bank) or 84 (back).
    list_anim: Option<(u16, u32)>,
    pub tabs: [CampItemsTabView; 4],

    pub icons_armed: bool,

    icons_bits: Option<u32>,

    detail_exit: Option<(u16, u32)>,
    /// An older closing detail still in the window list when a newer one
    /// closes (the list's Square guard lets a detail open while one
    /// closes, and counts both).
    detail_exit_older: Option<(u16, u32)>,
    /// The exiting details' serials: [older, newer].
    detail_exit_serials: [u32; 2],
    /// Where each exiting detail's entry stood when it was deleted: its exit
    /// plays on from that pose. [older, newer].
    detail_exit_entries: [u32; 2],
}

impl CampItemsView {
    /// The exiting details' serials, in `detail_exits` order.
    #[must_use]
    pub fn detail_exit_serials(&self) -> [Option<u32>; 2] {
        [
            self.detail_exit_older.map(|_| self.detail_exit_serials[0]),
            self.detail_exit.map(|_| self.detail_exit_serials[1]),
        ]
    }
    #[must_use]
    pub fn list_anim(&self) -> Option<(u16, f32)> {
        self.list_anim.map(|(id, bits)| (id, f32::from_bits(bits)))
    }
    #[must_use]
    pub fn icons_clock(&self) -> Option<f32> {
        self.icons_bits.map(f32::from_bits)
    }
    #[must_use]
    pub fn detail_exit(&self) -> Option<(u16, f32)> {
        self.detail_exit
            .map(|(item, bits)| (item, f32::from_bits(bits)))
    }
    /// Every closing detail, older first.
    #[must_use]
    pub fn detail_exits(&self) -> [Option<(u16, f32)>; 2] {
        [self.detail_exit_older, self.detail_exit]
            .map(|exit| exit.map(|(item, bits)| (item, f32::from_bits(bits))))
    }
    /// Where each closing detail's entry stood, in `detail_exits` order.
    #[must_use]
    pub fn detail_exit_entries(&self) -> [f32; 2] {
        self.detail_exit_entries.map(f32::from_bits)
    }

    pub fn delete_icons(&mut self) {
        self.icons_armed = false;
        self.icons_bits = None;
    }
    pub fn play_tab(&mut self, tab: u8, id: u16) {
        if let Some(view) = self.tabs.get_mut(usize::from(tab)) {
            view.play(id);
        }
    }

    pub fn switch_bank(&mut self, special: bool) {
        self.list_anim = Some((if special { 82 } else { 84 }, 0.0f32.to_bits()));
        for tab in &mut self.tabs {
            tab.play(if special { 118 } else { 116 });
        }
    }
    fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        let pair = |value: Option<(u16, u32)>| {
            value.map_or([u32::MAX, 0], |(id, bits)| [u32::from(id), bits])
        };
        for word in pair(self.list_anim) {
            fold(word);
        }
        for tab in &self.tabs {
            fold(u32::from(tab.caught) | u32::from(tab.hidden) << 1);
            for word in pair(tab.anim) {
                fold(word);
            }
        }
        fold(u32::from(self.icons_armed));
        fold(self.icons_bits.unwrap_or(u32::MAX));
        for word in pair(self.detail_exit) {
            fold(word);
        }
        for word in pair(self.detail_exit_older) {
            fold(word);
        }
        for bits in self.detail_exit_entries {
            fold(bits);
        }
    }
    fn tick(&mut self, delta: f32, list_settled: bool) {
        let advance = |bits: &mut u32| *bits = (f32::from_bits(*bits) + delta).to_bits();
        if let Some((_, bits)) = self.list_anim.as_mut() {
            advance(bits);
        }
        for tab in &mut self.tabs {
            if let Some((_, bits)) = tab.anim.as_mut() {
                advance(bits);
            }
        }
        if let Some(bits) = self.icons_bits.as_mut() {
            advance(bits);
        }
        self.tick_detail_exits(delta);
        // List Work creates the icons once no list animation moves.
        let bank_moving = self
            .list_anim()
            .is_some_and(|(_, clock)| clock < ITEMS_BANK_ANIM_FRAMES);
        if self.icons_armed && self.icons_bits.is_none() && list_settled && !bank_moving {
            self.icons_bits = Some(0.0f32.to_bits());
        }
    }
    fn tick_detail_exits(&mut self, delta: f32) {
        for exit in [&mut self.detail_exit, &mut self.detail_exit_older] {
            if let Some((_, bits)) = exit.as_mut() {
                *bits = (f32::from_bits(*bits) + delta).to_bits();
            }
            if exit.is_some_and(|(_, bits)| f32::from_bits(bits) >= ITEMS_DETAIL_EXIT_FRAMES) {
                *exit = None;
            }
        }
    }
}

/// The Items page's windows once the return deleted them: each plays its exit
/// on from the pose it stood in, over Top, and goes when its exit ends.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampItemsClosing {
    pub child: crate::message::window_items::CampItemsChild,
    pub focus: Option<CampItemsFocus>,
    pub rows: Vec<crate::message::window_items::CampItemRow>,
    pub usage: (u16, u16),
    pub parent: Option<super::camp_items_parent::CampItemsParent>,
    /// Where the windows' entries stood.
    entry_bits: u32,
    /// The bank and tab animations, stopped where they stood.
    pub view: CampItemsView,
    clock_bits: u32,
}

impl CampItemsClosing {
    #[must_use]
    pub fn entry_clock(&self) -> f32 {
        f32::from_bits(self.entry_bits)
    }
    /// The exits' clock.
    #[must_use]
    pub fn clock(&self) -> f32 {
        f32::from_bits(self.clock_bits)
    }
    #[must_use]
    pub fn back_live(&self) -> bool {
        self.clock() < ITEMS_BACK_EXIT_FRAMES
    }
    #[must_use]
    pub fn list_live(&self) -> bool {
        self.clock() < ITEMS_LIST_EXIT_FRAMES
    }
    #[must_use]
    pub fn info_live(&self) -> bool {
        self.clock() < ITEMS_INFO_EXIT_FRAMES
    }
    #[must_use]
    pub fn tabs_live(&self) -> bool {
        self.clock() < ITEMS_TAB_EXIT_FRAMES
    }
    /// Every exit has played out.
    #[must_use]
    pub fn closed(&self) -> bool {
        !(self.back_live() || self.list_live() || self.info_live() || self.tabs_live())
    }
    fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        self.child.fold_digest(fold);
        fold(self.focus.map_or(u32::MAX, |focus| focus as u32));
        fold(self.rows.len() as u32);
        for row in &self.rows {
            fold(u32::from(row.item));
            fold(u32::from(row.quantity));
            fold(u32::from(row.equipped));
        }
        fold(u32::from(self.usage.0) | u32::from(self.usage.1) << 16);
        fold(u32::from(self.parent.is_some()));
        if let Some(parent) = &self.parent {
            parent.fold_digest(fold);
        }
        fold(self.entry_bits);
        self.view.fold_digest(fold);
        fold(self.clock_bits);
    }
}

/// The Items exits: the back window's, PAF130, runs four frames; the list's
/// (PAF74), the simple info's (PAF102) and each tab's (PAF114) nine.
pub const ITEMS_BACK_EXIT_FRAMES: f32 = 4.0;
pub const ITEMS_LIST_EXIT_FRAMES: f32 = 9.0;
pub const ITEMS_INFO_EXIT_FRAMES: f32 = 9.0;
pub const ITEMS_TAB_EXIT_FRAMES: f32 = 9.0;

pub const ITEMS_DETAIL_EXIT_FRAMES: f32 = 9.0;
/// The status controller's exit, PAF 286, runs four frames.
pub const STATUS_CONTROLLER_EXIT_FRAMES: f32 = 4.0;
/// The Items list's entry, PAF72, runs nine frames.
pub const ITEMS_LIST_ANIM_FRAMES: f32 = 9.0;
/// The list's bank switch, PAF82 or 84, runs seven frames; the list takes no
/// push while it moves.
pub const ITEMS_BANK_ANIM_FRAMES: f32 = 7.0;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CampRowPhase {
    #[default]
    Unregistered,

    Set,

    Clear,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CampRowPoint {
    pub phase: CampRowPhase,
    clock_bits: u32,
}
impl CampRowPoint {
    #[must_use]
    pub fn clock(self) -> f32 {
        f32::from_bits(self.clock_bits)
    }
}

/// How far the Save/Load choice draws from PAF5 member 86's authored place
/// (where Use/Discard opens): straight down, so it overlaps the tag column
/// as Use/Discard does, its lower option level with the Load row.
/// The drawing and the cursor stop both add it, before the member's 16:9
/// alias.
pub const CAMP_SAVE_LOAD_CHOICE_SHIFT: [i16; 2] = [0, 154];

/// Frames of PAF5 member 88, the choice window's entry.
pub const CAMP_SAVE_LOAD_CHOICE_FRAMES: f32 = 9.0;

/// Mod feature `camp-save`: the small window the Load row opens, offering
/// Save and Load. It is the Items page's Use/Discard window (PAF5 member 86
/// with entry 88) with the save screen's two titles, and reads the pad as
/// the item action window does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampSaveLoadChoice {
    /// 1 is Save (object 3), 2 is Load (object 5).
    pub selected: u8,
    clock_bits: u32,
}

impl Default for CampSaveLoadChoice {
    fn default() -> Self {
        Self::new()
    }
}

impl CampSaveLoadChoice {
    /// A new window, its cursor on Save.
    #[must_use]
    pub fn new() -> Self {
        Self {
            selected: 1,
            clock_bits: 0.0f32.to_bits(),
        }
    }

    /// The entry animation's clock, 0 to 9.
    #[must_use]
    pub fn clock(&self) -> f32 {
        f32::from_bits(self.clock_bits)
    }

    /// Whether Load is selected.
    #[must_use]
    pub fn load(&self) -> bool {
        self.selected == 2
    }

    /// Up selects Save and Down selects Load; neither wraps. Returns whether
    /// the cursor moved.
    pub fn select(&mut self, load: bool) -> bool {
        let next = if load { 2 } else { 1 };
        let moved = self.selected != next;
        self.selected = next;
        moved
    }

    fn tick(&mut self, delta: f32) {
        self.clock_bits = (self.clock() + delta)
            .min(CAMP_SAVE_LOAD_CHOICE_FRAMES)
            .to_bits();
    }
}

/// Camp top-menu dispatch maps the child classes the source names;
/// Save/load/settings are typed pending requests for the code that handles them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CampRequest {
    Tag(u8),
    Save,
    Load,
    Settings,
    Exit,
}

/// Host-run settings child opened from the camp top menu. The request
/// remains live until its matching completion; it never replaces camp state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampSettingsRequest {
    pub sequence: u64,
    pub opened_tick: u64,
}

/// The Camp config loop retains the parent while its fade and child run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CampSettingsStage {
    FadingOut,
    Active,
    Reinitializing,
    Returning,
}

/// The two explicit ways to finish settings. Both return to camp; the host's
/// New Game caller uses these outcomes separately to start or cancel setup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CampSettingsOutcome {
    End,
    Back,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NativeVibrationOption {
    pub enabled: bool,
    /// One accepted option confirmation, separate from changing the bit.
    pub confirmation: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampSettingsCompletion {
    pub request: CampSettingsRequest,
    pub outcome: CampSettingsOutcome,
    pub vibration: Option<NativeVibrationOption>,
    pub battle_camera_homing: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FriendsDictionaryWrapper {
    /// Wrapper constructed after the black fade held (camp windows cleared).
    pub constructed: bool,

    pub state: i8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StatusPartyCursor {
    pub selected: u8,
    pub count: u8,
    pub returning: bool,

    pub previous: Option<u8>,

    entry_clock_bits: u32,

    selection_clock_bits: u32,
}

impl StatusPartyCursor {
    #[must_use]
    pub fn entry_clock(&self) -> f32 {
        f32::from_bits(self.entry_clock_bits)
    }
    #[must_use]
    pub fn selection_clock(&self) -> f32 {
        f32::from_bits(self.selection_clock_bits)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StatusPersonalChild {
    pub info: super::camp_personal_info::PersonalInfo,

    pub volty: Option<PersonalVolty>,
    /// Nested attack editing (Cross on a Tec row, current hero only).
    pub tec: Option<PersonalTec>,
    /// Mod feature `kh2-combo`: the Abilities screen, opened from point 13.
    #[serde(default)]
    pub abilities: Option<super::camp_abilities::CampAbilities>,
    /// Mod feature `kh2-combo`: the Customize screen, opened from point 12.
    #[serde(default)]
    pub customize: Option<super::camp_customize::CampCustomize>,
    pub equipment: Option<super::camp_equipment::PersonalEquipment>,
    pub list: Option<super::camp_status_lists::PersonalList>,

    pub switch_target: Option<PersonalSection>,

    sections_exit_bits: Option<u32>,

    sections_rebuild_bits: Option<u32>,

    pub rebuilt_target: Option<PersonalSection>,

    pub rebuild_countdown: i8,
    pub character: u16,
    pub party_index: u8,
    pub returning: bool,

    pub command_page: u8,
    pub command_scroll: u8,
    entry_clock_bits: u32,
    /// The controller's focus: cursor point userdata 1..13 (init seeds 1).
    pub focus: u8,
    /// Pushing LEFT writes the current row into u1/u2's right link.
    pub remembered_right: [Option<u8>; 2],

    focus_move_bits: u32,
    /// The character tag's face swap after L1/R1.
    #[serde(default)]
    pub face_change: Option<TagFaceChange>,
}

/// The character tag plays 0x38, then the out animation, then the in
/// animation with the new face, then 0x38 again; each waits for the last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TagFaceChange {
    /// The face shown until the in animation starts.
    pub shown_character: u16,
    pub shown_style: u8,
    /// The shown member leads: the Leader mark follows the shown face.
    #[serde(default)]
    pub shown_leader: bool,
    /// L1 plays the reverse pair.
    reverse: bool,
    step: u8,
    pub animation: u16,
    clock_bits: u32,
}

impl TagFaceChange {
    #[must_use]
    pub fn new(shown_character: u16, shown_style: u8, shown_leader: bool, reverse: bool) -> Self {
        Self {
            shown_character,
            shown_style,
            shown_leader,
            reverse,
            step: 1,
            animation: 0x38,
            clock_bits: 0,
        }
    }
    #[must_use]
    pub fn clock(&self) -> f32 {
        f32::from_bits(self.clock_bits)
    }
    /// True once the new face is shown.
    #[must_use]
    pub fn swapped(&self) -> bool {
        self.step >= 3
    }
    /// The animation that ran before the playing one: an in animation plays
    /// over the pose its out animation left.
    #[must_use]
    pub fn preceding(&self) -> Option<u16> {
        match self.animation {
            0x3e => Some(0x40),
            0x3a => Some(0x3c),
            _ => None,
        }
    }
    /// One Run: once the playing animation has ended the next one starts.
    /// False when the final 0x38 has ended.
    pub fn run(&mut self, sync: f32, length: impl Fn(u16) -> Option<f32>) -> bool {
        let clock = self.clock() + sync.max(0.0);
        if clock < length(self.animation).unwrap_or(0.0) {
            self.clock_bits = clock.to_bits();
            return true;
        }
        self.animation = match self.step {
            1 => {
                if self.reverse {
                    0x3c
                } else {
                    0x40
                }
            }
            2 => {
                if self.reverse {
                    0x3a
                } else {
                    0x3e
                }
            }
            3 => 0x38,
            _ => return false,
        };
        self.step += 1;
        self.clock_bits = 0;
        true
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PersonalSection {
    Skills,
    Equipment,
    Tec,
    Commands,
    Volty,
    /// Mod feature `kh2-combo`: every section makes way for the Abilities
    /// or Customize screen.
    Abilities,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PersonalTec {
    pub edit: super::camp_personal::TecEdit,
    /// List cursor userdata 0..=10.
    pub row: u8,
    /// Decide or a technique underflow clears it.
    pub list_working: bool,
    list_bits: u32,
    list_exit_bits: Option<u32>,
    row_move_bits: u32,
    /// The list's cursor moved since it opened: the first cursor move rewrites
    /// the simple info, which its init made with technique 0.
    #[serde(default)]
    pub info_moved: bool,
}

impl PersonalTec {
    #[must_use]
    pub fn list_clock(&self) -> f32 {
        f32::from_bits(self.list_bits)
    }
    #[must_use]
    pub fn list_exit_clock(&self) -> Option<f32> {
        self.list_exit_bits.map(f32::from_bits)
    }
    #[must_use]
    pub fn row_move(&self) -> f32 {
        f32::from_bits(self.row_move_bits)
    }
    #[must_use]
    pub fn accepts_input(&self) -> bool {
        self.list_working && self.row_move() <= 0.0
    }

    pub fn move_row(&mut self, down: bool) {
        self.row = if down {
            (self.row + 1) % 11
        } else {
            (self.row + 10) % 11
        };
        self.row_move_bits = 6.0f32.to_bits();
        self.info_moved = true;
    }

    /// The technique simple info's technique for the list's info panel: 0 until
    /// the cursor first moves (init's update), then an available row gives the
    /// row; else, for the current character the list belongs to, -1.
    #[must_use]
    pub fn info_technique(&self, available: impl Fn(u8) -> bool) -> Option<u8> {
        if !self.info_moved {
            return Some(0);
        }
        available(self.row).then_some(self.row)
    }

    pub fn after_add(&mut self) {
        if self.edit.remaining() & 0xff == 0 || self.edit.count == 5 {
            self.row = 10;
        }
    }
}

/// Every Personal section's entry, exit, and Volty's lift/drop PAF is nine
/// frames (PAF172/174, 192/194, 212/214, 216/218, 292/294, 202/204).
pub const PERSONAL_ANIM_FRAMES: f32 = 9.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PersonalVolty {
    /// Cursor row userdata, 1 or 2.
    pub row: u8,
    lift_bits: u32,
    drop_bits: Option<u32>,

    row_move_bits: u32,
}

impl PersonalVolty {
    #[must_use]
    pub fn lift_clock(&self) -> f32 {
        f32::from_bits(self.lift_bits)
    }
    #[must_use]
    pub fn drop_clock(&self) -> Option<f32> {
        self.drop_bits.map(f32::from_bits)
    }
    #[must_use]
    pub fn row_move(&self) -> f32 {
        f32::from_bits(self.row_move_bits)
    }
    /// Button pushes are handled only while no PAF moves and the cursor is settled.
    #[must_use]
    pub fn accepts_input(&self) -> bool {
        self.lift_clock() >= PERSONAL_ANIM_FRAMES
            && self.drop_bits.is_none()
            && self.row_move() <= 0.0
    }
}

impl StatusPersonalChild {
    pub fn open_list(&mut self, list: super::camp_status_lists::PersonalList) {
        self.switch_target = Some(if list.skills {
            PersonalSection::Skills
        } else {
            PersonalSection::Commands
        });
        self.list = Some(list);
        self.sections_exit_bits = Some(0);
        self.sections_rebuild_bits = None;
    }
    pub fn open_equipment(&mut self, list: super::camp_equipment::PersonalEquipment) {
        self.equipment = Some(list);
        self.switch_target = Some(PersonalSection::Equipment);
        self.sections_exit_bits = Some(0);
        self.sections_rebuild_bits = None;
    }
    /// True on the Run the equipment list closes.
    pub fn run_equipment_work(&mut self) -> bool {
        if let Some(list) = self.equipment.as_mut() {
            if !list.working && list.exit_bits.is_none() {
                list.exit_bits = Some(0);
                if self.rebuild_countdown < 0 {
                    self.rebuild_countdown = 2;
                }
                return true;
            }
        }
        false
    }

    pub fn open_tec(&mut self, edit: super::camp_personal::TecEdit) -> bool {
        if self.tec.is_some()
            || self.volty.is_some()
            || self.abilities.is_some()
            || self.customize.is_some()
        {
            return false;
        }
        self.tec = Some(PersonalTec {
            edit,
            row: 0,
            list_working: true,
            list_bits: 0.0f32.to_bits(),
            list_exit_bits: None,
            row_move_bits: 0.0f32.to_bits(),
            info_moved: false,
        });
        self.switch_target = Some(PersonalSection::Tec);
        self.sections_exit_bits = Some(0.0f32.to_bits());
        self.sections_rebuild_bits = None;
        true
    }

    pub fn run_tec_work(&mut self) -> bool {
        let Some(tec) = self.tec.as_mut() else {
            return false;
        };
        if tec.list_working || tec.list_exit_bits.is_some() {
            return false;
        }
        tec.list_exit_bits = Some(0.0f32.to_bits());
        if self.rebuild_countdown < 0 {
            self.rebuild_countdown = 2;
        }
        true
    }

    #[must_use]
    pub fn section_exit_clock(&self, section: PersonalSection) -> Option<f32> {
        match self.switch_target {
            Some(target) if target != section => self.sections_exit_clock(),
            _ => None,
        }
    }

    /// Point 13 with a Keyblade: the sections leave as for the attack list
    /// and the Abilities screen enters, editing `current` within what Jack
    /// owns (`owned`).
    pub fn open_abilities(
        &mut self,
        current: &crate::combat::kh2_abilities::Abilities,
        owned: &crate::combat::kh2_progress::Owned,
    ) -> bool {
        if self.abilities.is_some()
            || self.volty.is_some()
            || self.tec.is_some()
            || self.customize.is_some()
        {
            return false;
        }
        self.abilities = Some(super::camp_abilities::CampAbilities::new(
            current,
            &owned.abilities,
            owned.ap,
        ));
        self.switch_target = Some(PersonalSection::Abilities);
        self.sections_exit_bits = Some(0.0f32.to_bits());
        self.sections_rebuild_bits = None;
        true
    }

    /// Cancel on the Abilities screen: it plays its exit and the sections
    /// come back as after the attack list.
    pub fn close_abilities(&mut self) -> bool {
        let Some(screen) = self.abilities.as_mut() else {
            return false;
        };
        if !screen.begin_exit() {
            return false;
        }
        if self.rebuild_countdown < 0 {
            self.rebuild_countdown = 2;
        }
        true
    }

    /// Point 12 with a Keyblade: the sections leave as for the Abilities
    /// screen and the Customize screen enters, editing `current`.
    pub fn open_customize(&mut self, current: &crate::combat::kh2_shortcuts::Shortcuts) -> bool {
        if self.customize.is_some()
            || self.abilities.is_some()
            || self.volty.is_some()
            || self.tec.is_some()
        {
            return false;
        }
        self.customize = Some(super::camp_customize::CampCustomize::new(current));
        self.switch_target = Some(PersonalSection::Abilities);
        self.sections_exit_bits = Some(0.0f32.to_bits());
        self.sections_rebuild_bits = None;
        true
    }

    /// Cancel on the Customize screen: it plays its exit and the sections
    /// come back.
    pub fn close_customize(&mut self) -> bool {
        let Some(screen) = self.customize.as_mut() else {
            return false;
        };
        if !screen.begin_exit() {
            return false;
        }
        if self.rebuild_countdown < 0 {
            self.rebuild_countdown = 2;
        }
        true
    }

    pub fn open_volty(&mut self) -> bool {
        if self.volty.is_some()
            || self.tec.is_some()
            || self.abilities.is_some()
            || self.customize.is_some()
        {
            return false;
        }
        self.switch_target = Some(PersonalSection::Volty);
        self.volty = Some(PersonalVolty {
            row: 1,
            lift_bits: 0.0f32.to_bits(),
            drop_bits: None,
            row_move_bits: 0.0f32.to_bits(),
        });
        self.sections_exit_bits = Some(0.0f32.to_bits());
        self.sections_rebuild_bits = None;
        true
    }

    pub fn close_volty(&mut self) {
        if let Some(volty) = self.volty.as_mut() {
            volty.drop_bits = Some(0.0f32.to_bits());
        }
        if self.rebuild_countdown < 0 {
            self.rebuild_countdown = 2;
        }
    }
    /// UP/DOWN over the linked rows; row 2 exists only for the hero.
    pub fn move_volty_row(&mut self, down: bool, second_row: bool) {
        if let Some(volty) = self.volty.as_mut() {
            let next = match (volty.row, down) {
                (1, true) if second_row => 2,
                (2, false) => 1,
                (row, _) => row,
            };
            if next != volty.row {
                volty.row = next;
                volty.row_move_bits = 6.0f32.to_bits();
            }
        }
    }

    pub fn run_rebuild(&mut self) {
        if self.rebuild_countdown == 0 {
            self.sections_exit_bits = None;
            self.sections_rebuild_bits = Some(0.0f32.to_bits());

            self.rebuilt_target = self.switch_target.take();
        }
        if self.rebuild_countdown >= 0 {
            self.rebuild_countdown -= 1;
        }
    }
    #[must_use]
    pub fn sections_exit_clock(&self) -> Option<f32> {
        self.sections_exit_bits.map(f32::from_bits)
    }
    #[must_use]
    pub fn sections_rebuild_clock(&self) -> Option<f32> {
        self.sections_rebuild_bits.map(f32::from_bits)
    }
    #[must_use]
    pub fn focus_move(&self) -> f32 {
        f32::from_bits(self.focus_move_bits)
    }
    /// Move the focus with the six-frame cursor motion.
    pub fn move_focus(&mut self, focus: u8) {
        if focus != self.focus {
            self.focus = focus;
            self.focus_move_bits = 6.0f32.to_bits();
        }
    }
    /// Updating personal data rebuilds every cursor point, dropping the right
    /// links a LEFT push stored; a focus no longer among the points settles on
    /// a lower one and is handed to the second rebuild, which moves the cursor
    /// there over six frames.
    pub fn reflect_cursor_points(&mut self, points: &[u8]) {
        self.remembered_right = [None; 2];
        self.move_focus(super::camp_personal::personal_focus_settle(
            points, self.focus,
        ));
    }

    pub fn change_character(&mut self, party_index: u8, character: u16) {
        self.party_index = party_index;
        self.character = character;
        self.remembered_right = [None; 2];
        self.focus_move_bits = 0.0f32.to_bits();
    }
    #[must_use]
    pub fn entry_clock(&self) -> f32 {
        f32::from_bits(self.entry_clock_bits)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CampSound {
    Ok,

    Cancel,

    Warning,

    Cursor,

    WinMove,

    BookOpen,
    /// The grow-item sound.
    GrowItem,
    UseItem,
    /// The orderly sound: the Items sort.
    Orderly,
}

impl CampSound {
    #[must_use]
    pub const fn id(self) -> u32 {
        match self {
            Self::Ok | Self::BookOpen => 1,
            Self::Cancel => 2,
            Self::Warning => 3,
            Self::Cursor => 0,
            Self::WinMove => 15,
            Self::Orderly => 8,
            Self::GrowItem => 18,
            Self::UseItem => 94,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CampCursorPoint {
    /// The top screen's six rows (object 3 of PAF20..30).
    TopTag(u8),

    StatusCard(u8),

    Personal(u8),
    /// Nested Volty rows 1/2 (objects 7/9).
    Volty(u8),

    TecRow(u8),
    EquipmentRow(u8),
    SkillRow(u8),
    CommandRow(u8),
    /// Items list row by its visible (viewport) index.
    ItemsRow(u8),
    /// Items category tab 0..3.
    ItemsTab(u8),
    ItemsAction(u8),
    ItemsCount(u8),
    ItemsAsk(u8),
    ItemsUseCard(u8),
    ItemsUseAll,
    ItemsUseAsk(u8),
    LinkNavi(u8),
    LinkList(u8),
    LinkRank(u8),
    /// The Save/Load choice (mod feature `camp-save`): 1 Save, 2 Load.
    TopSaveLoad(u8),
    /// A shown row of the Abilities screen (mod feature `kh2-combo`).
    AbilityRow(u8),
    /// A slot row of the Customize screen (mod feature `kh2-combo`).
    ShortcutRow(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampCursorMove {
    /// The point the cursor left; `None` places it directly.
    pub from: Option<CampCursorPoint>,
    pub to: CampCursorPoint,
    /// Camp cursor frame the move started on.
    start_bits: u32,
}

impl CampCursorMove {
    /// A move record as `track_cursor` makes it (fixtures and tests).
    #[must_use]
    pub fn for_test(from: Option<CampCursorPoint>, to: CampCursorPoint, start: f32) -> Self {
        Self {
            from,
            to,
            start_bits: start.to_bits(),
        }
    }
    #[must_use]
    pub fn start(&self) -> f32 {
        f32::from_bits(self.start_bits)
    }
}

fn cursor_point_word(point: CampCursorPoint) -> u32 {
    let (kind, value) = match point {
        CampCursorPoint::TopTag(value) => (0, value),
        CampCursorPoint::StatusCard(value) => (1, value),
        CampCursorPoint::Personal(value) => (2, value),
        CampCursorPoint::Volty(value) => (3, value),
        CampCursorPoint::TecRow(value) => (4, value),
        CampCursorPoint::EquipmentRow(value) => (7, value),
        CampCursorPoint::SkillRow(value) => (14, value),
        CampCursorPoint::CommandRow(value) => (15, value),
        CampCursorPoint::ItemsRow(value) => (5, value),
        CampCursorPoint::ItemsTab(value) => (6, value),
        CampCursorPoint::ItemsAction(value) => (8, value),
        CampCursorPoint::ItemsCount(value) => (9, value),
        CampCursorPoint::ItemsAsk(value) => (10, value),
        CampCursorPoint::LinkNavi(value) => (11, value),
        CampCursorPoint::LinkList(value) => (12, value),
        CampCursorPoint::LinkRank(value) => (13, value),
        CampCursorPoint::ItemsUseCard(value) => (16, value),
        CampCursorPoint::ItemsUseAll => (17, 0),
        CampCursorPoint::ItemsUseAsk(value) => (18, value),
        CampCursorPoint::TopSaveLoad(value) => (19, value),
        CampCursorPoint::AbilityRow(value) => (20, value),
        CampCursorPoint::ShortcutRow(value) => (21, value),
    };
    (kind << 8) | u32::from(value)
}

pub const CAMP_CURSOR_MOVE_FRAMES: f32 = 6.0;

pub const CAMP_CURSOR_TRAIL_FRAMES: u32 = 19;

pub const CAMP_IDLE_START_FRAMES: f32 = 300.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampCtrlInfo {
    /// PAF350 sequence clock, from Setup.
    clock_bits: u32,

    exit_bits: Option<u32>,
    /// Circle confirmed when the bar opened ([`crate::pad::circle_confirms`]);
    /// its prompts show the buttons so.
    #[serde(default)]
    circle_confirms: bool,
}

impl CampCtrlInfo {
    #[must_use]
    pub fn clock(&self) -> f32 {
        f32::from_bits(self.clock_bits)
    }
    #[must_use]
    pub fn circle_confirms(&self) -> bool {
        self.circle_confirms
    }
    #[must_use]
    pub fn exit_clock(&self) -> Option<f32> {
        self.exit_bits.map(f32::from_bits)
    }
}

#[serde_with::serde_as]
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CampMenu {
    /// Mode 3 ordinary camp. Mode 4 uses a distinct map-camp owner.
    pub kind: u8,
    pub selection: u8,

    pub tag_states: [Option<u8>; 6],

    pub row_points: [CampRowPoint; 6],
    pub row_points_initialized: bool,

    pub top_row_windows: [Option<super::camp_paf_window::CampPafWindow>; 6],
    pub(crate) top_row_requests: Vec<super::camp_paf_window::RowAnimationRequest>,
    top_row_focus: Option<u8>,
    pub party_card_windows: [Option<super::camp_paf_window::CampPafWindow>; 4],
    pub(crate) party_card_requests: Vec<super::camp_paf_window::PartyCardRequest>,
    pub(crate) party_cards_deleted: bool,
    /// Kept list selection versus the provider's camp selection.
    pub(crate) party_card_selection: u8,
    party_provider_selection: u8,
    status_personal_request: Option<u16>,
    /// Config flag 220 hides top tags 4 and 6 while the top screen initializes.
    pub hide_special_tags: Option<bool>,
    pub active: bool,
    /// The Camp saves the entire pause byte during its init state.
    pub(crate) saved_pause_byte: Option<u8>,
    pub page: CampPage,
    pub exit_stage: u8,
    /// The second exit refreshes the configured hero exactly once, then waits
    /// for all hero attachment statuses 1..3 to finish.
    pub(crate) battle_equipment_refreshed: bool,
    pub status_party: Option<StatusPartyCursor>,
    pub status_personal: Option<StatusPersonalChild>,
    pub link: Option<crate::message::window_link::LinkState>,
    pub items: Option<crate::message::window_items::CampItemsChild>,
    pub items_focus: Option<CampItemsFocus>,
    pub items_action: Option<CampItemsAction>,
    pub items_action_exits: CampItemsActionExits,
    pub items_use: Option<super::camp_item_use::CampItemUse>,
    pub items_use_provider: Option<super::camp_item_use::CampUseProvider>,
    pub items_use_sequence: u64,
    pub items_detail: Option<CampItemDetail>,
    /// The item action window's Read path and its book view.
    pub items_book: Option<super::camp_book::CampBook>,
    /// Set by a last-ask Yes, cleared when the list deletes the action child
    /// and by the loading state. The update skips the Triangle exit while it is
    /// set.
    pub no_exit_shortcut: bool,
    pub items_rows: Option<Vec<crate::message::window_items::CampItemRow>>,

    pub items_normal_usage: Option<(u16, u16)>,
    pub items_parent: Option<super::camp_items_parent::CampItemsParent>,

    items_list_clock_bits: u32,

    pub items_view: CampItemsView,
    /// A deleted Items page still playing its windows' exits.
    #[serde(default)]
    pub items_closing: Option<CampItemsClosing>,
    pub personal_facts: Option<super::camp_personal::CampPersonalPresentation>,
    /// Tag 4 Friends dictionary wrapper while `page == Dictionary`.
    pub dictionary: Option<FriendsDictionaryWrapper>,
    /// Mode 4 map camp state.
    pub map: Option<MapCamp>,
    /// The map camp region's OtherData 8 records and name RMF.
    #[serde_as(as = "Option<crate::snapshot::Shared>")]
    pub map_region: Option<std::sync::Arc<crate::message::warp::WarpRegion>>,
    /// Top entry elapsed: card254 duration19, row32 duration6, HUD508/14 duration4.
    entry_clock_bits: u32,
    /// Cursor move PAF36 duration6, reset on a changed tag.
    selection_clock_bits: u32,

    child_rows_clock_bits: u32,

    party_back_clock_bits: u32,
    /// The status controller's exit (PAF 286) after a Cross into Items or
    /// Link deleted it: its clock while it plays.
    party_back_exit_bits: Option<u32>,
    pub request: Option<CampRequest>,
    /// Mod feature `camp-save`: the Save/Load choice the Load row opened.
    pub save_load_choice: Option<CampSaveLoadChoice>,
    pub settings_request: Option<CampSettingsRequest>,
    pub settings_stage: Option<CampSettingsStage>,
    settings_sequence: u64,
    pub settings_release_pending: bool,
    /// The save screen is open over the camp the load loop cleared.
    pub load_started: bool,
    pub load_wait_bits: u32,

    idle_clock_bits: u32,

    pub ctrl_info: Option<CampCtrlInfo>,

    pub ctrl_info_exit: Option<CampCtrlInfo>,
    /// Frames of sync since the camp cursor was created.
    cursor_frame_bits: u32,
    /// Logical cursor moves; actual coordinates/history are kept below.
    pub cursor_moves: [Option<CampCursorMove>; 4],
    pub native_cursor: crate::cursor_orbit::CampCursor,
    /// The Camp windows' messages on the shared text pool.
    #[serde(default)]
    pub text: CampText,
}

/// The party card's text objects: object 10 the name, object 14 the skill name.
pub const CARD_NAME_TEXT: usize = 10;
pub const CARD_SKILL_TEXT: usize = 14;

/// A kept Camp window that makes message-object text.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
pub enum CampWindowKey {
    /// The character status window of party card slot `n`.
    Card(u8),
    /// The control-info window (the idle control guide).
    CtrlInfo,
    /// The guide window playing its exit until deleted.
    CtrlInfoExit,
    /// The Personal page's status window.
    PersonalStatus,
    /// The Personal page's ability rows.
    ChrAbility,
    /// The Personal page's one-line description.
    ChrSInfo,
    /// The description window playing its exit.
    ChrSInfoExit,
    /// The Personal page's equipment detail (open or exiting).
    PersonalDetail,
    /// An older Personal detail still playing its exit.
    PersonalDetailClosing,
    /// The skill list's simple info.
    SkillSimpleInfo,
    /// The command list's order detail (open), by its serial.
    OrderDetail(u32),
    /// A command detail playing its exit, by its serial.
    OrderDetailExit(u32),
    /// The Equip list's simple info.
    EquipSimpleInfo,
    /// The Equip list's equipment detail (open), by its serial.
    EquipDetail(u32),
    /// An Equip list detail playing its exit, by its serial.
    EquipDetailExit(u32),
    /// The Items page's item detail (open), by its serial.
    ItemDetail(u32),
    /// An Items page detail playing its exit, by its serial.
    ItemDetailExit(u32),
    /// The Use page's character status for target card `n`.
    UseCard(u8),
    /// The Use page's enemy status for target card `n`.
    UseEnemy(u8),
    /// The Use page's ability window (by its serial).
    UseAbility(u32),
    /// A deleted ability window still playing its exit (by its serial).
    UseAbilityExit(u32),
    /// The Use page's order-get window (tactic learned).
    UseOrderGet,
    /// The Use page's item warning.
    UseWarning,
    /// The warning window playing its exit.
    UseWarningExit,
    /// The Use page's last-ask window.
    UseLastAsk,
    /// The book view (a book read from the Items page).
    BookView,
    /// The map camp's name object.
    MapName,
    /// The Link navi window.
    LinkNavi,
    /// The Link rank window.
    LinkRank,
    /// The Link list window.
    LinkList,
    /// The Link detail-info window (by its serial).
    LinkDInfo(u32),
    /// A closed DInfo window still playing its exit (by its serial).
    LinkDInfoExit(u32),
    /// The Personal page's equipment selection (the equipment section).
    EquipSelect,
    /// The Personal page's technique window (the attack section).
    TecWindow,
    /// The Personal page's order list (the command section).
    OrderList,
    /// The Personal page's volty window.
    Volty,
    /// The volty window's technique simple info.
    VoltyInfo,
    /// The technique list (attack editing).
    TecList,
    /// The technique list's simple info.
    TecInfo,
    /// The skill list.
    SkillList,
    /// The equipment list.
    EquipList,
    /// The Items page's back window.
    ItemBack,
    /// The Items page's item list.
    ItemList,
    /// The Items page's item simple info.
    ItemSimpleInfo,
    /// The Items page's action window.
    ItemAct,
    /// The Items page's back window, list and simple info, deleted and
    /// playing their exits.
    ItemBackExit,
    ItemListExit,
    ItemSimpleInfoExit,
}

/// One window the text step wants live, with its text update's steps in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CampWindowDesired {
    pub key: CampWindowKey,
    /// What the window shows (a card's character, ...), for the drawing.
    pub subject: u32,
    pub ops: Vec<crate::message::text_pool::CampMsgOp>,
    /// Another live window has the same nonzero single id.
    pub waiting: bool,
}

/// A live window's text and the text update it last ran.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampWindowState {
    pub key: CampWindowKey,
    pub subject: u32,
    pub ops: Vec<crate::message::text_pool::CampMsgOp>,
    pub window: crate::message::text_pool::CampWindowText,
}

impl CampWindowState {
    /// The words the last text update wrote to `object` (a name), up to
    /// their terminator.
    #[must_use]
    pub fn words(&self, object: u8) -> Option<&[u16]> {
        self.ops.iter().rev().find_map(|op| match op {
            crate::message::text_pool::CampMsgOp::Words {
                object: written,
                words: Some(words),
                ..
            } if *written == object => {
                let end = words.iter().position(|&word| word == 0);
                Some(&words[..end.unwrap_or(words.len())])
            }
            _ => None,
        })
    }
}

/// The Camp windows' message bookkeeping: the window manager's id bitmap and,
/// per kept window that makes message-object text, its ids and slots.
/// Published to the drawing side, which leaves out what the pool refused.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CampText {
    pub ids: crate::message::text_pool::CampMsgIds,
    /// Live windows in the order they were added to the manager.
    pub windows: Vec<CampWindowState>,
    /// Windows deleted since the last text step, released in this order.
    pub released: Vec<crate::message::text_pool::CampWindowText>,
    /// The message files loaded for the Camp (filled between
    /// Runs by `prepare_camp_text_sources`; a restored state reloads them).
    #[serde(skip)]
    pub sources: crate::message::text_pool::CampTextSources,
    /// Item names (character parameter data 6) the text step has read.
    #[serde(skip)]
    pub item_names: std::collections::BTreeMap<u16, Vec<u16>>,
}

impl CampText {
    /// A window was deleted: its destructor's releases are due.
    pub(crate) fn retire(&mut self, key: CampWindowKey) {
        if let Some(at) = self.windows.iter().position(|state| state.key == key) {
            let state = self.windows.remove(at);
            self.released.push(state.window);
        }
    }

    pub(crate) fn retire_card(&mut self, slot: usize) {
        self.retire(CampWindowKey::Card(slot as u8));
    }

    pub(crate) fn retire_cards(&mut self) {
        for slot in 0..4 {
            self.retire_card(slot);
        }
    }

    /// Every window deleted at once (the Camp's `Clear`).
    pub(crate) fn retire_all(&mut self) {
        for state in std::mem::take(&mut self.windows) {
            self.released.push(state.window);
        }
    }

    #[must_use]
    pub fn window(&self, key: CampWindowKey) -> Option<&CampWindowState> {
        self.windows.iter().find(|state| state.key == key)
    }

    /// The published text of `key`'s object `object` (the layout's object
    /// number), when the window is live.
    #[must_use]
    pub fn message(
        &self,
        key: CampWindowKey,
        object: usize,
    ) -> Option<crate::message::text_pool::CampMsgText> {
        self.window(key).map(|state| state.window.message(object))
    }

    /// The text step: deleted windows release their objects, a window that
    /// moved keeps its text (`moves`), then each wanted window runs its text
    /// update when it is new (add, init, update) or when what it shows changed,
    /// in the order given.
    pub(crate) fn apply(
        &mut self,
        desired: &[CampWindowDesired],
        moves: &[(CampWindowKey, CampWindowKey)],
        pool: &mut crate::message::text_pool::TextPool,
    ) {
        for mut window in std::mem::take(&mut self.released) {
            window.release(&mut self.ids, pool);
        }
        for (from, to) in moves {
            let wanted = |key: &CampWindowKey| desired.iter().any(|want| want.key == *key);
            if wanted(from) || !wanted(to) || !self.windows.iter().any(|state| state.key == *from) {
                continue;
            }
            if let Some(old) = self.windows.iter().position(|state| state.key == *to) {
                let mut old = self.windows.remove(old);
                old.window.release(&mut self.ids, pool);
            }
            if let Some(state) = self.windows.iter_mut().find(|state| state.key == *from) {
                state.key = *to;
            }
        }
        let mut index = 0;
        while index < self.windows.len() {
            if desired
                .iter()
                .any(|want| want.key == self.windows[index].key)
            {
                index += 1;
            } else {
                let mut state = self.windows.remove(index);
                state.window.release(&mut self.ids, pool);
            }
        }
        for want in desired {
            if let Some(state) = self.windows.iter_mut().find(|state| state.key == want.key) {
                // The wait ends, so the window updates.
                let resumed = state.window.waiting && !want.waiting;
                if (resumed || state.ops != want.ops || state.subject != want.subject)
                    && !self.sources.ready(&want.ops)
                {
                    // Its files are read between updates; the text update runs
                    // in the first update that has them (see `ready`).
                    continue;
                }
                state.window.waiting = want.waiting;
                if resumed || state.ops != want.ops || state.subject != want.subject {
                    state
                        .window
                        .update(&want.ops, &self.sources, &mut self.ids, pool);
                    state.ops = want.ops.clone();
                    state.subject = want.subject;
                }
                continue;
            }
            if !self.sources.ready(&want.ops) {
                // The window's Init waits for its message files.
                continue;
            }
            let mut window = crate::message::text_pool::CampWindowText::new(0);
            // Setup sets the wait before init's update.
            window.waiting = want.waiting;
            window.update(&want.ops, &self.sources, &mut self.ids, pool);
            self.windows.push(CampWindowState {
                key: want.key,
                subject: want.subject,
                ops: want.ops.clone(),
                window,
            });
        }
    }
}

impl CampMenu {
    pub fn start(&mut self, kind: u8) -> bool {
        if kind != 3 {
            return false;
        }
        *self = Self {
            kind,
            selection: 1,
            tag_states: [None; 6],
            row_points: [CampRowPoint::default(); 6],
            row_points_initialized: false,
            top_row_windows: Default::default(),
            top_row_requests: Vec::new(),
            top_row_focus: None,
            party_card_windows: Default::default(),
            party_card_requests: Vec::new(),
            party_cards_deleted: false,
            party_card_selection: 0,
            party_provider_selection: 0,
            status_personal_request: None,
            hide_special_tags: None,
            active: true,
            saved_pause_byte: None,
            page: CampPage::Top,
            exit_stage: 0,
            battle_equipment_refreshed: false,
            status_party: None,
            status_personal: None,
            link: None,
            items: None,
            items_focus: None,
            items_action: None,
            items_action_exits: CampItemsActionExits::default(),
            items_use: None,
            items_use_provider: None,
            items_use_sequence: self.items_use_sequence,
            items_detail: None,
            items_book: None,
            no_exit_shortcut: false,
            items_rows: None,
            items_normal_usage: None,
            items_parent: None,
            items_list_clock_bits: 0.0f32.to_bits(),
            items_view: CampItemsView::default(),
            items_closing: None,
            personal_facts: None,
            dictionary: None,
            map: None,
            map_region: None,
            entry_clock_bits: 0.0f32.to_bits(),
            selection_clock_bits: 0.0f32.to_bits(),
            child_rows_clock_bits: 0.0f32.to_bits(),
            party_back_clock_bits: 0.0f32.to_bits(),
            party_back_exit_bits: None,
            request: None,
            save_load_choice: None,
            settings_request: None,
            settings_stage: None,
            settings_sequence: self.settings_sequence,
            settings_release_pending: false,
            load_started: false,
            load_wait_bits: 0,
            idle_clock_bits: 0.0f32.to_bits(),
            ctrl_info: None,
            ctrl_info_exit: None,
            cursor_frame_bits: 0.0f32.to_bits(),
            cursor_moves: [None; 4],
            native_cursor: crate::cursor_orbit::CampCursor::default(),
            // Windows still holding text are released by the next text
            // step; the loading state sets up a fresh id bitmap.
            text: CampText {
                ids: crate::message::text_pool::CampMsgIds::camp(),
                ..std::mem::take(&mut self.text)
            },
        };
        true
    }

    pub fn start_map(&mut self, location_code: u32) -> bool {
        // The map camp's init: its window manager's bitmap holds 5 ids from 1.
        let text = CampText {
            ids: crate::message::text_pool::CampMsgIds::with(5, 1),
            ..std::mem::take(&mut self.text)
        };
        *self = Self {
            kind: 4,
            active: true,
            page: CampPage::Map,
            map: Some(MapCamp::new(location_code)),
            text,
            ..Self::default()
        };
        true
    }

    pub fn run_idle(&mut self, held: u16, sync: f32) {
        if !self.active
            || self.kind != 3
            || self.dictionary.is_some_and(|wrapper| wrapper.constructed)
        {
            return;
        }
        // The unused book hides every camp window (the idle bar is one), so
        // the bar is not started while it is open, and the wait starts over
        // once it closes.
        if self.items_book.is_some() {
            self.idle_clock_bits = 0.0f32.to_bits();
            return;
        }
        let clock = f32::from_bits(self.idle_clock_bits);
        if held == 0 {
            if clock == f32::MAX {
                return;
            }
            let next = clock + sync;
            if next < CAMP_IDLE_START_FRAMES {
                self.idle_clock_bits = next.to_bits();
                return;
            }

            if self.ctrl_info.is_none() {
                self.ctrl_info = Some(CampCtrlInfo {
                    clock_bits: 0.0f32.to_bits(),
                    exit_bits: None,
                    circle_confirms: crate::pad::circle_confirms(),
                });
            }
            self.idle_clock_bits = f32::MAX.to_bits();
        } else {
            if clock == f32::MAX
                && let Some(window) = self.ctrl_info.take()
            {
                self.ctrl_info_exit = Some(CampCtrlInfo {
                    exit_bits: Some(0.0f32.to_bits()),
                    ..window
                });
            }
            self.idle_clock_bits = 0.0f32.to_bits();
        }
    }

    #[must_use]
    pub fn idle_clock(&self) -> f32 {
        f32::from_bits(self.idle_clock_bits)
    }

    /// Cursor tag is supplied by the menu input owner.
    pub fn select_tag(&mut self, tag: u8) -> bool {
        if !self.active
            || self.settings_stage.is_some()
            || self.page != CampPage::Top
            || !(1..=6).contains(&tag)
            || self.tag_visible(tag) == Some(false)
        {
            return false;
        }
        if self.selection != tag {
            self.focus_top_row(tag);
            self.selection = tag;
            self.selection_clock_bits = 0.0f32.to_bits();
        }
        true
    }

    pub fn refresh_tag_states(&mut self, flags: Option<&crate::flags::EventFlags>) {
        self.hide_special_tags = flags.map(|flags| flags.get(220));
        self.tag_states = std::array::from_fn(|index| {
            flags.map(|flags| {
                let first = 439 + index as u32 * 2;
                u8::from(flags.get(first)) | (u8::from(flags.get(first + 1)) << 1)
            })
        });
        if self.active
            && self.page == CampPage::Top
            && !self.row_points_initialized
            && !self.child_owns_screen()
            && flags.is_some()
        {
            self.reset_top_row_points();
        }
        if self.tag_visible(self.selection) == Some(false) {
            if let Some(first) = (1..=6).find(|&tag| self.tag_visible(tag) != Some(false)) {
                self.selection = first;
                self.selection_clock_bits = 0.0f32.to_bits();
            }
        }
    }

    pub fn reset_top_row_points(&mut self) {
        self.clear_top_row_points();
        for index in 0..6 {
            self.row_points[index] = if self.desired_tag_visible(index as u8 + 1) == Some(false) {
                let phase = if self.row_points[index].phase != CampRowPhase::Unregistered {
                    CampRowPhase::Clear
                } else {
                    CampRowPhase::Unregistered
                };
                CampRowPoint {
                    phase,
                    clock_bits: 0.0f32.to_bits(),
                }
            } else {
                CampRowPoint {
                    phase: CampRowPhase::Set,
                    clock_bits: 0.0f32.to_bits(),
                }
            };
        }
        self.row_points_initialized = true;
        if self.tag_visible(self.selection) == Some(false) {
            if let Some(first) = (1..=6).find(|&tag| self.tag_visible(tag) == Some(true)) {
                self.selection = first;
                self.selection_clock_bits = 0.0f32.to_bits();
            }
        }
        for tag in 1..=6 {
            if self
                .row_point(tag)
                .is_some_and(|p| p.phase == CampRowPhase::Set)
            {
                self.request_row_animation(tag, 32, false);
            }
        }
        if self.tag_visible(self.selection) == Some(true) {
            self.focus_top_row(self.selection);
        }
    }
    fn request_row_animation(&mut self, tag: u8, member: u16, wait: bool) {
        self.top_row_requests
            .push(super::camp_paf_window::RowAnimationRequest { tag, member, wait });
    }
    fn focus_top_row(&mut self, tag: u8) {
        if self.top_row_focus == Some(tag) {
            return;
        }
        if let Some(previous) = self.top_row_focus {
            self.request_row_animation(previous, 38, true);
        }
        self.request_row_animation(tag, 36, true);
        self.top_row_focus = Some(tag);
    }
    /// Detach the selected point with NULL before clearing every registered
    /// point. The row callbacks take 40 and 34.
    fn clear_top_row_points(&mut self) {
        if let Some(selected) = self.top_row_focus.take() {
            self.request_row_animation(selected, 40, true);
        }
        for index in 0..6 {
            if self.row_points[index].phase == CampRowPhase::Set {
                self.request_row_animation(index as u8 + 1, 34, false);
                self.row_points[index].phase = CampRowPhase::Clear;
                self.row_points[index].clock_bits = 0;
            }
        }
    }
    pub fn advance_window_primitives(&mut self, sync: f32) {
        if self.active {
            for window in self.top_row_windows.iter_mut().flatten() {
                window.run_primitives(sync);
            }
            for window in self.party_card_windows.iter_mut().flatten() {
                window.run_primitives(sync);
            }
            if let Some(parent) = self.items_parent.as_mut() {
                parent.run_primitives(sync);
            }
            if let Some(child) = self.items_use.as_mut() {
                child.run_primitives(sync);
            }
        }
    }
    fn recreate_party_cards(&mut self) {
        self.party_back_exit_bits = None;
        self.text.retire_cards();
        self.party_card_windows = Default::default();
        self.party_card_requests.clear();
        self.party_cards_deleted = false;
        self.party_card_selection = self.party_provider_selection;
    }
    fn delete_party_cards(&mut self) {
        self.party_card_requests
            .push(super::camp_paf_window::PartyCardRequest::Delete);
    }
    #[must_use]
    pub fn row_point(&self, tag: u8) -> Option<CampRowPoint> {
        self.row_points
            .get(usize::from(tag.checked_sub(1)?))
            .copied()
    }
    /// The top init registers cursor points. Later flag updates can affect the
    /// top loop's denial result immediately, but do not rebuild its points.
    #[must_use]
    pub fn tag_visible(&self, tag: u8) -> Option<bool> {
        let index = usize::from(tag.checked_sub(1)?);
        if self.row_points_initialized {
            return self
                .row_points
                .get(index)
                .map(|point| point.phase == CampRowPhase::Set);
        }
        self.desired_tag_visible(tag)
    }

    #[must_use]
    pub fn tag_row_exists(&self, tag: u8) -> Option<bool> {
        let index = usize::from(tag.checked_sub(1)?);
        let state = self.tag_states.get(index).copied().flatten()?;
        Some(state != 3)
    }

    fn desired_tag_visible(&self, tag: u8) -> Option<bool> {
        let index = usize::from(tag.checked_sub(1)?);
        let state = self.tag_states.get(index).copied().flatten()?;
        if state == 1 || state == 3 {
            return Some(false);
        }
        if matches!(tag, 4 | 6) {
            return self.hide_special_tags.map(|hide| !hide);
        }
        Some(true)
    }

    pub fn move_selection(&mut self, forward: bool) -> bool {
        if !self.active || self.page != CampPage::Top {
            return false;
        }
        let mut tag = self.selection;
        for _ in 0..6 {
            tag = if forward {
                tag % 6 + 1
            } else {
                (tag + 4) % 6 + 1
            };
            if tag == self.selection {
                return false;
            }
            if self.tag_visible(tag) != Some(false) {
                return self.select_tag(tag);
            }
        }
        false
    }

    pub fn exit_shortcut(&mut self) -> bool {
        if !self.active
            || self.kind != 3
            || self.exit_stage != 0
            || self.settings_stage.is_some()
            || self.request == Some(CampRequest::Exit)
            || self.request == Some(CampRequest::Save)
            || self.request == Some(CampRequest::Load)
            || self.request == Some(CampRequest::Settings)
            || self.dictionary.is_some_and(|wrapper| wrapper.constructed)
            || self.items_book.is_some()
            || self.no_exit_shortcut
            || self
                .items_use
                .as_ref()
                .is_some_and(|child| child.has_hp_lease())
        {
            return false;
        }
        // Triangle leaves the camp from the Save/Load choice as it does from
        // the Use/Discard window; the choice goes with it.
        self.save_load_choice = None;
        self.request = Some(CampRequest::Exit);
        true
    }
    #[must_use]
    pub fn selected_tag_state(&self) -> Option<u8> {
        self.tag_states
            .get(usize::from(self.selection.saturating_sub(1)))
            .copied()
            .flatten()
    }
    pub fn confirm(&mut self) -> bool {
        self.confirm_with_camp_save(false)
    }

    /// [`Self::confirm`] with mod feature `camp-save` given: when it is on,
    /// the Load row (tag 6) opens the Save/Load choice instead of Load.
    pub fn confirm_with_camp_save(&mut self, camp_save: bool) -> bool {
        if !self.active
            || self.request.is_some()
            || self.save_load_choice.is_some()
            || self.settings_stage.is_some()
            || self.selected_tag_state() == Some(2)
            || self.tag_visible(self.selection) == Some(false)
        {
            return false;
        }
        match self.selection {
            1 => {
                self.page = CampPage::Status;
                self.child_rows_clock_bits = 0.0f32.to_bits();
            }
            2 => {
                self.page = CampPage::Items;
                self.child_rows_clock_bits = 0.0f32.to_bits();
            }
            3 => {
                self.page = CampPage::Link;
                self.child_rows_clock_bits = 0.0f32.to_bits();
                // A Link page still playing its exits is replaced.
                if self
                    .link
                    .as_ref()
                    .is_none_or(crate::message::window_link::LinkState::closing)
                {
                    self.link = Some(crate::message::window_link::LinkState::new());
                }
            }
            4 => {
                self.page = CampPage::Dictionary;
                self.dictionary = Some(FriendsDictionaryWrapper {
                    constructed: false,
                    state: 0,
                });
            }
            5 => {
                self.request = Some(CampRequest::Settings);
                self.settings_stage = Some(CampSettingsStage::FadingOut);
            }
            6 if camp_save => self.save_load_choice = Some(CampSaveLoadChoice::new()),
            6 => self.request = Some(CampRequest::Load),
            other => self.request = Some(CampRequest::Tag(other)),
        }
        if matches!(
            self.page,
            CampPage::Status | CampPage::Items | CampPage::Link
        ) {
            self.clear_top_row_points();
        }
        if matches!(self.page, CampPage::Items | CampPage::Link) {
            // The page's back window replaces the status controller, which
            // plays its exit from where its entry stood.
            self.delete_party_cards();
            self.party_back_exit_bits = Some(0.0f32.to_bits());
        }
        true
    }

    /// Up/Down on the Save/Load choice. Returns whether the cursor moved.
    pub fn move_save_load_choice(&mut self, load: bool) -> bool {
        self.save_load_choice
            .as_mut()
            .is_some_and(|choice| choice.select(load))
    }

    /// Circle on the Save/Load choice: it closes, back to the rows.
    pub fn close_save_load_choice(&mut self) -> bool {
        self.save_load_choice.take().is_some()
    }

    /// Cross on the Save/Load choice: it closes and its selection becomes
    /// the pending request, Save or Load, which the Load row's own path
    /// (`run_camp_load`) then serves.
    pub fn choose_save_load(&mut self) -> Option<CampRequest> {
        if !self.active || self.request.is_some() || self.settings_stage.is_some() {
            return None;
        }
        let choice = self.save_load_choice.take()?;
        let request = if choice.load() {
            CampRequest::Load
        } else {
            CampRequest::Save
        };
        self.request = Some(request);
        Some(request)
    }

    /// Waits for fade bit 2 before clearing and constructing the child. An
    /// in-progress or absent fade cannot publish a request.
    pub fn admit_settings(&mut self, tick: u64, fade_state: u8) -> Option<CampSettingsRequest> {
        if !self.active || self.request != Some(CampRequest::Settings) {
            return None;
        }
        if let Some(request) = self.settings_request {
            return Some(request);
        }
        if self.settings_stage != Some(CampSettingsStage::FadingOut) || fade_state & 2 == 0 {
            return None;
        }
        self.clear_windows();
        self.settings_sequence = self.settings_sequence.wrapping_add(1).max(1);
        let request = CampSettingsRequest {
            sequence: self.settings_sequence,
            opened_tick: tick,
        };
        self.settings_request = Some(request);
        self.settings_stage = Some(CampSettingsStage::Active);
        Some(request)
    }

    /// The cleared Camp window manager has no presentation while the child it
    /// was cleared for owns the screen: Settings (the config loop's
    /// Clear(true)), including the return resource-registration boundary, or
    /// the save screen (the load loop's Clear(false)).
    #[must_use]
    pub fn child_owns_screen(&self) -> bool {
        self.load_started
            || matches!(
                self.settings_stage,
                Some(CampSettingsStage::Active | CampSettingsStage::Reinitializing)
            )
    }

    /// The Camp's clear, which the config loop (true) and the load loop (false)
    /// run before their child: the window manager goes with every camp window,
    /// the cursor and any CtrlInfo bar, while the selected tag and the party
    /// providers stay for the init state's return. Clear(false) also releases
    /// the camp's loaded sources; the session keeps those prepared, so there is
    /// nothing more to release here.
    fn clear_windows(&mut self) {
        self.ctrl_info = None;
        self.ctrl_info_exit = None;
        self.top_row_windows = Default::default();
        self.top_row_requests.clear();
        self.top_row_focus = None;
        self.row_points = Default::default();
        self.row_points_initialized = false;
        self.text.retire_cards();
        self.party_card_windows = Default::default();
        self.party_card_requests.clear();
        self.native_cursor = Default::default();
        self.cursor_moves = [None; 4];
        self.cursor_frame_bits = 0;
    }

    /// The camp's own return after a child it cleared for: the init state
    /// builds a new window manager and party providers, and the loading state
    /// the windows and the cursor with a fresh id bitmap; the top init then
    /// starts them from their entry frames. The prepared Camp PAF sources
    /// remain owned by the session, so rebuilding these windows does not load
    /// or replace the field.
    fn reinitialize_top(&mut self) {
        self.page = CampPage::Top;
        self.recreate_party_cards();
        self.text.ids = crate::message::text_pool::CampMsgIds::camp();
        self.idle_clock_bits = 0.0f32.to_bits();
        self.entry_clock_bits = 0.0f32.to_bits();
        self.selection_clock_bits = 0.0f32.to_bits();
        self.child_rows_clock_bits = 0.0f32.to_bits();
        self.party_back_clock_bits = 0.0f32.to_bits();
        self.reset_top_row_points();
    }

    /// The config loop returns through the init and loading states and the top
    /// init.
    pub(crate) fn initialize_settings_return(&mut self) -> bool {
        if self.settings_stage != Some(CampSettingsStage::Reinitializing) {
            return false;
        }
        self.reinitialize_top();
        self.settings_stage = Some(CampSettingsStage::Returning);
        true
    }

    /// The load loop's start, once the Load row's fade holds black:
    /// Clear(false), then the save window opens over the empty camp.
    pub(crate) fn open_save_screen(&mut self) {
        self.clear_windows();
        self.load_started = true;
        self.load_wait_bits = 0.0f32.to_bits();
    }

    /// The load loop's return on result 1: with the save window stopped, the
    /// next state is the init state, the camp's own return.
    pub(crate) fn close_save_screen(&mut self) {
        self.request = None;
        self.load_started = false;
        self.reinitialize_top();
    }

    pub fn complete_settings(
        &mut self,
        request: CampSettingsRequest,
        _outcome: CampSettingsOutcome,
    ) -> std::io::Result<()> {
        if self.settings_request != Some(request)
            || self.request != Some(CampRequest::Settings)
            || self.settings_stage != Some(CampSettingsStage::Active)
            || !self.active
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "settings completion does not match the active camp request",
            ));
        }
        self.settings_request = None;
        self.request = None;
        self.settings_stage = Some(CampSettingsStage::Reinitializing);
        self.settings_release_pending = true;
        Ok(())
    }

    /// The party child's init obtains count and current cursor from its
    /// provider. The host passes that source-backed projection here.
    pub fn start_status_party(&mut self, count: u8, selected: u8) -> bool {
        if self.page != CampPage::Status || count == 0 || count > 4 || selected >= count {
            return false;
        }

        self.status_party = Some(StatusPartyCursor {
            selected,
            count,
            returning: false,
            previous: None,
            entry_clock_bits: self.party_back_clock_bits,
            selection_clock_bits: 0.0f32.to_bits(),
        });
        self.party_card_requests
            .push(super::camp_paf_window::PartyCardRequest::Focus(selected));
        self.party_card_selection = selected;
        true
    }

    pub fn move_status_party(&mut self, forward: bool) -> bool {
        let Some(cursor) = self.status_party.as_mut() else {
            return false;
        };
        if cursor.returning || cursor.count <= 1 {
            return false;
        }
        cursor.selection_clock_bits = 0.0f32.to_bits();
        cursor.previous = Some(cursor.selected);
        cursor.selected = if forward {
            (cursor.selected + 1) % cursor.count
        } else {
            (cursor.selected + cursor.count - 1) % cursor.count
        };
        self.party_card_requests
            .push(super::camp_paf_window::PartyCardRequest::Release(
                cursor.previous.unwrap(),
            ));
        self.party_card_requests
            .push(super::camp_paf_window::PartyCardRequest::Focus(
                cursor.selected,
            ));
        self.party_card_selection = cursor.selected;
        true
    }
    /// Circle produces child result 1; the parent observes the child inactive
    /// on its following update before returning to Top.
    pub fn begin_status_return(&mut self) -> bool {
        let Some(cursor) = self.status_party.as_mut() else {
            return false;
        };
        if cursor.returning {
            return false;
        }
        cursor.returning = true;
        // The card is released on the accepted Circle update, before the
        // controller observes the inactive list on its next update.
        self.party_card_requests
            .push(super::camp_paf_window::PartyCardRequest::Release(
                cursor.selected,
            ));
        true
    }
    pub fn finish_status_return(&mut self) -> bool {
        if !self.status_party.is_some_and(|cursor| cursor.returning) {
            return false;
        }

        self.party_back_clock_bits = self.status_party.unwrap().entry_clock_bits;
        self.status_party = None;
        self.page = CampPage::Top;
        self.selection_clock_bits = 0.0f32.to_bits();
        self.reset_top_row_points();

        true
    }
    /// Publishes result 2 and releases selection. The controller observes that
    /// result on its following update.
    pub fn begin_status_personal(&mut self, character: u16) -> bool {
        let Some(cursor) = self.status_party else {
            return false;
        };
        if self.page != CampPage::Status
            || cursor.returning
            || character == 0
            || self.status_personal_request.is_some()
            || self.status_personal.is_some()
        {
            return false;
        }
        self.status_personal_request = Some(character);
        self.party_provider_selection = cursor.selected;
        self.party_card_requests
            .push(super::camp_paf_window::PartyCardRequest::Release(
                cursor.selected,
            ));
        true
    }
    pub fn finish_status_personal_start(&mut self) -> bool {
        let Some(character) = self.status_personal_request.take() else {
            return false;
        };
        self.start_status_personal(character)
    }
    /// Party child Cross result2 constructs the personal child. The party
    /// cursor remains as controller-owned context while the child is active.
    pub fn start_status_personal(&mut self, character: u16) -> bool {
        let Some(cursor) = self.status_party else {
            return false;
        };
        if self.page != CampPage::Status
            || cursor.returning
            || character == 0
            || self.status_personal.is_some()
        {
            return false;
        }
        self.status_personal = Some(StatusPersonalChild {
            info: Default::default(),
            character,
            party_index: cursor.selected,
            returning: false,
            command_page: 0,
            command_scroll: 0,
            entry_clock_bits: 0.0f32.to_bits(),
            focus: 1,
            remembered_right: [None; 2],
            focus_move_bits: 0.0f32.to_bits(),
            face_change: None,
            volty: None,
            tec: None,
            abilities: None,
            customize: None,
            equipment: None,
            list: None,
            switch_target: None,
            rebuilt_target: None,
            sections_exit_bits: None,
            sections_rebuild_bits: None,
            rebuild_countdown: -1,
        });
        self.page = CampPage::PersonalStatus;
        self.party_provider_selection = cursor.selected;
        self.delete_party_cards();
        true
    }
    pub fn begin_status_personal_return(&mut self) -> bool {
        let Some(child) = self.status_personal.as_mut() else {
            return false;
        };
        if self.page != CampPage::PersonalStatus || child.returning {
            return false;
        }
        child.returning = true;
        true
    }
    pub fn finish_status_personal_return(&mut self) -> bool {
        if self.page != CampPage::PersonalStatus
            || !self.status_personal.is_some_and(|child| child.returning)
        {
            return false;
        }
        let index = self.status_personal.take().unwrap().party_index;
        if let Some(cursor) = self.status_party.as_mut() {
            cursor.selected = index;
            cursor.returning = false;
            cursor.previous = None;
            cursor.entry_clock_bits = 0.0f32.to_bits();
            cursor.selection_clock_bits = 0.0f32.to_bits();
        }
        self.page = CampPage::Status;
        self.party_provider_selection = index;
        self.recreate_party_cards();
        self.party_card_requests
            .push(super::camp_paf_window::PartyCardRequest::Focus(index));
        self.personal_facts = None;
        true
    }

    pub fn start_items_child(
        &mut self,
        child: crate::message::window_items::CampItemsChild,
    ) -> bool {
        if self.page != CampPage::Items || self.items.is_some() {
            return false;
        }
        self.items = Some(child);
        self.items_focus = Some(CampItemsFocus::List);
        self.items_action = None;
        self.items_detail = None;
        self.items_rows = None;
        self.items_normal_usage = None;
        self.items_parent = None;
        self.items_list_clock_bits = 0.0f32.to_bits();

        self.items_view = CampItemsView {
            icons_armed: true,
            ..CampItemsView::default()
        };
        true
    }
    #[must_use]
    pub fn items_list_clock(&self) -> f32 {
        f32::from_bits(self.items_list_clock_bits)
    }
    #[must_use]
    pub fn items_list_moving(&self) -> bool {
        self.items.is_some() && self.items_list_clock() < 9.0
    }
    /// The detail windows (single id 1; every other camp window answers 0) in
    /// the window list: open ones and ones still playing their exit. The Square
    /// guards open a detail only below 2.
    #[must_use]
    pub fn camp_detail_windows(&self) -> usize {
        let mut count = usize::from(self.items_detail.is_some())
            + self.items_view.detail_exits().iter().flatten().count();
        if let Some(personal) = self.status_personal.as_ref() {
            count += personal.info.detail_windows();
            count += personal
                .equipment
                .as_ref()
                .map_or(0, |list| list.detail_windows());
            count += personal
                .list
                .as_ref()
                .map_or(0, |list| list.detail_windows());
        }
        count += self.link.as_ref().map_or(0, |link| link.detail_windows());
        count
    }
    /// List Square creates a detail child only for a selected nonzero item.
    /// The modeled normal browse state has no other list-local queue child.
    pub fn start_items_detail(&mut self, item: u16) -> bool {
        if self.page != CampPage::Items
            || self.items_focus != Some(CampItemsFocus::List)
            || self.items_detail.is_some()
            || item == 0
            || self.camp_detail_windows() >= 2
        {
            return false;
        }
        let serial = self
            .items_view
            .detail_exit_serials
            .iter()
            .max()
            .map_or(0, |serial| serial.wrapping_add(1));
        self.items_detail = Some(CampItemDetail {
            item,
            entry_clock_bits: 0.0f32.to_bits(),
            serial,
        });

        self.items_view.delete_icons();
        true
    }

    pub fn finish_items_detail(&mut self) -> bool {
        let Some(detail) = self.items_detail.take() else {
            return false;
        };
        self.items_view.detail_exit_older = self.items_view.detail_exit.take();
        self.items_view.detail_exit = Some((detail.item, 0.0f32.to_bits()));
        self.items_view.detail_exit_serials =
            [self.items_view.detail_exit_serials[1], detail.serial];
        // Deleted, the detail's entry stops where it stands.
        self.items_view.detail_exit_entries = [
            self.items_view.detail_exit_entries[1],
            detail.entry_clock_bits,
        ];
        self.items_view.icons_armed = true;
        true
    }

    pub fn start_items_action(&mut self, facts: super::camp_item_actions::CampItemActions) -> bool {
        if self.page != CampPage::Items
            || self.items_focus != Some(CampItemsFocus::List)
            || self.items_action.is_some()
        {
            return false;
        }
        self.items_action = Some(CampItemsAction::new(facts));
        self.items_focus = Some(CampItemsFocus::Action);
        true
    }
    pub fn cancel_items_action(&mut self) -> bool {
        if self.items_focus != Some(CampItemsFocus::Action) {
            return false;
        }
        if let Some(action) = self.items_action.take() {
            self.items_action_exits.action = Some(CampItemsWindowExit::new(action, 0));
        }
        self.no_exit_shortcut = false;
        self.items_focus = Some(CampItemsFocus::List);
        true
    }

    pub fn start_items_count(&mut self) -> bool {
        let Some(action) = self.items_action.as_mut() else {
            return false;
        };
        if self.items_focus != Some(CampItemsFocus::Action)
            || action.selected != 2
            || !action.facts.can_discard
            || action.facts.quantity == 0
        {
            return false;
        }
        action.count = 1;
        action.step = 1;
        action.result = 0;
        action.count_paf = 370;
        action.count_clock_bits = 0.0f32.to_bits();
        self.items_focus = Some(CampItemsFocus::Count);
        true
    }
    pub fn start_items_last_ask(&mut self) -> bool {
        let Some(action) = self.items_action.as_mut() else {
            return false;
        };
        if self.items_focus != Some(CampItemsFocus::Count) {
            return false;
        }
        action.ask_yes = false;
        action.result = 0;
        action.ask_clock_bits = 0.0f32.to_bits();
        self.items_focus = Some(CampItemsFocus::LastAsk);
        true
    }
    /// The last-ask result is consumed by the count window on the next update,
    /// then by the action and list windows on separate following updates.
    pub fn finish_items_last_ask(&mut self, accepted: bool) -> bool {
        let Some(action) = self.items_action.as_mut() else {
            return false;
        };
        if self.items_focus != Some(CampItemsFocus::LastAsk) {
            return false;
        }
        action.result = if accepted { 2 } else { 1 };
        self.no_exit_shortcut |= accepted;
        self.items_focus = Some(CampItemsFocus::AskResult);
        true
    }
    pub fn cancel_items_count(&mut self) -> bool {
        let Some(action) = self.items_action.as_mut() else {
            return false;
        };
        if self.items_focus != Some(CampItemsFocus::Count) {
            return false;
        }
        action.result = 1;
        self.items_focus = Some(CampItemsFocus::CountResult);
        true
    }
    pub fn finish_items_return(&mut self) -> bool {
        if self.page != CampPage::Items
            || !self.items.as_ref().is_some_and(|items| {
                items.phase == crate::message::window_items::ItemsPhase::Returning
            })
        {
            return false;
        }
        // The page's windows are deleted and play their exits over Top; the
        // list deletes an open detail, which plays its own.
        self.finish_items_detail();
        self.items_closing = match (
            self.items.take(),
            self.items_rows.take(),
            self.items_normal_usage,
        ) {
            (Some(child), Some(rows), Some(usage)) => Some(CampItemsClosing {
                child,
                focus: self.items_focus,
                rows,
                usage,
                parent: self.items_parent.take(),
                entry_bits: self.items_list_clock_bits,
                view: self.items_view,
                clock_bits: 0.0f32.to_bits(),
            }),
            _ => None,
        };
        self.items = None;
        self.items_focus = None;
        self.items_action = None;
        self.items_action_exits = CampItemsActionExits::default();
        self.items_detail = None;
        self.items_rows = None;
        self.items_normal_usage = None;
        self.items_parent = None;
        self.items_list_clock_bits = 0.0f32.to_bits();
        self.page = CampPage::Top;
        self.recreate_party_cards();
        self.entry_clock_bits = 0.0f32.to_bits();
        self.selection_clock_bits = 0.0f32.to_bits();
        self.party_back_clock_bits = 0.0f32.to_bits();
        self.reset_top_row_points();

        true
    }
    /// The Link navi child clears Working on Circle; the parent observes it on
    /// the next update before returning the top cursor.
    pub fn finish_link_return(&mut self) -> bool {
        if self.page != CampPage::Link
            || !self
                .link
                .as_ref()
                .is_some_and(|link| link.stage == crate::message::window_link::LinkStage::Returning)
        {
            return false;
        }
        // The page's windows are deleted and play their exits over Top.
        if let Some(link) = self.link.as_mut() {
            link.delete_windows();
        }
        self.page = CampPage::Top;
        self.recreate_party_cards();
        self.entry_clock_bits = 0.0f32.to_bits();
        self.selection_clock_bits = 0.0f32.to_bits();
        self.party_back_clock_bits = 0.0f32.to_bits();
        self.reset_top_row_points();

        true
    }

    pub fn finish_dictionary(&mut self) -> bool {
        if self.page != CampPage::Dictionary
            || !self.dictionary.is_some_and(|wrapper| wrapper.state < 0)
        {
            return false;
        }
        self.dictionary = None;
        self.page = CampPage::Top;
        self.recreate_party_cards();

        self.idle_clock_bits = 0.0f32.to_bits();
        self.ctrl_info = None;
        self.ctrl_info_exit = None;
        self.entry_clock_bits = 0.0f32.to_bits();
        self.selection_clock_bits = 0.0f32.to_bits();
        self.party_back_clock_bits = 0.0f32.to_bits();
        self.row_points_initialized = false;
        self.top_row_windows = Default::default();
        self.top_row_requests.clear();
        self.top_row_focus = None;
        self.row_points = Default::default();
        self.reset_top_row_points();
        true
    }
    pub fn cancel(&mut self) -> bool {
        if !self.active
            || self.request == Some(CampRequest::Exit)
            || self.settings_stage.is_some()
            || self
                .items_use
                .as_ref()
                .is_some_and(|child| child.has_hp_lease())
        {
            return false;
        }
        if self.request.take().is_some() || self.close_save_load_choice() {
            return true;
        }
        if self.page == CampPage::Top {
            self.request = Some(CampRequest::Exit);
        } else {
            self.page = CampPage::Top;
            self.recreate_party_cards();
            self.status_personal_request = None;
            self.link = None;
            self.items = None;
            self.items_focus = None;
            self.items_action = None;
            self.items_action_exits = CampItemsActionExits::default();
            self.items_use = None;
            self.items_detail = None;
            self.items_rows = None;
            self.items_normal_usage = None;
            self.items_parent = None;
            self.items_list_clock_bits = 0.0f32.to_bits();
            self.status_personal = None;
            self.personal_facts = None;
            self.entry_clock_bits = 0.0f32.to_bits();
            self.selection_clock_bits = 0.0f32.to_bits();
            self.party_back_clock_bits = 0.0f32.to_bits();
            self.reset_top_row_points();
        }
        true
    }
    #[must_use]
    pub fn entry_clock(&self) -> f32 {
        f32::from_bits(self.entry_clock_bits)
    }
    #[must_use]
    pub fn selection_clock(&self) -> f32 {
        f32::from_bits(self.selection_clock_bits)
    }
    #[must_use]
    pub fn child_rows_clock(&self) -> f32 {
        f32::from_bits(self.child_rows_clock_bits)
    }
    #[must_use]
    pub fn party_back_clock(&self) -> f32 {
        f32::from_bits(self.party_back_clock_bits)
    }
    /// The deleted status controller's exit clock while it plays.
    #[must_use]
    pub fn party_back_exit_clock(&self) -> Option<f32> {
        self.party_back_exit_bits.map(f32::from_bits)
    }
    /// Advance source PAF one-shots once per simulation Run.
    pub fn tick_animation(&mut self, sync: f32) {
        if !self.active {
            return;
        }
        let delta = sync.max(0.0);
        if let Some(map) = self.map.as_mut()
            && map.cursor().is_some()
        {
            map.anim_clock_bits = (map.anim_clock() + delta).to_bits();
        }
        self.entry_clock_bits = (self.entry_clock() + delta).min(19.0).to_bits();
        self.selection_clock_bits = (self.selection_clock() + delta).min(6.0).to_bits();
        if matches!(
            self.page,
            CampPage::Top | CampPage::Status | CampPage::PersonalStatus
        ) {
            self.party_back_clock_bits = (self.party_back_clock() + delta).min(19.0).to_bits();
        }
        if let Some(bits) = self.party_back_exit_bits {
            let clock = f32::from_bits(bits) + delta;
            self.party_back_exit_bits =
                (clock < STATUS_CONTROLLER_EXIT_FRAMES).then_some(clock.to_bits());
        }
        if matches!(
            self.page,
            CampPage::Status | CampPage::PersonalStatus | CampPage::Items | CampPage::Link
        ) {
            self.child_rows_clock_bits = (self.child_rows_clock() + delta).min(6.0).to_bits();
        }
        for point in &mut self.row_points {
            if point.phase != CampRowPhase::Unregistered {
                point.clock_bits = (point.clock() + delta).min(6.0).to_bits();
            }
        }
        if let Some(personal) = self.status_personal.as_mut() {
            let wanted = self
                .personal_facts
                .as_ref()
                .filter(|_| {
                    !personal.returning
                        && personal.switch_target.is_none()
                        && personal.tec.is_none()
                        && personal.equipment.is_none()
                        && personal.list.is_none()
                        && personal.volty.is_none()
                        && personal.abilities.is_none()
                        && personal.customize.is_none()
                })
                .and_then(|facts| {
                    super::camp_personal_info::PersonalInfoMessage::from_focus(
                        facts,
                        personal.focus,
                    )
                });
            personal.info.tick(wanted, delta);
            if let Some(list) = personal.list.as_mut() {
                list.tick(delta);
                if list
                    .exit_clock()
                    .is_some_and(|clock| clock >= PERSONAL_ANIM_FRAMES)
                {
                    personal.list = None;
                }
            }
            personal.entry_clock_bits = (personal.entry_clock() + delta).to_bits();
            personal.focus_move_bits = (personal.focus_move() - delta).max(0.0).to_bits();
            for clock in [
                personal.sections_exit_bits.as_mut(),
                personal.sections_rebuild_bits.as_mut(),
            ]
            .into_iter()
            .flatten()
            {
                *clock = (f32::from_bits(*clock) + delta).to_bits();
            }
            if let Some(tec) = personal.tec.as_mut() {
                tec.list_bits = (tec.list_clock() + delta).to_bits();
                tec.row_move_bits = (tec.row_move() - delta).max(0.0).to_bits();
                if let Some(exit) = tec.list_exit_clock() {
                    tec.list_exit_bits = Some((exit + delta).to_bits());
                }
                if tec
                    .list_exit_clock()
                    .is_some_and(|exit| exit >= PERSONAL_ANIM_FRAMES)
                {
                    personal.tec = None;
                }
            }
            if let Some(list) = personal.equipment.as_mut() {
                list.tick(delta);
                if list
                    .exit_clock()
                    .is_some_and(|clock| clock >= PERSONAL_ANIM_FRAMES)
                {
                    personal.equipment = None;
                }
            }
            if let Some(screen) = personal.abilities.as_mut() {
                screen.tick(delta);
                if screen
                    .exit_clock()
                    .is_some_and(|exit| exit >= PERSONAL_ANIM_FRAMES)
                {
                    personal.abilities = None;
                }
            }
            if let Some(screen) = personal.customize.as_mut() {
                screen.tick(delta);
                if screen
                    .exit_clock()
                    .is_some_and(|exit| exit >= PERSONAL_ANIM_FRAMES)
                {
                    personal.customize = None;
                }
            }
            if let Some(volty) = personal.volty.as_mut() {
                volty.lift_bits = (volty.lift_clock() + delta).to_bits();
                volty.row_move_bits = (volty.row_move() - delta).max(0.0).to_bits();
                if let Some(drop) = volty.drop_clock() {
                    volty.drop_bits = Some((drop + delta).to_bits());
                }
                if volty
                    .drop_clock()
                    .is_some_and(|drop| drop >= PERSONAL_ANIM_FRAMES)
                {
                    personal.volty = None;
                }
            }
        }
        if let Some(link) = self.link.as_mut() {
            link.tick_animation(sync);
        }
        if self.link.as_ref().is_some_and(|link| link.closed()) {
            self.link = None;
        }
        for window in [self.ctrl_info.as_mut(), self.ctrl_info_exit.as_mut()]
            .into_iter()
            .flatten()
        {
            window.clock_bits = (window.clock() + delta).to_bits();
            if let Some(exit) = window.exit_clock() {
                window.exit_bits = Some((exit + delta).to_bits());
            }
        }
        if self.items.is_some() {
            self.items_list_clock_bits = (self.items_list_clock() + delta).min(9.0).to_bits();
            let settled = self.items_list_clock() >= ITEMS_LIST_ANIM_FRAMES
                && self.items_focus == Some(CampItemsFocus::List)
                && self.items_detail.is_none();
            self.items_view.tick(delta, settled);
        } else {
            // Details deleted with the page play their exits on.
            self.items_view.tick_detail_exits(delta);
        }
        if let Some(closing) = self.items_closing.as_mut() {
            closing.clock_bits = (closing.clock() + delta).to_bits();
        }
        if self
            .items_closing
            .as_ref()
            .is_some_and(CampItemsClosing::closed)
        {
            self.items_closing = None;
        }
        if let Some(detail) = self.items_detail.as_mut() {
            detail.entry_clock_bits = (detail.entry_clock() + delta).to_bits();
        }
        if let (Some(action), Some(focus)) = (self.items_action.as_mut(), self.items_focus) {
            action.tick_animation(focus, sync);
        }
        self.items_action_exits.tick(delta);
        if let Some(choice) = self.save_load_choice.as_mut() {
            choice.tick(delta);
        }
        if self.page == CampPage::Status {
            if let Some(cursor) = self.status_party.as_mut() {
                cursor.entry_clock_bits = (cursor.entry_clock() + delta).to_bits();
                cursor.selection_clock_bits = (cursor.selection_clock() + delta).to_bits();
            }
        }
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(u32::from(self.kind));
        fold(u32::from(self.selection));
        for state in self.tag_states {
            fold(state.map_or(u32::MAX, u32::from));
        }
        fold(u32::from(self.row_points_initialized));
        fold(self.top_row_focus.map_or(u32::MAX, u32::from));
        for window in &self.top_row_windows {
            fold(u32::from(window.is_some()));
            if let Some(window) = window {
                window.fold_digest(fold);
            }
        }
        fold(self.top_row_requests.len() as u32);
        for request in &self.top_row_requests {
            fold(u32::from(request.tag));
            fold(u32::from(request.member));
            fold(u32::from(request.wait));
        }
        fold(u32::from(self.party_cards_deleted));
        fold(u32::from(self.party_card_selection));
        fold(u32::from(self.party_provider_selection));
        fold(self.status_personal_request.map_or(u32::MAX, u32::from));
        for window in &self.party_card_windows {
            fold(u32::from(window.is_some()));
            if let Some(window) = window {
                window.fold_digest(fold);
            }
        }
        fold(self.party_card_requests.len() as u32);
        for request in &self.party_card_requests {
            use super::camp_paf_window::PartyCardRequest;
            match *request {
                PartyCardRequest::Focus(slot) => {
                    fold(0);
                    fold(u32::from(slot));
                }
                PartyCardRequest::Release(slot) => {
                    fold(1);
                    fold(u32::from(slot));
                }
                PartyCardRequest::Delete => fold(2),
            }
        }
        for point in self.row_points {
            fold(match point.phase {
                CampRowPhase::Unregistered => 0,
                CampRowPhase::Set => 1,
                CampRowPhase::Clear => 2,
            });
            fold(point.clock_bits);
        }
        fold(self.hide_special_tags.map_or(u32::MAX, u32::from));
        fold(u32::from(self.active));
        fold(self.saved_pause_byte.map_or(u32::MAX, u32::from));
        fold(u32::from(self.exit_stage));
        fold(u32::from(self.battle_equipment_refreshed));
        fold(u32::from(self.status_party.is_some()));
        if let Some(status) = self.status_party {
            fold(u32::from(status.selected));
            fold(u32::from(status.count));
            fold(u32::from(status.returning));
            fold(status.entry_clock_bits);
            fold(status.selection_clock_bits);
            fold(status.previous.map_or(u32::MAX, u32::from));
        }
        fold(u32::from(self.status_personal.is_some()));
        if let Some(personal) = self.status_personal {
            personal.info.fold_digest(fold);
            fold(u32::from(personal.character));
            fold(u32::from(personal.party_index));
            fold(u32::from(personal.returning));
            fold(u32::from(personal.command_page));
            fold(u32::from(personal.command_scroll));
            fold(personal.entry_clock_bits);
            fold(u32::from(personal.focus));
            for link in personal.remembered_right {
                fold(link.map_or(u32::MAX, u32::from));
            }
            fold(personal.focus_move_bits);
            if let Some(change) = personal.face_change {
                fold(u32::from(change.shown_character));
                fold(u32::from(change.step));
                fold(u32::from(change.animation));
                fold(change.clock_bits);
            }
            match personal.volty {
                Some(volty) => {
                    fold(u32::from(volty.row));
                    fold(volty.lift_bits);
                    fold(volty.drop_bits.unwrap_or(u32::MAX));
                    fold(volty.row_move_bits);
                }
                None => fold(0),
            }
            if let Some(screen) = personal.abilities {
                fold(0x4B41_4249);
                screen.fold_digest(fold);
            }
            if let Some(screen) = personal.customize {
                fold(0x4B43_5553);
                screen.fold_digest(fold);
            }
            fold(personal.sections_exit_bits.unwrap_or(u32::MAX));
            let section = |section: Option<PersonalSection>| match section {
                None => 0,
                Some(PersonalSection::Equipment) => 1,
                Some(PersonalSection::Tec) => 2,
                Some(PersonalSection::Commands) => 3,
                Some(PersonalSection::Volty) => 4,
                Some(PersonalSection::Skills) => 5,
                Some(PersonalSection::Abilities) => 6,
            };
            fold(section(personal.switch_target));
            fold(section(personal.rebuilt_target));
            match personal.tec {
                Some(tec) => {
                    for slot in 0..5 {
                        fold(u32::from(tec.edit.original[slot]));
                        fold(u32::from(tec.edit.working[slot]));
                        fold(u32::from(tec.edit.pending[slot]));
                    }
                    fold(u32::from(tec.edit.count));
                    fold(u32::from(tec.edit.committed));
                    fold(tec.edit.total as u32);
                    fold(u32::from(tec.edit.capacity));
                    fold(u32::from(tec.row));
                    fold(u32::from(tec.list_working));
                    fold(tec.list_bits);
                    fold(tec.list_exit_bits.unwrap_or(u32::MAX));
                    fold(tec.row_move_bits);
                }
                None => fold(0),
            }
            fold(u32::from(personal.equipment.is_some()));
            fold(u32::from(personal.list.is_some()));
            if let Some(list) = personal.list {
                list.fold_digest(fold);
            }
            if let Some(list) = personal.equipment {
                list.fold_digest(fold);
            }
            fold(personal.sections_rebuild_bits.unwrap_or(u32::MAX));
            fold(personal.rebuild_countdown as i32 as u32);
        }
        fold(u32::from(self.personal_facts.is_some()));
        if let Some(facts) = &self.personal_facts {
            facts.fold_digest(fold);
        }
        fold(u32::from(self.items_normal_usage.is_some()));
        fold(self.items_list_clock_bits);
        fold(u32::from(self.items_parent.is_some()));
        if let Some(parent) = &self.items_parent {
            parent.fold_digest(fold);
        }
        self.items_view.fold_digest(fold);
        fold(u32::from(self.items_closing.is_some()));
        if let Some(closing) = &self.items_closing {
            closing.fold_digest(fold);
        }
        if let Some((count, capacity)) = self.items_normal_usage {
            fold(u32::from(count));
            fold(u32::from(capacity));
        }
        fold(u32::from(self.items_rows.is_some()));
        if let Some(rows) = &self.items_rows {
            fold(rows.len() as u32);
            for row in rows {
                fold(u32::from(row.inventory_index));
                fold(u32::from(row.item));
                fold(u32::from(row.quantity));
                fold(u32::from(row.equipped));
                fold(u32::from(row.kind));
            }
        }
        fold(u32::from(self.items.is_some()));
        if let Some(items) = &self.items {
            items.fold_digest(fold);
        }
        fold(self.items_focus.map_or(u32::MAX, |focus| focus as u32));
        fold(u32::from(self.items_action.is_some()));
        if let Some(action) = self.items_action {
            action.fold_digest(fold);
        }
        self.items_action_exits.fold_digest(fold);
        fold(self.items_use_sequence as u32);
        fold((self.items_use_sequence >> 32) as u32);
        fold(u32::from(self.items_use_provider.is_some()));
        if let Some(provider) = self.items_use_provider {
            provider.fold_digest(fold);
        }
        fold(u32::from(self.items_use.is_some()));
        if let Some(child) = &self.items_use {
            child.fold_digest(fold);
        }
        fold(u32::from(self.items_detail.is_some()));
        if let Some(detail) = self.items_detail {
            fold(u32::from(detail.item));
            fold(detail.entry_clock_bits);
        }
        fold(u32::from(self.no_exit_shortcut));
        fold(u32::from(self.items_book.is_some()));
        if let Some(book) = &self.items_book {
            book.fold_digest(fold);
        }
        fold(u32::from(self.link.is_some()));
        if let Some(link) = &self.link {
            link.fold_digest(fold);
        }
        fold(self.entry_clock_bits);
        fold(self.selection_clock_bits);
        fold(self.child_rows_clock_bits);
        fold(self.party_back_clock_bits);
        fold(self.party_back_exit_bits.unwrap_or(u32::MAX));
        match self.dictionary {
            Some(wrapper) => {
                fold(1);
                fold(u32::from(wrapper.constructed));
                fold(wrapper.state as i32 as u32);
            }
            None => fold(0),
        }
        fold(self.idle_clock_bits);
        match self.map {
            Some(map) => {
                map.fold_digest(fold);
            }
            None => fold(0),
        }
        fold(
            self.map_region
                .as_ref()
                .map_or(u32::MAX, |region| region.points.len() as u32),
        );
        for window in [self.ctrl_info, self.ctrl_info_exit] {
            fold(window.map_or(u32::MAX, |window| window.clock_bits));
            fold(
                window
                    .and_then(|window| window.exit_bits)
                    .unwrap_or(u32::MAX),
            );
        }
        fold(match self.page {
            CampPage::Top => 0,
            CampPage::Status => 1,
            CampPage::PersonalStatus => 5,
            CampPage::Items => 2,
            CampPage::Link => 3,
            CampPage::Dictionary => 4,
            CampPage::Map => 5,
        });
        fold(u32::from(self.load_started));
        fold(self.load_wait_bits);
        if self.settings_sequence != 0
            || self.settings_request.is_some()
            || self.settings_stage.is_some()
            || self.settings_release_pending
        {
            // Preserve existing digests until this new host-modal owner is
            // first used, then retain its token and neutral-release state.
            fold(0x5345_5454);
            fold(u32::from(self.settings_request.is_some()));
            if let Some(request) = self.settings_request {
                fold(request.sequence as u32);
                fold((request.sequence >> 32) as u32);
                fold(request.opened_tick as u32);
                fold((request.opened_tick >> 32) as u32);
            }
            fold(self.settings_sequence as u32);
            fold((self.settings_sequence >> 32) as u32);
            fold(u32::from(self.settings_release_pending));
            fold(match self.settings_stage {
                None => 0,
                Some(CampSettingsStage::FadingOut) => 1,
                Some(CampSettingsStage::Active) => 2,
                Some(CampSettingsStage::Reinitializing) => 3,
                Some(CampSettingsStage::Returning) => 4,
            });
        }
        fold(match self.request {
            None => 0,
            Some(CampRequest::Tag(tag)) => 1 + u32::from(tag),
            Some(CampRequest::Save) => 9,
            Some(CampRequest::Load) => 10,
            Some(CampRequest::Settings) => 11,
            Some(CampRequest::Exit) => 12,
        });
        if let Some(choice) = self.save_load_choice {
            // Only a camp with mod feature `camp-save` opens the choice, so
            // other digests are unchanged.
            fold(0x4353_4C43);
            fold(u32::from(choice.selected));
            fold(choice.clock_bits);
        }
        fold(self.cursor_frame_bits);
        self.native_cursor.fold_digest(fold);
        for moved in &self.cursor_moves {
            fold(u32::from(moved.is_some()));
            if let Some(moved) = moved {
                fold(moved.from.map_or(u32::MAX, cursor_point_word));
                fold(cursor_point_word(moved.to));
                fold(moved.start_bits);
            }
        }
    }
    #[must_use]
    pub fn cursor_frame(&self) -> f32 {
        f32::from_bits(self.cursor_frame_bits)
    }
    /// The stop the camp cursor is on, or `None` while no cursor window of
    /// the ordinary camp owns it (dictionary, exit, map camp).
    #[must_use]
    pub fn cursor_point(&self) -> Option<CampCursorPoint> {
        if !self.active || self.kind != 3 || self.child_owns_screen() {
            return None;
        }
        match self.page {
            CampPage::Top => match self.save_load_choice {
                Some(choice) => Some(CampCursorPoint::TopSaveLoad(choice.selected)),
                None => (self.tag_visible(self.selection) != Some(false))
                    .then_some(CampCursorPoint::TopTag(self.selection)),
            },
            CampPage::Status => self
                .status_party
                .map(|cursor| CampCursorPoint::StatusCard(cursor.selected)),
            CampPage::PersonalStatus => self.status_personal.map(|personal| {
                if let Some(list) = personal.equipment.filter(|list| list.working) {
                    CampCursorPoint::EquipmentRow(list.row())
                } else if let Some(list) = personal.list.filter(|l| l.exit_bits.is_none()) {
                    if list.skills {
                        CampCursorPoint::SkillRow(list.row())
                    } else {
                        CampCursorPoint::CommandRow(list.row())
                    }
                } else if let Some(tec) = personal.tec {
                    CampCursorPoint::TecRow(tec.row)
                } else if let Some(abilities) = personal.abilities {
                    CampCursorPoint::AbilityRow(abilities.visible_row())
                } else if let Some(customize) = personal.customize {
                    CampCursorPoint::ShortcutRow(customize.row)
                } else if let Some(volty) = personal.volty {
                    CampCursorPoint::Volty(volty.row)
                } else {
                    CampCursorPoint::Personal(personal.focus)
                }
            }),
            CampPage::Items => {
                let items = self.items.as_ref()?;
                match self.items_focus? {
                    CampItemsFocus::Tabs => Some(CampCursorPoint::ItemsTab(items.tab.index())),
                    CampItemsFocus::List => Some(CampCursorPoint::ItemsRow(
                        items
                            .selected_row
                            .saturating_sub(items.first_visible_row)
                            .min(usize::from(u8::MAX)) as u8,
                    )),
                    CampItemsFocus::Action => {
                        Some(CampCursorPoint::ItemsAction(self.items_action?.selected))
                    }
                    CampItemsFocus::Count => {
                        Some(CampCursorPoint::ItemsCount(self.items_action?.step))
                    }
                    CampItemsFocus::LastAsk => Some(CampCursorPoint::ItemsAsk(u8::from(
                        !self.items_action?.ask_yes,
                    ))),
                    CampItemsFocus::Use => self.items_use.as_ref()?.cursor_point(),
                    _ => None,
                }
            }
            CampPage::Link => {
                use crate::message::window_link::LinkStage;
                let link = self.link.as_ref()?;
                if link.detail_id.is_some() {
                    return None;
                }
                match link.stage {
                    LinkStage::Navi => Some(CampCursorPoint::LinkNavi(link.slot)),
                    LinkStage::List => Some(CampCursorPoint::LinkList(link.list_cursor)),
                    LinkStage::Rank => Some(CampCursorPoint::LinkRank(link.rank_cursor)),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    pub fn track_cursor(&mut self, sync: f32) {
        if !self.active {
            return;
        }
        self.cursor_frame_bits = (self.cursor_frame() + sync.max(0.0)).to_bits();
        let Some(point) = self.cursor_point() else {
            return;
        };
        let last = self.cursor_moves.iter().rev().flatten().next().copied();
        if last.is_some_and(|last| last.to == point) {
            return;
        }
        self.cursor_moves.rotate_left(1);
        self.cursor_moves[3] = Some(CampCursorMove {
            from: last.map(|last| last.to),
            to: point,
            start_bits: self.cursor_frame_bits,
        });
    }
    pub fn run_native_cursor(
        &mut self,
        layout: &super::camp_cursor_layout::CampCursorLayout,
        wide: bool,
        sync: f32,
    ) -> bool {
        if !self.active || self.kind != 3 {
            return true;
        }
        let point = self.cursor_point();
        let target = point.and_then(|point| {
            layout
                .point_object(self, point, wide)
                .map(|object| (cursor_point_word(point), object.float_target()))
        });
        if point.is_some() && target.is_none() {
            return false;
        }
        self.native_cursor.run(target, sync);
        true
    }
    pub fn take_request(&mut self) -> Option<CampRequest> {
        if self.settings_stage.is_some() {
            return None;
        }
        self.request.take()
    }
}

#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CampEnvironment {
    pub clock: super::clock::ClockEnvironment,
    pub map_halt: u8,
    #[serde_as(as = "[_; crate::actors::ACTOR_SLOTS]")]
    pub actor_halts: [u8; crate::actors::ACTOR_SLOTS],

    pub display: Option<super::camp_display::CampDisplay>,

    pub windows: Option<super::camp_window_status::CampWindowStatus>,

    pub camera: Option<super::camp_camera::CampCameraSnapshot>,
    pub camera_halted: bool,
    pub scripts_halted: bool,
    /// Push ownership; restore only once on the matching return.
    pub audio_pushed: bool,
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct GameMode {
    /// A camp armor reload leaves the hero detached until the second exit
    /// admits loaded data, restores his position and restarts idle.
    pub equipment_return_pending: bool,
    /// The pending scene mode; zero means no mode change.
    pub pending: u8,
    /// The pending stage; the camp mode change handles 1/2/3.
    pub stage: u8,
    pub save_environment_live: bool,
    pub menu: CampMenu,
    pub environment: Option<CampEnvironment>,
}

impl GameMode {
    #[must_use]
    pub fn retained_bytes(&self) -> usize {
        self.menu.items_rows.as_ref().map_or(0, |rows| {
            rows.capacity() * std::mem::size_of::<crate::message::window_items::CampItemRow>()
        }) + self
            .menu
            .items
            .as_ref()
            .map_or(0, |items| items.retained_bytes())
            + self
                .menu
                .items_use
                .as_ref()
                .map_or(0, |child| child.retained_bytes())
            + self
                .menu
                .link
                .as_ref()
                .map_or(0, |link| link.retained_bytes())
            + self.environment.as_ref().map_or(0, |environment| {
                environment
                    .display
                    .as_ref()
                    .map_or(0, |display| display.retained_bytes())
                    + environment
                        .windows
                        .as_ref()
                        .map_or(0, |windows| windows.retained_bytes())
                    + environment
                        .camera
                        .as_ref()
                        .map_or(0, |camera| camera.retained_bytes())
            })
    }
    #[must_use]
    pub fn is_pristine(&self) -> bool {
        !self.equipment_return_pending
            && self.pending == 0
            && self.stage == 0
            && !self.save_environment_live
            && self.menu == CampMenu::default()
            && self.environment.is_none()
    }

    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(u32::from(self.equipment_return_pending));
        fold(u32::from(self.pending));
        fold(u32::from(self.stage));
        fold(u32::from(self.save_environment_live));
        self.menu.fold_digest(fold);
        if let Some(environment) = &self.environment {
            fold(1);
            for counter in environment.clock.counters {
                fold(counter as u32);
            }
            fold(u32::from(environment.clock.selected));
            for running in environment.clock.running {
                fold(u32::from(running));
            }
            fold(u32::from(environment.clock.enabled));
            fold(u32::from(environment.map_halt));
            fold(u32::from(environment.camera_halted));
            fold(u32::from(environment.scripts_halted));
            fold(u32::from(environment.audio_pushed));
            fold(u32::from(environment.display.is_some()));
            if let Some(display) = &environment.display {
                display.fold_digest(fold);
            }
            fold(u32::from(environment.windows.is_some()));
            if let Some(windows) = &environment.windows {
                windows.fold_digest(fold);
            }
            fold(u32::from(environment.camera.is_some()));
            if let Some(camera) = &environment.camera {
                camera.fold_digest(fold);
            }
            for halt in environment.actor_halts {
                fold(u32::from(halt));
            }
        } else {
            fold(0);
        }
    }

    pub fn request(
        &mut self,
        mode: u8,
        app: &mut ApplicationTasks,
        background_mode_low6: u8,
    ) -> ModeRequest {
        if self.pending != 0 {
            return ModeRequest::Busy;
        }
        if mode == 0 {
            return ModeRequest::Invalid;
        }
        if background_mode_low6 & 0x3f != 0 {
            return ModeRequest::BackgroundBusy;
        }
        if app.flags_174 & 0x0c != 0 {
            return ModeRequest::AppTransitionBusy;
        }
        if !matches!(mode, 3 | 4) {
            return ModeRequest::UnsupportedMode;
        }
        self.pending = mode;
        self.stage = 0;

        app.flags_176 &= !0x20;
        ModeRequest::Accepted
    }

    pub fn advance(&mut self, input: ModeInputs) -> Vec<ModeEffect> {
        if !matches!(self.pending, 3 | 4) {
            return Vec::new();
        }
        let mut effects = Vec::new();
        if self.stage == 0 {
            self.save_environment_live = true;
            self.stage = 1;
            effects.push(ModeEffect::SaveAndHalt);
        }
        match self.stage {
            1 => {
                effects.push(ModeEffect::BeginCamp);
                // The camp mode change: the hero save and
                // map-name stop need the field task live; the stage always
                // advances, so a battle Camp keeps the field return pose.
                if input.task_2_ready == 4 {
                    effects.push(ModeEffect::StopMapNameAndLoadCampAssets);
                }
                self.stage = 2;
            }
            2 if !input.fade_running => {
                effects.push(ModeEffect::RunCampTask);
                self.stage = 3;
            }
            3 if matches!(input.task_3_ready, 0 | 6) => {
                effects.push(ModeEffect::RestoreField);
                self.stage = 0;
                self.pending = 0;
                self.save_environment_live = false;
                self.menu = CampMenu::default();
            }
            _ => {}
        }
        effects
    }

    #[must_use]
    pub const fn owns_field_halt(&self) -> bool {
        self.save_environment_live
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/game_mode/tests.rs"]
mod tests;
