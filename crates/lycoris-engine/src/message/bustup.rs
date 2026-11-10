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

    let yaw = camera_look[2].atan2(camera_look[0]);
    let mut theta = (CAMERA_SIDE_PHASE - yaw) % TWO_PI;
    if theta < 0.0 {
        theta += TWO_PI;
    }
    let (sin, cos) = (-theta).sin_cos();
    let sides: Vec<f32> = speakers
        .iter()
        .map(|world| {
            let Some(world) = *world else {
                return 0.0;
            };
            let dx = world[0] - camera_position[0];
            let dz = world[2] - camera_position[2];
            dx.mul_add(cos, dz * sin)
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
    let span = max - min;
    let mut table: Vec<i8> = sides
        .iter()
        .map(|side| {
            if *side == min {
                return CAMERA_SIDE_EXTREME;
            }
            if *side == max {
                return -CAMERA_SIDE_EXTREME;
            }

            let shifted = if min < 0.0 { side - min } else { *side };

            let scaled = 200.0 * shifted / span - 100.0;
            #[allow(clippy::cast_possible_truncation)]
            let byte = scaled as i32 as i8;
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

#[must_use]
pub fn clone_scissor(variant: u8) -> Option<[i32; 4]> {
    if variant & 0x80 == 0 {
        return None;
    }
    let (width, height) = DISPLAY_BUFFER;
    let fx = f32::from(width) / 640.0;
    let fy = f32::from(height) / 480.0;
    Some([
        (16.0 * fx) as i32,
        (292.0 * fy) as i32,
        (194.0 * fx) as i32,
        (466.0 * fy) as i32,
    ])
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
                "init portrays the speaker by create clone character(chara, 256, id | 0xF0) — the portrait is a second instance of the character's own model, not a texture. This session owns no clone operation, so the bust-up is created, slotted, posed and faded with no geometry, and no quad is invented for it"
            }
            Self::OffsetTableUnowned => {
                "get chara offset reads a 24-byte record per pose index out of [[clone+0x50]+0x70]; with no clone the console's own null arm applies and the offset is (-60, 140, 300)"
            }
            Self::AutoRateUnowned => {
                "talk bustup process keeps a fading bust-up alive only while is working reports the clone's transparent animation running; with no clone the fade expires on its own authored duration"
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Bustup {
    pub character: SpeakerEntry,
    /// `+0x10` whole, so a report can show the byte the console holds.
    pub flags: u8,
    /// `+0x11` whole.
    pub pose_flags: u8,
    /// `+0x14`, the erase delay.
    pub erase_delay: f32,

    pub erase_fade: f32,
    /// `+0x1C`, `ReInit`'s `(variant & 0x20) ? 1.0f : 0.0f`.
    pub position_scale: f32,
    /// `+0x20`, `ReInit`'s `((variant >> 4) & 1) != 0`.
    pub position_flag: bool,
    /// The variant `ReInit` was last given, kept whole for the report.
    pub variant: u8,
    /// How long the fade has been running, once bit 3 is up.
    pub fade_clock: f32,
    /// The Run this bust-up was created on.
    pub created_tick: u64,

    pub offsets: Option<BustupOffsets>,

    pub clone: Option<crate::actors::ActorId>,
}

/// `+0x10` bit 0.
pub const FLAG_VISIBLE: u8 = 0x01;

pub const FLAG_ERASE_MASK: u8 = 0x06;
/// `+0x10` bits 1-2 as `CTalkBustup::Init` leaves a new bust-up (USA
/// 2F0460..2F0490: `(flags & ~6) | 4`). `SetDefaultCloneParam`'s
/// `SetVisiblity(1)` (2F0318) then finds them set and keeps the clone
/// unrendered (2EF7F8..2EF840); `Process` counts them down (2EFCE0..2EFD00)
/// and its call that reaches 0 renders the clone (2EFD10..2EFD1C).
pub const INIT_ERASE_COUNT: u8 = 2;
/// `+0x10` bit 3.
pub const FLAG_FADING: u8 = 0x08;

pub const FLAG_ROTATED: u8 = 0x10;
/// `+0x10` bit 5.
pub const FLAG_VARIANT_HIGH: u8 = 0x20;
/// `+0x10` bits 6-7, the slot.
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
    /// not a `CharaAttrData` or is too short for every pose — the console's own
    /// null arm is then the caller's fallback.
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
    /// `SetDefaultCameraPara`'s draw window, `[x0, y0, x1, y1]` in GS units
    /// (`+0x290`, `+0x294`, `+0x2A0`, `+0x2A4`).
    pub window: [f32; 4],

    pub far_plane: f32,
}

impl BustupCamera {
    /// `width`/`height` are the display buffer's `+0x3C6C`/`+0x3C6E`;
    /// Whether widescreen presentation is enabled.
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
    /// The clone's `+0x0A` bit 0 (its no-render flag: CheckChildCharacter1
    /// copies it and hands it to SetNoRenderFlag, USA2EFB60..2EFBA0), which
    /// `CTalkBustup::Init` copies into `+0x10` bit 0 for a clone with a model
    /// (`[clone+0x58]`, 2F0434..2F0454).
    pub no_render: bool,
}

/// One request the port applied or refused, for the report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BustupRequest {
    pub tick: u64,
    pub character: SpeakerEntry,
    pub slot: u8,
    pub mode_raw: u8,
    pub variant: u8,
    pub applied: bool,
    /// The `jal` site the request came through.
    pub call_site: u32,
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BustupRuntime {
    slots: [Option<Bustup>; SLOTS],
    /// `+0x45`: the whole control refuses while this is set.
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
    /// Clones a visible SetVisiblity call reached, in call order, for the
    /// world to apply SetVisibilityWithChild(0.0, "SHADOW") to.
    shadow_hides: Vec<crate::actors::ActorId>,
    /// Clones whose `CTalkBustup::SetPosition` (USA2EF650) ran, in call
    /// order, for the world to move their anchors: SetDefaultCloneParam's
    /// call (2F0378) from Init and from a slot move's ReInit (2EFFCC), and
    /// Process's (2EFDE8) once no erase delay holds it.
    set_positions: Vec<crate::actors::ActorId>,
}

impl BustupRuntime {
    /// CTalkBustup::SetVisiblity 2EF7C0 after its +0x10 bit-0 store: visible
    /// with erase bits 1-2 clear, the clone takes SetNoRenderFlagWithChild
    /// (false) and SetVisibilityWithChild(0.0, "SHADOW", false, false)
    /// (2EF808..2EF82C). Create 2EED7C, SetDefaultCloneParam 2F0318 and
    /// Process 2EFD1C call it.
    fn set_visiblity_call(&mut self, index: usize) {
        if let Some(bustup) = self.slots.get(index).and_then(Option::as_ref)
            && bustup.visible()
            && bustup.flags & FLAG_ERASE_MASK == 0
            && let Some(clone) = bustup.clone
        {
            self.shadow_hides.push(clone);
        }
    }

    /// Drain the clones whose "SHADOW" objects a SetVisiblity call hid.
    pub fn take_shadow_hides(&mut self) -> Vec<crate::actors::ActorId> {
        std::mem::take(&mut self.shadow_hides)
    }

    /// Drain the clones a `SetPosition` call reached, in call order.
    pub fn take_set_positions(&mut self) -> Vec<crate::actors::ActorId> {
        std::mem::take(&mut self.set_positions)
    }

    /// `CTalkBustup::SetDefaultCloneParam` USA2F02B0: `SetVisiblity(1)`
    /// (2F0318), then `SetPosition` (2F0378).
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
                if clone.is_none() {
                    self.refuse(BustupRefusal::CloneUnowned);
                }
                if clone.is_none_or(|clone| clone.offsets.is_none()) {
                    self.refuse(BustupRefusal::OffsetTableUnowned);
                }

                // CTalkBustup::Init 2F0418..2F0490: bit 3 clear, bit 0 from
                // the clone (`[clone+0x58] ? [clone+0x0A] & 1 : 1`,
                // 2F0434..2F0454) and the erase count 2 in bits 1-2, which
                // ReInit (2EFEF0) leaves alone. ReInit's SetDefaultCloneParam
                // then sets bit 0 (2F0318). A port clone always has its model
                // (create_clone refuses a source without one); with no clone
                // the console's Init fails, and the port keeps bit 0 set.
                let init_bit = clone.is_none_or(|clone| clone.no_render);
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
                    offsets: clone.and_then(|clone| clone.offsets),
                    clone: clone.map(|clone| clone.actor),
                };
                bustup.reinit(slot, variant);
                if self.slots[slot_index].is_some() {
                    self.retire(slot_index);
                }
                self.slots[slot_index] = Some(bustup);
                // ReInit 2EFFCC -> SetDefaultCloneParam: SetVisiblity(1)
                // (2F0318) finds the erase count set, so it takes the
                // unrendered arm (2EF838) and hides no shadow; SetPosition
                // (2F0378) places the clone inside this call.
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
                    // Create 2EED7C: SetVisiblity(1), then ReInit 2EED8C,
                    // whose SetDefaultCloneParam (2EFFCC) calls SetVisiblity(1)
                    // again and SetPosition: the moved clone is placed inside
                    // this call, not at the next Process.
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
                // 2EFCE8..2EFCF0: `addiu v1, v0, 0xff; andi v1, v1, 3`.
                let next = erase.wrapping_add(0xFF) & 3;
                bustup.flags = (bustup.flags & !FLAG_ERASE_MASK) | (next << 1);
                // Process 2EFD10..2EFD1C: the count reaching 0 calls
                // SetVisiblity(+0x10 bit 0).
                if next == 0
                    && bustup.visible()
                    && let Some(clone) = bustup.clone
                {
                    self.shadow_hides.push(clone);
                }
            }
            let mut delete = false;
            // Process 2EFD28..2EFD80: while the erase delay runs the call
            // returns before the child checks and SetPosition, also in the
            // call that starts the fade. A fade still working (2EFD88..2EFDC4)
            // and a settled bust-up go on to them (2EFDD0..2EFDE8).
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
                // SetPosition 2EFDE8.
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
    /// `+0x290`/`+0x294`/`+0x2A0`/`+0x2A4`, the draw window.
    pub window: [f32; 4],
    /// `+0x278`, and `sx * aspect`.
    pub scale: [f32; 2],
    /// `+0x298` and `+0x2A8`.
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
