use lycoris_formats::{
    chain::Segment,
    palette_morph::{self, Applied, Limits, Record},
    texture_order::{self, OrderRecord, ScrollRecord, TextureOrder},
};
use std::io;

use crate::texture_animation::{
    AnimationKind, TextureAnimationId, TextureAnimationStore, TextureFrameUpdate, frame_dispatch,
};

fn unsupported(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, message)
}
fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

pub const SLOT_FLAGS: usize = 32;

pub const SLOT_FLAG_SCROLL: u8 = 1;

pub const SLOT_FLAG_PALETTE_MORPH: u8 = 2;

pub const MORPH_CHANNEL_SCALE: f32 = f32::from_bits(0x3C23_D70A);

pub const SPECIAL_CLIP_TO_UV: u16 = 1;

pub const SPECIAL_PROJECTOR: u16 = 2;

pub const SPECIAL_UV_SHIFT: u16 = 4;

pub const INVERSE_TAU: f32 = texture_order::SCROLL_INVERSE_TAU;

// ---------------------------------------------------------------------------
// Colour rate
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ColourRate {
    /// `+0x560`, the base rate.
    pub base: [f32; 4],
    /// `+0x570`, the slot FAS channel types 37..39 and 42..44 drive.
    pub multiplier: [f32; 4],
    /// `+0x820` and `+0x830`, programmable slots 1 and 2.
    pub programmable: [[f32; 4]; 2],
    /// `+0x580`, the product in the engine's own multiplication order.
    pub combined: [f32; 4],

    pub extend_transparent: u8,
}

impl Default for ColourRate {
    fn default() -> Self {
        let mut rate = Self {
            base: [1.0; 4],
            multiplier: [1.0; 4],
            programmable: [[1.0; 4]; 2],
            combined: [1.0; 4],
            extend_transparent: 0,
        };
        rate.calculate();
        rate
    }
}

impl ColourRate {
    pub fn calculate(&mut self) {
        let mut combined: [f32; 4] = std::array::from_fn(|i| self.base[i] * self.multiplier[i]);
        for slot in self.programmable {
            combined = std::array::from_fn(|i| combined[i] * slot[i]);
        }
        self.combined = combined;
        // `c.lt.s`/`bc1f`: a NaN w compares false and leaves the object opaque.
        self.extend_transparent = if combined[3] < 1.0 { 2 } else { 0 };
    }

    pub fn set_programmable(&mut self, index: usize, value: [f32; 4]) -> io::Result<bool> {
        if !value.iter().all(|v| v.is_finite()) {
            return Err(unsupported("nonfinite programmable colour rate"));
        }
        match index {
            0 => self.multiplier = value,
            1 | 2 => self.programmable[index - 1] = value,
            _ => return Ok(false),
        }
        self.calculate();
        Ok(true)
    }

