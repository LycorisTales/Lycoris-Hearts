use super::packet::SpeakerEntry;

pub const SLOTS: usize = 2;

pub const FIELD_OF_VIEW: f32 = f32::from_bits(0x3F06_0A92);

pub const ASPECT_FIFTEEN_FOURTEENTHS: f32 = f32::from_bits(0x3F89_2492);

pub const ASPECT_FOUR_THIRDS: f32 = f32::from_bits(0x3FAA_AAAB);

pub const WIDESCREEN_FACTOR: f32 = f32::from_bits(0x3FAA_AAAA);

pub const GS_Z_MIN: u32 = 0x00F0_1000;

pub const GS_Z_MAX: u32 = 0x00FB_FFFF;

pub const CAMERA_NUDGE_GAIN: f32 = 3.0;

pub const DEFAULT_OFFSET: [f32; 3] = [-60.0, 140.0, 300.0];

pub const OFFSET_RECORD_BYTES: usize = 24;

pub const ERASE_DELAY_FRAMES: f32 = 2.0;

pub const DEFAULT_FADE_FRAMES: f32 = 5.0;

pub const SLOT_FROM_TABLE: u8 = 0xFF;

pub const RELEASE_COUNT_NEVER: u16 = 0xFFFF;

pub const RELEASE_COUNT_DEFAULT: u16 = 2;

pub const CAMERA_SIDE_EXTREME: i8 = 100;

pub const CAMERA_SIDE_PHASE: f32 = f32::from_bits(0x4096_CBE4);

pub const TWO_PI: f32 = f32::from_bits(0x40C9_0FDB);

#[must_use]
pub const fn slot_from_camera_side(side: i8) -> u8 {
    if side >= 0 { 1 } else { 0 }
}

#[must_use]
pub fn camera_side_table(
    camera_position: [f32; 3],
    camera_look: [f32; 3],
    speakers: &[Option<[f32; 3]>],
) -> Vec<i8> {
    if speakers.is_empty() {
        return Vec::new();
    }

    use crate::{fall_control::ee, world::fall_ground};
    let yaw = fall_ground::atan2f(camera_look[2], camera_look[0]);
    let mut theta = fall_ground::fmodf(ee::sub(CAMERA_SIDE_PHASE, yaw), TWO_PI);
    if theta < 0.0 {
        theta = ee::add(theta, TWO_PI);
    }
    let [cos, sin] = crate::particles::math::fast_sincos(-theta);
    let sides: Vec<f32> = speakers
        .iter()
        .map(|world| {
            let Some(world) = *world else {
                return 0.0;
            };
            let dx = ee::sub(world[0], camera_position[0]);
            let dz = ee::sub(world[2], camera_position[2]);
            ee::add(ee::mul(dx, cos), ee::mul(dz, sin))
        })
        .collect();

    if sides.len() == 1 {
        let side = sides.first().copied().unwrap_or(0.0);
        return vec![if side < 0.0 {
            CAMERA_SIDE_EXTREME
        } else {
            -CAMERA_SIDE_EXTREME
        }];
    }
    let min = sides.iter().copied().fold(f32::MAX, f32::min);
    let max = sides.iter().copied().fold(f32::MIN, f32::max);
    let span = ee::sub(max, min);
    let mut table: Vec<i8> = sides
        .iter()
        .map(|side| {
            if *side == min {
                return CAMERA_SIDE_EXTREME;
            }
            if *side == max {
                return -CAMERA_SIDE_EXTREME;
            }

            let shifted = if min < 0.0 {
                ee::sub(*side, min)
            } else {
                *side
            };

            let scaled = ee::sub(ee::div(ee::mul(200., shifted), span), 100.);
            #[allow(clippy::cast_possible_truncation)]
            let byte = crate::camera_runtime::r5900::cvt_w_s(scaled) as i8;
            byte.wrapping_neg()
        })
        .collect();

    if table.windows(2).all(|pair| pair[0] == pair[1])
        && let Some(first) = table.first_mut()
    {
        *first = if *first >= 0 {
            first.saturating_sub(1)
        } else {
            first.saturating_add(1)
        };
    }
    table
}

pub const DISPLAY_BUFFER: (i16, i16) = (576, 416);

pub const PROJECTION_CENTRE: f32 = 2048.0;

pub const SCREEN_GAIN: f32 = 1.0;

pub const FAR_PLANE: f32 = f32::from_bits(0x4B7F_E3D0);

pub const NEAR_PLANE_DIVISOR: f32 = 16.0;

pub const BUSTUP_ZOOM: f32 = 1.0;

pub const CAMERA_NODE: &[u8] = b"BustupBase";

pub const POSITION_NODE: &[u8] = b"Bip01";

pub const CLONE_ID: u32 = 0x4000_00F0;

/// The framed portrait's clip box; slot 1's is the same box mirrored to the
/// screen's right.
#[must_use]
pub fn clone_scissor(variant: u8, slot: u8) -> Option<[i32; 4]> {
    if variant & 0x80 == 0 {
        return None;
    }
    let (width, height) = DISPLAY_BUFFER;
    let fx = f32::from(width) / 640.0;
    let fy = f32::from(height) / 480.0;
    let [x0, x1] = [(16.0 * fx) as i32, (194.0 * fx) as i32];
    let [x0, x1] = if slot & 1 == 1 {
        [i32::from(width) - x1, i32::from(width) - x0]
    } else {
        [x0, x1]
    };
    Some([x0, (292.0 * fy) as i32, x1, (466.0 * fy) as i32])
}

pub const PLAYER_CHARACTER: u16 = 9900;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BustupMode {
    Hide,

    Create,

    Erase,

    Ignored(u8),
}

impl BustupMode {
    #[must_use]
    pub const fn from_raw(raw: u8) -> Self {
        match raw {
            0 => Self::Hide,
            1 => Self::Create,
            2 => Self::Erase,
            other => Self::Ignored(other),
        }
    }
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Hide => "hide",
            Self::Create => "create",
            Self::Erase => "erase",
            Self::Ignored(_) => "ignored",
        }
    }
}

/// What a session could not do for a bust-up, once per run and by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BustupRefusal {
    CloneUnowned,

    OffsetTableUnowned,

    AutoRateUnowned,
}