    pub fn set_multiplier_lane(&mut self, lane: usize, value: f32) -> io::Result<()> {
        if !value.is_finite() {
            return Err(unsupported("nonfinite colour rate lane"));
        }
        *self
            .multiplier
            .get_mut(lane)
            .ok_or_else(|| invalid("colour rate lane out of range"))? = value;
        self.calculate();
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Texture scroll
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScrollWindow {
    pub origin: [i32; 2],

    pub far: [i32; 2],

    pub extent: [i32; 2],
    /// The counters after reduction, before the origin is added.
    pub reduced: [i32; 2],

    pub mode: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScrollAnimation {
    pub record: ScrollRecord,

    pub index: u8,
    /// `anim+0x2F0` and `anim+0x2F4`, the integer scroll counters.
    pub offset: [i32; 2],
}

impl ScrollAnimation {
    pub fn new(record: ScrollRecord, index: u8) -> Self {
        Self {
            record,
            index,

            offset: [0, 0],
        }
    }

    pub fn kind(&self) -> AnimationKind {
        AnimationKind::Scroll
    }

    pub fn write_counter(&mut self, lane: u8, value: i32) {
        let index = usize::from(lane & 0xf != 0);
        self.offset[index] = value;
    }

    pub fn camera_counters(&mut self, axis: [f32; 3], to_camera: [f32; 3]) -> io::Result<()> {
        self.offset = texture_order::camera_scroll_counters(&self.record, axis, to_camera)?;
        Ok(())
    }

    pub fn span(&self) -> io::Result<[i32; 2]> {
        let width = self.record.window[2].wrapping_sub(self.record.window[0]);
        let height = self.record.window[3].wrapping_sub(self.record.window[1]);
        if width <= 0 || height <= 0 {
            return Err(invalid("texture scroll window has no positive span"));
        }
        Ok([width, height])
    }

    pub fn window(&self) -> io::Result<ScrollWindow> {
        let span = self.span()?;
        let extent = [self.record.window[2], self.record.window[3]];
        if extent[0] == 0 || extent[1] == 0 {
            return Err(invalid("texture scroll extent divides by zero"));
        }
        let mut reduced = [0i32; 2];
        for lane in 0..2 {
            let raised = raise_non_negative(self.offset[lane], span[lane]);
            reduced[lane] = raised.wrapping_rem(extent[lane]);
        }
        Ok(ScrollWindow {
            origin: [
                self.record.window[0].wrapping_add(reduced[0]),
                self.record.window[1].wrapping_add(reduced[1]),
            ],
            far: self.record.far,
            extent,
            reduced,
            mode: self.record.mode,
        })
    }
}

fn raise_non_negative(value: i32, span: i32) -> i32 {
    if value >= 0 {
        return value;
    }
    let magnitude = value.wrapping_neg();
    let quotient = magnitude.wrapping_div(span).wrapping_add(1);
    value.wrapping_add(quotient.wrapping_mul(span))
}

// ---------------------------------------------------------------------------
// Palette morph
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MorphAnimation {
    pub record: Record,

    pub index: u8,

    pub id: u32,
    parameter: f32,
}

impl MorphAnimation {
    pub fn new(record: Record, index: u8) -> Self {
        Self {
            record,
            index,
            id: record.word_08,
            parameter: record.parameter(),
        }
    }

    pub fn kind(&self) -> AnimationKind {
        AnimationKind::PaletteMorph
    }

    pub fn parameter(&self) -> f32 {
        self.parameter
    }

    pub fn set_parameter(&mut self, value: f32) -> io::Result<()> {
        if !value.is_finite() {
            return Err(unsupported("nonfinite palette morph parameter"));
        }
        self.parameter = value;
        Ok(())
    }

    /// SAF channel types 76/77/78: the sampled value scaled by
    /// [`MORPH_CHANNEL_SCALE`] before the same store.
    pub fn set_parameter_from_channel(&mut self, value: f32) -> io::Result<()> {
        self.set_parameter(value * MORPH_CHANNEL_SCALE)
    }
}

// ---------------------------------------------------------------------------
// Per-object state
// ---------------------------------------------------------------------------

/// Where one animation-stage write lands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaterialTarget {
    Scroll(usize),

    Order(TextureAnimationId),

    Morph(usize),
    /// The polygon object itself (the UV-shift lanes).
    Object,
}

/// What a material-carrying SAF channel writes, already converted.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MaterialWrite {
    ScrollCounter { lane: u8, value: i32 },

    OrderFrame(TextureFrameUpdate),

    MorphParameter(f32),

    UvShift { lane: usize, value: f32 },
}

pub fn material_write(
    type_id: i16,
    axis: u8,
    value: f32,
    mode: i32,
    current_priority: i32,
    controller_priority: i32,
    playback_time: f32,
) -> io::Result<Option<MaterialWrite>> {
    match type_id {
        30..=32 => Ok(Some(MaterialWrite::ScrollCounter {
            lane: axis & 0xf,
            value: crate::texture_animation::controller_frame(value, true)?,
        })),
        33..=36 => {
            let kind = u16::try_from(type_id).map_err(|_| invalid("negative type id"))?;
            Ok(Some(MaterialWrite::OrderFrame(frame_dispatch(
                kind,
                mode,
                current_priority,
                controller_priority,
                value,
                playback_time,
            )?)))
        }
        76..=78 => {
            if !value.is_finite() {
                return Err(unsupported("nonfinite palette morph channel"));
            }
            Ok(Some(MaterialWrite::MorphParameter(
                value * MORPH_CHANNEL_SCALE,
            )))
        }

        249..=260 => {
            if !value.is_finite() {
                return Err(unsupported("nonfinite UV shift channel"));
            }
            let lane = usize::try_from(type_id - 249).map_err(|_| invalid("negative type id"))? / 3;
            Ok(Some(MaterialWrite::UvShift { lane, value }))
        }
        _ => Ok(None),
    }
}

/// A palette-morph write-back this frame produced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MorphOutcome {
    pub slot: i16,
    pub records: usize,
    pub applied: Applied,
}