impl BustupRefusal {
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::CloneUnowned => "session.bustup.clone_unowned",
            Self::OffsetTableUnowned => "session.bustup.offset_table_unowned",
            Self::AutoRateUnowned => "session.bustup.auto_rate_unowned",
        }
    }
    #[must_use]
    pub const fn detail(self) -> &'static str {
        match self {
            Self::CloneUnowned => {
                "the speaker is portrayed by a clone of the character (256, id | 0xF0) — the portrait is a second instance of the character's own model, not a texture. This session owns no clone operation, so the bust-up is created, slotted, posed and faded with no geometry, and no quad is invented for it"
            }
            Self::OffsetTableUnowned => {
                "each pose index reads a 24-byte offset record from the clone's model data; with no clone the offset falls back to (-60, 140, 300)"
            }
            Self::AutoRateUnowned => {
                "a fading bust-up stays alive only while the clone's transparency animation runs; with no clone the fade expires on its own authored duration"
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Bustup {
    pub character: SpeakerEntry,
    /// The flags byte, kept whole so a report can show it.
    pub flags: u8,
    /// The pose flags byte, kept whole.
    pub pose_flags: u8,
    /// The erase delay.
    pub erase_delay: f32,

    pub erase_fade: f32,
    /// The position scale: 1.0 when the variant has bit 0x20, else 0.0.
    pub position_scale: f32,
    /// Bit 4 of the variant.
    pub position_flag: bool,
    /// The variant last given at (re)initialisation, kept whole for the report.
    pub variant: u8,
    /// How long the fade has been running, once bit 3 is up.
    pub fade_clock: f32,
    /// The Run this bust-up was created on.
    pub created_tick: u64,

    pub offsets: Option<BustupOffsets>,

    pub clone: Option<crate::actors::ActorId>,
}

/// Flags bit 0: visible.
pub const FLAG_VISIBLE: u8 = 0x01;

pub const FLAG_ERASE_MASK: u8 = 0x06;
/// The erase count in flags bits 1-2 of a new bust-up. While it is set the clone stays
/// unrendered; each process step counts it down and the step that reaches 0 renders the clone.
pub const INIT_ERASE_COUNT: u8 = 2;
/// Flags bit 3: fading.
pub const FLAG_FADING: u8 = 0x08;

pub const FLAG_ROTATED: u8 = 0x10;
/// Flags bit 5.
pub const FLAG_VARIANT_HIGH: u8 = 0x20;
/// Flags bits 6-7, the slot.
pub const FLAG_SLOT_MASK: u8 = 0xC0;

impl Bustup {
    pub fn reinit(&mut self, slot: u8, variant: u8) {
        self.flags = (self.flags & !FLAG_SLOT_MASK) | ((slot & 3) << 6);
        self.flags &= !FLAG_FADING;
        self.flags = (self.flags & !FLAG_VARIANT_HIGH) | (((variant >> 7) & 1) << 5);
        self.flags = (self.flags & !FLAG_ROTATED) | (((variant >> 6) & 1) << 4);
        self.pose_flags = (self.pose_flags & !3) | (variant & 3);
        self.position_scale = if variant & 0x20 != 0 { 1.0 } else { 0.0 };
        self.position_flag = (variant >> 4) & 1 != 0;
        self.variant = variant;
    }

    #[must_use]
    pub const fn slot(&self) -> u8 {
        (self.flags >> 6) & 3
    }

    #[must_use]
    pub const fn pose(&self) -> u8 {
        self.pose_flags & 3
    }
    #[must_use]
    pub const fn visible(&self) -> bool {
        self.flags & FLAG_VISIBLE != 0
    }
    #[must_use]
    pub const fn fading(&self) -> bool {
        self.flags & FLAG_FADING != 0
    }

    #[must_use]
    pub fn settled(&self) -> bool {
        !self.fading() && self.erase_delay <= 0.0
    }

    #[must_use]
    pub fn offset(&self) -> [f32; 3] {
        match self.offsets {
            Some(offsets) => offsets.position(self.pose()),
            None => DEFAULT_OFFSET,
        }
    }

    #[must_use]
    pub fn offset_rotation(&self) -> [f32; 3] {
        if self.flags & FLAG_ROTATED == 0 {
            return [0.0; 3];
        }
        match self.offsets {
            Some(offsets) => offsets.rotation(self.pose()),
            None => [0.0; 3],
        }
    }

    #[must_use]
    pub fn camera_nudge(&self) -> [f32; 3] {
        let x = -CAMERA_NUDGE_GAIN * self.offset()[0];
        // Slot 1 negates it again, so the two slots face each other.
        let x = if self.slot() == 1 { -x } else { x };
        [x, 0.0, 0.0]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BustupOffsets {
    /// `[position.x, position.y, position.z, rotation.x, rotation.y,
    /// rotation.z]` per pose, as the block's own little-endian words.
    pub records: [[u32; 6]; BUSTUP_POSES],
}

pub const BUSTUP_POSES: usize = 4;

pub const OFFSET_TABLE_BASE: usize = 0x18;

impl BustupOffsets {
    /// Read the four records out of one `RCAD` block. `None` when the block is
    /// not a `CharaAttrData` or is too short for every pose; the caller then
    /// uses the default offset.
    #[must_use]
    pub fn from_chara_attr(block: &[u8]) -> Option<Self> {
        if block.get(..4)? != b"RCAD" {
            return None;
        }
        let mut records = [[0u32; 6]; BUSTUP_POSES];
        for (pose, record) in records.iter_mut().enumerate() {
            let base = OFFSET_TABLE_BASE + OFFSET_RECORD_BYTES * pose;
            for (lane, word) in record.iter_mut().enumerate() {
                let at = base + 4 * lane;
                let bytes = block.get(at..at.checked_add(4)?)?;
                *word = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            }
        }
        Some(Self { records })
    }

    #[must_use]
    pub fn position(&self, pose: u8) -> [f32; 3] {
        let record = self.records[usize::from(pose) & (BUSTUP_POSES - 1)];
        [
            f32::from_bits(record[0]),
            f32::from_bits(record[1]),
            f32::from_bits(record[2]),
        ]
    }

    #[must_use]
    pub fn rotation(&self, pose: u8) -> [f32; 3] {
        let record = self.records[usize::from(pose) & (BUSTUP_POSES - 1)];
        [
            f32::from_bits(record[3]),
            f32::from_bits(record[4]),
            f32::from_bits(record[5]),
        ]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BustupCamera {
    pub field_of_view: f32,
    pub aspect: f32,
    pub gs_z_min: u32,
    pub gs_z_max: u32,
    pub widescreen: bool,
    /// The draw window, `[x0, y0, x1, y1]` in GS units.
    pub window: [f32; 4],

    pub far_plane: f32,
}

impl BustupCamera {
    /// `width`/`height` are the display buffer's size; `widescreen` says whether
    /// widescreen presentation is enabled.
    #[must_use]
    pub fn configure(width: i16, height: i16, widescreen: bool) -> Self {
        let aspect = if width == 0 {
            0.0
        } else {
            ASPECT_FOUR_THIRDS * (ASPECT_FIFTEEN_FOURTEENTHS * f32::from(height)) / f32::from(width)
        };
        let (field_of_view, aspect) = if widescreen {
            (
                FIELD_OF_VIEW * WIDESCREEN_FACTOR,
                aspect * WIDESCREEN_FACTOR,
            )
        } else {
            (FIELD_OF_VIEW, aspect)
        };
        let half_width = f32::from(width / 2);
        let half_height = f32::from(height / 2);
        Self {
            field_of_view,
            aspect,
            gs_z_min: GS_Z_MIN,
            gs_z_max: GS_Z_MAX,
            widescreen,
            window: [
                PROJECTION_CENTRE - half_width,
                PROJECTION_CENTRE - half_height,
                PROJECTION_CENTRE + half_width,
                PROJECTION_CENTRE + half_height,
            ],
            far_plane: FAR_PLANE,
        }
    }

    #[must_use]
    pub fn scale_x(&self) -> f32 {
        (SCREEN_GAIN * BUSTUP_ZOOM) * ((self.window[2] - self.window[0]) / 2.0)
            / (self.field_of_view / 2.0).tan()
    }

    #[must_use]
    pub fn scale_y(&self) -> f32 {
        self.scale_x() * self.aspect
    }

    #[must_use]
    pub fn near_plane(&self) -> f32 {
        self.scale_x() / NEAR_PLANE_DIVISOR
    }

    #[must_use]
    pub fn centre(&self, nudge: [f32; 3]) -> [f32; 2] {
        [PROJECTION_CENTRE - nudge[0], PROJECTION_CENTRE - nudge[1]]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CloneAttachment {
    pub actor: crate::actors::ActorId,
    pub offsets: Option<BustupOffsets>,
    /// The clone's no-render flag, which a new bust-up copies into its flags
    /// bit 0 for a clone with a model.
    pub no_render: bool,
}

/// One request applied or refused, for the report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BustupRequest {
    pub tick: u64,
    pub character: SpeakerEntry,
    pub slot: u8,
    pub mode_raw: u8,
    pub variant: u8,
    pub applied: bool,
    /// The call site the request came through, for the report.
    pub call_site: u32,
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BustupRuntime {
    slots: [Option<Bustup>; SLOTS],
    /// The whole control refuses while this is set.
    pub suspended: bool,
    /// The camera pair, configured once per display change.
    pub camera: Option<BustupCamera>,
    pub requests: Vec<BustupRequest>,
    pub created: u64,
    pub reinitialised: u64,
    pub hidden: u64,
    pub erased: u64,
    pub deleted: u64,
    pub ignored: u64,

    pub speaker_modes: [u64; 4],

    retired: Vec<crate::actors::ActorId>,
    refusals: Vec<BustupRefusal>,
    /// Clones a visible visibility call reached, in call order, for the
    /// world to hide their "SHADOW" objects.
    shadow_hides: Vec<crate::actors::ActorId>,
    /// Clones whose position was set, in call order, for the world to move
    /// their anchors: at creation, on a slot move, and on each process step
    /// once no erase delay holds it.
    set_positions: Vec<crate::actors::ActorId>,
}

impl BustupRuntime {
    /// The visibility call after the flags' bit 0 is stored: visible with
    /// erase bits 1-2 clear, the clone is rendered and its "SHADOW" objects are
    /// hidden. Creation, the default clone setup and the process step call it.
    fn set_visiblity_call(&mut self, index: usize) {
        if let Some(bustup) = self.slots.get(index).and_then(Option::as_ref)
            && bustup.visible()
            && bustup.flags & FLAG_ERASE_MASK == 0
            && let Some(clone) = bustup.clone
        {
            self.shadow_hides.push(clone);
        }
    }

    /// Drain the clones whose "SHADOW" objects a visibility call hid.
    pub fn take_shadow_hides(&mut self) -> Vec<crate::actors::ActorId> {
        std::mem::take(&mut self.shadow_hides)
    }

    /// Drain the clones a position call reached, in call order.
    pub fn take_set_positions(&mut self) -> Vec<crate::actors::ActorId> {
        std::mem::take(&mut self.set_positions)
    }

    /// The default clone setup: visible, then the position call.
    fn set_default_clone_param(&mut self, index: usize) {
        if let Some(bustup) = self.slots.get_mut(index).and_then(Option::as_mut) {
            bustup.flags |= FLAG_VISIBLE;
        }
        self.set_visiblity_call(index);
        if let Some(clone) = self
            .slots
            .get(index)
            .and_then(Option::as_ref)
            .and_then(|bustup| bustup.clone)
        {
            self.set_positions.push(clone);
        }
    }

    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn slots(&self) -> &[Option<Bustup>; SLOTS] {
        &self.slots
    }

    #[must_use]
    pub fn live(&self) -> usize {
        self.slots.iter().flatten().count()
    }

    #[must_use]
    pub fn search(&self, character: SpeakerEntry) -> Option<(usize, &Bustup)> {
        self.slots
            .iter()
            .enumerate()
            .find_map(|(index, slot)| match slot {
                Some(bustup) if bustup.character == character => Some((index, bustup)),
                _ => None,
            })
    }

    #[must_use]
    pub fn balloon_mirror(&self, player: SpeakerEntry) -> Option<u8> {
        let (_, bustup) = self.search(player)?;

        bustup.visible().then(|| bustup.slot())
    }

    #[must_use]
    pub fn refusals(&self) -> &[BustupRefusal] {
        &self.refusals
    }

    fn refuse(&mut self, refusal: BustupRefusal) {
        if !self.refusals.contains(&refusal) {
            self.refusals.push(refusal);
        }
    }

    pub fn configure_camera(&mut self, width: i16, height: i16, widescreen: bool) {
        self.camera = Some(BustupCamera::configure(width, height, widescreen));
    }

    #[allow(clippy::too_many_arguments)]
    pub fn disp(
        &mut self,
        tick: u64,
        character: SpeakerEntry,
        slot: u8,
        mode_raw: u8,
        variant: u8,
        fade: f32,
        call_site: u32,
        clone: Option<CloneAttachment>,
    ) -> bool {
        if self.suspended {
            self.requests.push(BustupRequest {
                tick,
                character,
                slot,
                mode_raw,
                variant,
                applied: false,
                call_site,
            });
            return false;
        }
        let mode = BustupMode::from_raw(mode_raw);
        let applied = match mode {
            BustupMode::Hide => {
                if let Some((index, _)) = self.search(character) {
                    self.set_visibility(index, false);
                    self.hidden = self.hidden.saturating_add(1);
                }
                true
            }
            BustupMode::Create => self.create(tick, character, slot, variant, clone),
            BustupMode::Erase => {
                if let Some((index, _)) = self.search(character) {
                    self.erase_start(index, ERASE_DELAY_FRAMES, fade);
                    self.erased = self.erased.saturating_add(1);
                }
                true
            }
            BustupMode::Ignored(_) => {
                self.ignored = self.ignored.saturating_add(1);
                true
            }
        };
        self.requests.push(BustupRequest {
            tick,
            character,
            slot,
            mode_raw,
            variant,
            applied,
            call_site,
        });
        applied
    }

    pub fn create(
        &mut self,
        tick: u64,
        character: SpeakerEntry,
        slot: u8,
        variant: u8,
        clone: Option<CloneAttachment>,
    ) -> bool {
        let slot_index = usize::from(slot & 1);
        match self.search(character) {
            None => {
                let Some(clone) = clone else {
                    self.refuse(BustupRefusal::CloneUnowned);
                    return false;
                };
                if clone.offsets.is_none() {
                    self.refuse(BustupRefusal::OffsetTableUnowned);
                }

                // A new bust-up: bit 3 clear, bit 0 from the clone's no-render
                // flag and the erase count 2 in bits 1-2, which reinitialising
                // leaves alone; the default clone setup then sets bit 0. A
                // clone always has its model (create_clone refuses a source
                // without one).
                let init_bit = clone.no_render;
                let mut bustup = Bustup {
                    character,

                    flags: u8::from(init_bit) | (INIT_ERASE_COUNT << 1),
                    pose_flags: 0,
                    erase_delay: 0.0,
                    erase_fade: 0.0,
                    position_scale: 0.0,
                    position_flag: false,
                    variant,
                    fade_clock: 0.0,
                    created_tick: tick,
                    offsets: clone.offsets,
                    clone: Some(clone.actor),
                };
                bustup.reinit(slot, variant);
                if self.slots[slot_index].is_some() {
                    self.retire(slot_index);
                }
                self.slots[slot_index] = Some(bustup);
                // The default clone setup finds the erase count set, so the
                // clone stays unrendered and no shadow is hidden; the position
                // call places the clone inside this call.
                self.set_default_clone_param(slot_index);
                self.created = self.created.saturating_add(1);
                true
            }
            Some((index, existing)) => {
                let existing_slot = existing.slot();

                if let Some(bustup) = self.slots[index].as_mut() {
                    if bustup.erase_delay > 0.0 || bustup.fading() {
                        bustup.flags &= !FLAG_FADING;
                        bustup.fade_clock = 0.0;
                    }
                    bustup.erase_delay = 0.0;
                }
                if existing_slot == (slot & 3) {
                    return true;
                }
                let moved = self.slots[index].take();
                if let Some(mut bustup) = moved {
                    bustup.reinit(slot, variant);
                    bustup.flags |= FLAG_VISIBLE;
                    if self.slots[slot_index].is_some() {
                        self.retire(slot_index);
                    }
                    self.slots[slot_index] = Some(bustup);
                    // A slot move: a visibility call, then the default clone
                    // setup (another visibility call and the position call):
                    // the moved clone is placed inside this call, not at the
                    // next process step.
                    self.set_visiblity_call(slot_index);
                    self.set_default_clone_param(slot_index);
                    self.reinitialised = self.reinitialised.saturating_add(1);
                }
                true
            }
        }
    }

    pub fn set_visibility(&mut self, index: usize, visible: bool) {
        if let Some(bustup) = self.slots.get_mut(index).and_then(Option::as_mut) {
            bustup.flags = (bustup.flags & !FLAG_VISIBLE) | u8::from(visible);
        }
    }

    pub fn erase_start(&mut self, index: usize, delay: f32, fade: f32) {
        let mut delete = false;
        if let Some(bustup) = self.slots.get_mut(index).and_then(Option::as_mut) {
            bustup.erase_delay = delay;
            bustup.erase_fade = fade;
            if delay <= 0.0 {
                if fade > 0.0 {
                    bustup.flags |= FLAG_FADING;
                    bustup.fade_clock = 0.0;
                } else {
                    delete = true;
                }
            }
        }
        if delete {
            self.retire(index);
        }
    }

    pub(crate) fn unregister_clone(&mut self, id: crate::actors::ActorId) {
        for slot in &mut self.slots {
            if slot.is_some_and(|portrait| portrait.clone == Some(id)) {
                *slot = None;
                self.deleted = self.deleted.saturating_add(1);
            }
        }
        self.shadow_hides.retain(|&actor| actor != id);
        self.set_positions.retain(|&actor| actor != id);
    }

    fn retire(&mut self, index: usize) {
        if let Some(bustup) = self.slots.get(index).and_then(|slot| slot.as_ref())
            && let Some(clone) = bustup.clone
        {
            self.retired.push(clone);
        }
        if let Some(slot) = self.slots.get_mut(index) {
            *slot = None;
        }
        self.deleted = self.deleted.saturating_add(1);
    }

    /// Drain the clones whose bust-up has gone, for the world to delete.
    pub fn take_retired(&mut self) -> Vec<crate::actors::ActorId> {
        std::mem::take(&mut self.retired)
    }

    pub fn run(&mut self, sync: f32) {
        let mut fading_seen = false;
        for index in 0..SLOTS {
            let Some(bustup) = self.slots[index].as_mut() else {
                continue;
            };

            let erase = (bustup.flags & FLAG_ERASE_MASK) >> 1;
            if erase != 0 {
                // The erase count counts down modulo 4.
                let next = erase.wrapping_add(0xFF) & 3;
                bustup.flags = (bustup.flags & !FLAG_ERASE_MASK) | (next << 1);
                // The count reaching 0 runs the visibility call with flags
                // bit 0.
                if next == 0
                    && bustup.visible()
                    && let Some(clone) = bustup.clone
                {
                    self.shadow_hides.push(clone);
                }
            }
            let mut delete = false;
            // While the erase delay runs the step returns before the child
            // checks and the position call, also in the step that starts the
            // fade. A fade still working and a settled bust-up go on to them.
            let mut position = false;
            if bustup.erase_delay > 0.0 {
                bustup.erase_delay -= sync;
                if bustup.erase_delay <= 0.0 {
                    if bustup.erase_fade > 0.0 {
                        bustup.flags |= FLAG_FADING;
                        bustup.fade_clock = 0.0;
                    } else {
                        delete = true;
                    }
                }
            } else if bustup.fading() {
                fading_seen = true;
                bustup.fade_clock += sync;
                if bustup.fade_clock >= bustup.erase_fade {
                    delete = true;
                } else {
                    position = true;
                }
            } else {
                position = true;
            }
            let clone = bustup.clone;
            if delete {
                self.retire(index);
            } else if position && let Some(clone) = clone {
                // The position call.
                self.set_positions.push(clone);
            }
        }
        if fading_seen {
            self.refuse(BustupRefusal::AutoRateUnowned);
        }
    }

    pub fn reset(&mut self) {
        for index in 0..SLOTS {
            if let Some(bustup) = self.slots[index]
                && let Some(clone) = bustup.clone
            {
                self.retired.push(clone);
            }
        }
        self.slots = [None, None];
        self.set_positions.clear();
    }

    /// The publication.
    #[must_use]
    pub fn publish(&self) -> BustupSnapshot {
        BustupSnapshot {
            slots: self
                .slots
                .iter()
                .map(|slot| {
                    slot.map(|bustup| BustupSlotSnapshot {
                        character: bustup.character,
                        slot: bustup.slot(),
                        flags: bustup.flags,
                        pose: bustup.pose(),
                        variant: bustup.variant,
                        visible: bustup.visible(),
                        fading: bustup.fading(),
                        erase_delay: bustup.erase_delay,
                        erase_fade: bustup.erase_fade,
                        fade_clock: bustup.fade_clock,
                        offset: bustup.offset(),
                        offset_rotation: bustup.offset_rotation(),
                        camera_nudge: bustup.camera_nudge(),
                        centre: self.camera.map_or([PROJECTION_CENTRE; 2], |camera| {
                            camera.centre(bustup.camera_nudge())
                        }),
                        clone: bustup.clone,
                        offsets_resolved: bustup.offsets.is_some(),
                        created_tick: bustup.created_tick,
                    })
                })
                .collect(),
            camera: self.camera.map(|camera| BustupCameraSnapshot {
                field_of_view: camera.field_of_view,
                aspect: camera.aspect,
                gs_z_min: camera.gs_z_min,
                gs_z_max: camera.gs_z_max,
                widescreen: camera.widescreen,
                window: camera.window,
                scale: [camera.scale_x(), camera.scale_y()],
                near_far: [camera.near_plane(), camera.far_plane],
            }),
            created: self.created,
            reinitialised: self.reinitialised,
            hidden: self.hidden,
            erased: self.erased,
            deleted: self.deleted,
            ignored: self.ignored,
            requests: self.requests.len(),
            request_log: self.requests.clone(),
            speaker_modes: self.speaker_modes,
            refusals: self
                .refusals
                .iter()
                .map(|refusal| refusal.code().to_owned())
                .collect(),
        }
    }
}

/// One published slot.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BustupSlotSnapshot {
    pub character: SpeakerEntry,
    pub slot: u8,
    pub flags: u8,
    pub pose: u8,
    pub variant: u8,
    pub visible: bool,
    pub fading: bool,
    pub erase_delay: f32,
    pub erase_fade: f32,
    pub fade_clock: f32,
    pub offset: [f32; 3],
    pub offset_rotation: [f32; 3],
    pub camera_nudge: [f32; 3],

    pub centre: [f32; 2],

    pub clone: Option<crate::actors::ActorId>,
    pub offsets_resolved: bool,
    pub created_tick: u64,
}

/// The published camera pair.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BustupCameraSnapshot {
    pub field_of_view: f32,
    pub aspect: f32,
    pub gs_z_min: u32,
    pub gs_z_max: u32,
    pub widescreen: bool,
    /// The draw window.
    pub window: [f32; 4],
    /// The x scale, and `sx * aspect`.
    pub scale: [f32; 2],
    /// The near and far planes.
    pub near_far: [f32; 2],
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BustupSnapshot {
    pub slots: Vec<Option<BustupSlotSnapshot>>,
    pub camera: Option<BustupCameraSnapshot>,
    pub created: u64,
    pub reinitialised: u64,
    pub hidden: u64,
    pub erased: u64,
    pub deleted: u64,
    pub ignored: u64,
    pub requests: usize,

    pub request_log: Vec<BustupRequest>,

    pub speaker_modes: [u64; 4],
    pub refusals: Vec<String>,
}

impl BustupSnapshot {
    #[must_use]
    pub fn search(&self, character: SpeakerEntry) -> Option<&BustupSlotSnapshot> {
        self.slots
            .iter()
            .flatten()
            .find(|slot| slot.character == character)
    }

    #[must_use]
    pub fn name_plate_mirrored(&self, character: SpeakerEntry) -> bool {
        self.search(character).is_some_and(|slot| slot.slot != 1)
    }
}

#[cfg(test)]
#[path = "../../tests/unit/message/bustup/tests.rs"]
mod tests;