#[derive(Debug)]
pub struct MaterialAnimationState {
    orders: TextureAnimationStore,
    order_ids: Vec<TextureAnimationId>,
    scrolls: Vec<ScrollAnimation>,
    morphs: Vec<MorphAnimation>,
    slot_flags: [u8; SLOT_FLAGS],
    uv_shift: [f32; 4],
    colour: ColourRate,
    special_flags: u16,
}

impl MaterialAnimationState {
    pub fn attach(
        segment: &Segment<'_>,
        resolved: impl FnMut(&OrderRecord) -> io::Result<Option<TextureOrder>>,
        generation: u64,
        limit: usize,
    ) -> io::Result<Self> {
        let order_records = texture_order::order_records(segment, limit)?;
        let scroll_records = texture_order::scroll_records(segment, limit)?;
        let morph_records = palette_morph::records(segment, limit)?;
        Self::from_records(
            &order_records,
            &scroll_records,
            &morph_records,
            resolved,
            generation,
        )
    }

    /// [`Self::attach`] over already-read record tables.
    pub fn from_records(
        order_records: &[OrderRecord],
        scroll_records: &[ScrollRecord],
        morph_records: &[Record],
        mut resolved: impl FnMut(&OrderRecord) -> io::Result<Option<TextureOrder>>,
        generation: u64,
    ) -> io::Result<Self> {
        let mut orders = TextureAnimationStore::new(generation, order_records.len().max(1));
        let mut order_ids = Vec::new();
        order_ids
            .try_reserve_exact(order_records.len())
            .map_err(io::Error::other)?;
        let mut scrolls = Vec::new();
        scrolls
            .try_reserve_exact(scroll_records.len())
            .map_err(io::Error::other)?;
        let mut morphs = Vec::new();
        morphs
            .try_reserve_exact(morph_records.len())
            .map_err(io::Error::other)?;
        let mut slot_flags = [0u8; SLOT_FLAGS];

        for record in order_records {
            let Some(order) = resolved(record)? else {
                continue;
            };
            order_ids.push(orders.insert_record(record.slot, record.id, order)?);
        }
        for (position, record) in scroll_records.iter().enumerate() {
            let index = u8::try_from(position + 1).map_err(|_| invalid("scroll index overflow"))?;
            set_slot_flag(&mut slot_flags, record.slot, SLOT_FLAG_SCROLL, false)?;
            scrolls.push(ScrollAnimation::new(*record, index));
        }
        for (position, record) in morph_records.iter().enumerate() {
            let index = u8::try_from(position + 1).map_err(|_| invalid("morph index overflow"))?;
            set_slot_flag(
                &mut slot_flags,
                i32::from(record.slot),
                SLOT_FLAG_PALETTE_MORPH,
                true,
            )?;
            morphs.push(MorphAnimation::new(*record, index));
        }
        Ok(Self {
            orders,
            order_ids,
            scrolls,
            morphs,
            slot_flags,

            uv_shift: [0.0; 4],
            colour: ColourRate::default(),
            special_flags: 0,
        })
    }

    pub fn order_handles(&self) -> &[TextureAnimationId] {
        &self.order_ids
    }
    pub fn orders(&self) -> &TextureAnimationStore {
        &self.orders
    }
    pub fn scrolls(&self) -> &[ScrollAnimation] {
        &self.scrolls
    }
    pub fn morphs(&self) -> &[MorphAnimation] {
        &self.morphs
    }
    /// The object's `+0x748` array as attachment left it.
    pub fn slot_flags(&self) -> &[u8; SLOT_FLAGS] {
        &self.slot_flags
    }
    /// `obj+0x7D0`..`+0x7DC`.
    pub fn uv_shift(&self) -> [f32; 4] {
        self.uv_shift
    }
    pub fn colour_rate(&self) -> ColourRate {
        self.colour
    }
    pub fn colour_rate_mut(&mut self) -> &mut ColourRate {
        &mut self.colour
    }

    pub fn set_special_flags(&mut self, flags: u16) {
        self.special_flags = flags;
    }
    pub fn special_flags(&self) -> u16 {
        self.special_flags
    }

    pub fn published_uv_shift(&self) -> Option<[f32; 4]> {
        (self.special_flags & SPECIAL_UV_SHIFT != 0).then_some(self.uv_shift)
    }

    pub fn apply(&mut self, target: MaterialTarget, write: MaterialWrite) -> io::Result<()> {
        match (target, write) {
            (MaterialTarget::Scroll(index), MaterialWrite::ScrollCounter { lane, value }) => {
                self.scrolls
                    .get_mut(index)
                    .ok_or_else(|| invalid("scroll target out of range"))?
                    .write_counter(lane, value);
                Ok(())
            }
            (MaterialTarget::Order(handle), MaterialWrite::OrderFrame(update)) => {
                self.orders.publish_frame(Some(handle), update)
            }
            (MaterialTarget::Morph(index), MaterialWrite::MorphParameter(value)) => self
                .morphs
                .get_mut(index)
                .ok_or_else(|| invalid("palette morph target out of range"))?
                .set_parameter(value),
            (MaterialTarget::Object, MaterialWrite::UvShift { lane, value }) => {
                *self
                    .uv_shift
                    .get_mut(lane)
                    .ok_or_else(|| invalid("UV shift lane out of range"))? = value;
                Ok(())
            }
            _ => Err(invalid("material write does not match its target")),
        }
    }

    pub fn selected_textures(&self, out: &mut Vec<(i32, usize)>) -> io::Result<()> {
        out.clear();
        for handle in &self.order_ids {
            out.try_reserve(1).map_err(io::Error::other)?;
            out.push((
                self.orders.slot(*handle)?,
                self.orders.selected_texture(*handle)?,
            ));
        }
        Ok(())
    }

    pub fn morph_slot_into(
        &self,
        payload: &[u8],
        slot: i16,
        stored: &[u8],
        out: &mut Vec<u8>,
        limits: Limits,
    ) -> io::Result<MorphOutcome> {
        out.clear();
        out.try_reserve(stored.len()).map_err(io::Error::other)?;
        out.extend_from_slice(stored);
        let mut outcome = MorphOutcome {
            slot,
            ..MorphOutcome::default()
        };
        for morph in self.morphs.iter().filter(|m| m.record.slot == slot) {
            let applied = palette_morph::apply_with_parameter(
                payload,
                &morph.record,
                morph.parameter(),
                out,
                limits,
            )?;
            outcome.records += 1;
            outcome.applied.entries_written += applied.entries_written;
            outcome.applied.entries_past_storage += applied.entries_past_storage;
            outcome.applied.non_finite_lanes += applied.non_finite_lanes;
        }
        Ok(outcome)
    }

    /// The distinct palette-morph slots, in attachment order.
    pub fn morph_slots(&self, out: &mut Vec<i16>) -> io::Result<()> {
        out.clear();
        for morph in &self.morphs {
            if !out.contains(&morph.record.slot) {
                out.try_reserve(1).map_err(io::Error::other)?;
                out.push(morph.record.slot);
            }
        }
        Ok(())
    }

    /// The scroll windows this frame, in attachment order.
    pub fn scroll_windows(&self, out: &mut Vec<(i32, ScrollWindow)>) -> io::Result<()> {
        out.clear();
        for scroll in &self.scrolls {
            out.try_reserve(1).map_err(io::Error::other)?;
            out.push((scroll.record.slot, scroll.window()?));
        }
        Ok(())
    }

    pub fn scroll_mut(&mut self, index: usize) -> io::Result<&mut ScrollAnimation> {
        self.scrolls
            .get_mut(index)
            .ok_or_else(|| invalid("scroll index out of range"))
    }
    pub fn morph_mut(&mut self, index: usize) -> io::Result<&mut MorphAnimation> {
        self.morphs
            .get_mut(index)
            .ok_or_else(|| invalid("palette morph index out of range"))
    }
    pub fn orders_mut(&mut self) -> &mut TextureAnimationStore {
        &mut self.orders
    }
}

fn set_slot_flag(flags: &mut [u8; SLOT_FLAGS], slot: i32, bits: u8, or: bool) -> io::Result<()> {
    let index = usize::try_from(slot)
        .ok()
        .filter(|value| *value < SLOT_FLAGS)
        .ok_or_else(|| invalid("texture slot outside the object flag array"))?;
    if or {
        flags[index] |= bits;
    } else {
        flags[index] = bits;
    }
    Ok(())
}
