//! Texture and material animation: frame sequences, scroll counters,
//! palette morphing, and colour-rate slots.
use lycoris_assets::material_animation::{
    ColourRate, MORPH_CHANNEL_SCALE, MaterialAnimationState, MaterialTarget, MaterialWrite,
    ScrollAnimation, material_write,
};
use lycoris_formats::{
    chain::Segment,
    palette_morph::{self, Limits},
    texture_order::{self, OrderRecord, ScrollRecord, TextureOrder},
};
use std::io;

// ---------------------------------------------------------------------------
// Synthetic payloads
// ---------------------------------------------------------------------------

/// A `FPS\0` segment whose payload carries the three attachment tables at
/// `+0x44`, `+0x48` and `+0x4C`. Only the fields the engine reads are filled.
struct PayloadBuilder {
    payload: Vec<u8>,
}

impl PayloadBuilder {
    fn new() -> Self {
        Self {
            payload: vec![0u8; 0x60],
        }
    }
    fn put_u32(&mut self, at: usize, value: u32) {
        self.payload[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    fn put_u16(&mut self, at: usize, value: u16) {
        self.payload[at..at + 2].copy_from_slice(&value.to_le_bytes());
    }
    fn reserve(&mut self, bytes: usize) -> usize {
        let at = self.payload.len();
        self.payload.resize(at + bytes, 0);
        at
    }
    /// Table pointer at `pointer`, `count` records of `stride` bytes.
    fn table(&mut self, pointer: usize, count: usize, stride: usize) -> usize {
        let at = self.reserve(4 + count * stride);
        self.put_u32(pointer, at as u32);
        self.put_u32(at, count as u32);
        at + 4
    }
    fn finish(self) -> Vec<u8> {
        let mut bytes = vec![0u8; 16];
        bytes[..4].copy_from_slice(b"FPS\0");
        bytes.extend_from_slice(&self.payload);
        bytes
    }
}

fn as_segment(bytes: &[u8]) -> Segment<'_> {
    Segment {
        magic: *b"FPS\0",
        offset: 0,
        previous_size: 0,
        next_delta: 0,
        data: bytes,
    }
}

/// One palette-morph record with a base palette, one delta and its index byte.
fn morph_payload(parameter: f32, slot: i16) -> Vec<u8> {
    let mut builder = PayloadBuilder::new();
    let record = builder.table(0x4c, 1, 0x20);
    let blocks = builder.reserve(2 * 16 + 16 + 1);
    for (index, colour) in [[10.0f32, 20.0, 30.0, 40.0], [100.0, 110.0, 120.0, 130.0]]
        .into_iter()
        .enumerate()
    {
        for (lane, value) in colour.into_iter().enumerate() {
            builder.put_u32(blocks + index * 16 + lane * 4, value.to_bits());
        }
    }
    for (lane, value) in [100.0f32, 0.0, -100.0, 0.0].into_iter().enumerate() {
        builder.put_u32(blocks + 32 + lane * 4, value.to_bits());
    }
    builder.payload[blocks + 48] = 1;
    builder.put_u32(record + 0x08, 0xabcd_0001);
    builder.put_u32(record + 0x0c, parameter.to_bits());
    builder.put_u16(record + 0x10, slot as u16);
    builder.put_u16(record + 0x12, 2);
    builder.put_u16(record + 0x14, 1);
    builder.put_u16(record + 0x16, 7);
    builder.put_u32(record + 0x18, (blocks - record) as u32);
    builder.put_u32(record + 0x1c, 0x20);
    builder.finish()
}

fn order(mode: u16, span: i32, textures: &[usize], durations: &[i32]) -> TextureOrder {
    TextureOrder {
        mode,
        span,
        textures: textures.to_vec(),
        durations: durations.to_vec(),
    }
}

fn scroll_record(slot: i32, window: [i32; 4], far: [i32; 2], mode: u8, rate: f32) -> ScrollRecord {
    ScrollRecord {
        index: 0,
        offset: 0,
        slot,
        window,
        far,
        mode,
        id: 0x1234,
        rate_bits: rate.to_bits(),
    }
}

// ---------------------------------------------------------------------------
// FISA flip-books
// ---------------------------------------------------------------------------

#[test]
fn flip_book_channel_writes_reach_the_selected_texture() -> io::Result<()> {
    let records = [OrderRecord {
        index: 0,
        offset: 0x54,
        slot: 3,
        id: 0x77,
        unread: [0, 0],
    }];
    let mut state = MaterialAnimationState::from_records(
        &records,
        &[],
        &[],
        |_| Ok(Some(order(0, 6, &[10, 20, 30], &[2, 3, 1]))),
        4,
    )?;
    let handle = state.order_handles()[0];
    let mut selected = Vec::new();
    state.selected_textures(&mut selected)?;
    assert_eq!(selected, [(3, 10)]);

    let Some(MaterialWrite::OrderFrame(update)) = material_write(33, 0, 4.4, 0, 0, 0, 0.0)? else {
        return Err(io::Error::other("type 33 is a flip-book write"));
    };
    assert_eq!(update.frame, Some(4));
    assert!(!update.select_controller);
    state.apply(
        MaterialTarget::Order(handle),
        MaterialWrite::OrderFrame(update),
    )?;
    state.selected_textures(&mut selected)?;
    assert_eq!(selected, [(3, 20)]);

    let Some(MaterialWrite::OrderFrame(time)) = material_write(36, 0, 0.0, 0, 0, 0, 5.9)? else {
        return Err(io::Error::other("type 36 is a flip-book write"));
    };
    assert_eq!(time.frame, Some(5));
    state.apply(
        MaterialTarget::Order(handle),
        MaterialWrite::OrderFrame(time),
    )?;
    state.selected_textures(&mut selected)?;
    assert_eq!(selected, [(3, 30)]);
    assert_eq!(state.orders().search(0x77), Some(handle));
    assert_eq!(state.orders().search(0x78), None);

    let empty = MaterialAnimationState::from_records(&records, &[], &[], |_| Ok(None), 4)?;
    assert!(empty.order_handles().is_empty());
    Ok(())
}

// ---------------------------------------------------------------------------
// Texture scroll and UV shift
// ---------------------------------------------------------------------------

#[test]
fn scroll_counters_wrap_and_reduce_against_the_window() -> io::Result<()> {
    // window = (origin 4/8, extent 16/32) so the spans are 12 and 24.
    let record = scroll_record(2, [4, 8, 16, 32], [64, 96], 1, 0.0);
    let mut scroll = ScrollAnimation::new(record, 1);
    assert_eq!(scroll.span()?, [12, 24]);

    let window = scroll.window()?;
    assert_eq!(window.reduced, [0, 0]);
    assert_eq!(window.origin, [4, 8]);
    assert_eq!(window.far, [64, 96]);
    assert_eq!(window.extent, [16, 32]);

    let Some(MaterialWrite::ScrollCounter { lane, value }) =
        material_write(30, 0, 20.4, 0, 0, 0, 0.)?
    else {
        return Err(io::Error::other("type 30 is a scroll write"));
    };
    assert_eq!((lane, value), (0, 20));
    scroll.write_counter(lane, value);
    let Some(MaterialWrite::ScrollCounter { lane, value }) =
        material_write(31, 1, 40.6, 0, 0, 0, 0.)?
    else {
        return Err(io::Error::other("type 31 is a scroll write"));
    };
    assert_eq!((lane, value), (1, 41));
    scroll.write_counter(lane, value);
    // 20 % 16 = 4, 41 % 32 = 9; the origin adds the record's own 4 and 8.
    let window = scroll.window()?;
    assert_eq!(window.reduced, [4, 9]);
    assert_eq!(window.origin, [8, 17]);

    // A negative counter is raised by (-c / span + 1) * span first:
    // -5 -> -5 + (0 + 1) * 12 = 7, then 7 % 16 = 7.
    scroll.write_counter(0, -5);
    // -30 -> -30 + (1 + 1) * 24 = 18, then 18 % 32 = 18.
    scroll.write_counter(1, -30);
    let window = scroll.window()?;
    assert_eq!(window.reduced, [7, 18]);
    assert_eq!(window.origin, [11, 26]);

    // A window with no positive span is a diagnostic, not a division fault.
    let degenerate = ScrollAnimation::new(scroll_record(2, [4, 8, 4, 32], [0, 0], 1, 0.0), 1);
    assert!(degenerate.span().is_err());
    assert!(degenerate.window().is_err());
    Ok(())
}

// ---------------------------------------------------------------------------
// Palette morph
// ---------------------------------------------------------------------------

/// The animated parameter against `palette_morph::apply`'s stored one.
#[test]
fn palette_morph_interpolates_from_the_live_parameter() -> io::Result<()> {
    let bytes = morph_payload(0.0, 5);
    let segment = as_segment(&bytes);
    let payload = segment.payload();
    let records = palette_morph::records(&segment, 16)?;
    assert_eq!(records.len(), 1);
    assert!(records[0].first_for_slot);

    let stored = vec![0u8; 8];
    let mut reference = stored.clone();
    palette_morph::apply(payload, &records[0], &mut reference, Limits::default())?;
    // Below the threshold the base palette is copied unclamped.
    assert_eq!(reference, [10, 20, 30, 40, 100, 110, 120, 130]);

    let state = MaterialAnimationState::from_records(&[], &[], &records, |_| Ok(None), 3)?;
    let mut out = Vec::new();
    let outcome = state.morph_slot_into(payload, 5, &stored, &mut out, Limits::default())?;
    assert_eq!(outcome.records, 1);
    assert_eq!(outcome.applied.entries_written, 2);
    assert_eq!(outcome.applied.entries_past_storage, 0);
    assert_eq!(outcome.applied.non_finite_lanes, 0);
    assert_eq!(
        out, reference,
        "t = 0 agrees with the stored-parameter apply"
    );

    // Halfway: entry 1 is the only one the index table covers, and its delta
    // is (100, 0, -100, 0), so it becomes (150, 110, 70, 130).
    let mut animated = MaterialAnimationState::from_records(&[], &[], &records, |_| Ok(None), 3)?;
    animated.morph_mut(0)?.set_parameter(0.5)?;
    animated.morph_slot_into(payload, 5, &stored, &mut out, Limits::default())?;
    assert_eq!(out, [10, 20, 30, 40, 150, 110, 70, 130]);

    let mut midpoint = reference.clone();
    palette_morph::apply_with_parameter(
        payload,
        &records[0],
        0.5,
        &mut midpoint,
        Limits::default(),
    )?;
    assert_eq!(out, midpoint);

    // Channel types 76/77/78 scale by 0.01 before the store, so a sampled 50
    // is the same halfway parameter.
    let Some(MaterialWrite::MorphParameter(value)) = material_write(77, 0, 50.0, 0, 0, 1, 0.0)?
    else {
        return Err(io::Error::other("type 77 is a morph write"));
    };
    assert_eq!(value, 50.0 * MORPH_CHANNEL_SCALE);
    animated.apply(
        MaterialTarget::Morph(0),
        MaterialWrite::MorphParameter(value),
    )?;
    animated.morph_slot_into(payload, 5, &stored, &mut out, Limits::default())?;
    assert_eq!(out, [10, 20, 30, 40, 150, 110, 70, 130]);

    // The write-back always restarts from the stored palette, so lowering the
    // parameter again reproduces the earlier bytes rather than accumulating.
    animated.morph_mut(0)?.set_parameter(0.0)?;
    animated.morph_slot_into(payload, 5, &stored, &mut out, Limits::default())?;
    assert_eq!(out, reference);

    assert!(animated.morph_mut(0)?.set_parameter(f32::INFINITY).is_err());
    assert!(animated.morph_mut(1).is_err());
    Ok(())
}

// ---------------------------------------------------------------------------
// Colour rate
// ---------------------------------------------------------------------------

#[test]
fn colour_rate_slots_multiply_in_the_engine_order() -> io::Result<()> {
    let mut rate = ColourRate::default();
    assert_eq!(rate.combined, [1.0; 4]);
    assert_eq!(rate.extend_transparent, 0);

    // Slot 0 is the object's own rate, slots 1 and 2 the two extra ones.
    assert!(rate.set_programmable(0, [0.5, 1.0, 1.0, 0.5])?);
    assert_eq!(rate.combined, [0.5, 1.0, 1.0, 0.5]);
    assert_eq!(rate.extend_transparent, 2);
    assert!(rate.set_programmable(1, [1.0, 1.0, 1.0, 0.5])?);
    assert!(rate.set_programmable(2, [2.0, 1.0, 1.0, 1.0])?);
    assert_eq!(rate.combined, [1.0, 1.0, 1.0, 0.25]);
    assert_eq!(
        rate.programmable,
        [[1.0, 1.0, 1.0, 0.5], [2.0, 1.0, 1.0, 1.0]]
    );

    // `sltiu at, a1, 3` drops slot 3 without recomputing.
    assert!(!rate.set_programmable(3, [0.0; 4])?);
    assert_eq!(rate.combined, [1.0, 1.0, 1.0, 0.25]);

    // The base slot is engine state a caller supplies; the product order is
    // base * multiplier, then each programmable slot in turn.
    rate.base = [0.5; 4];
    rate.calculate();
    assert_eq!(rate.combined, [0.5, 0.5, 0.5, 0.125]);

    // The lane form SAF handlers 37..39 / 42..44 use.
    let mut lanes = ColourRate::default();
    lanes.set_multiplier_lane(3, 0.75)?;
    assert_eq!(lanes.combined[3], 0.75);
    assert_eq!(lanes.extend_transparent, 2);
    lanes.set_multiplier_lane(3, 1.0)?;
    assert_eq!(lanes.extend_transparent, 0);
    assert!(lanes.set_multiplier_lane(4, 1.0).is_err());
    assert!(lanes.set_multiplier_lane(0, f32::NAN).is_err());

    // `c.lt.s` compares false for NaN, so a NaN w leaves the object opaque.
    let mut nan = ColourRate {
        base: [1.0, 1.0, 1.0, f32::NAN],
        ..ColourRate::default()
    };
    nan.calculate();
    assert_eq!(nan.extend_transparent, 0);

    let mut state = MaterialAnimationState::from_records(&[], &[], &[], |_| Ok(None), 2)?;
    state.colour_rate_mut().set_multiplier_lane(3, 0.25)?;
    assert_eq!(state.colour_rate().combined[3], 0.25);
    Ok(())
}

// ---------------------------------------------------------------------------
// Attachment table decode
// ---------------------------------------------------------------------------

#[test]
fn attachment_tables_decode_at_their_payload_pointers() -> io::Result<()> {
    let mut builder = PayloadBuilder::new();
    let orders = builder.table(0x48, 1, 16);
    builder.put_u32(orders + 8, 12);
    builder.put_u32(orders + 12, 0xfeed);
    let scrolls = builder.table(0x44, 1, 48);
    builder.put_u32(scrolls + 0x08, 3);
    for (index, value) in [7u32, 9, 40, 60].into_iter().enumerate() {
        builder.put_u32(scrolls + 0x0c + index * 4, value);
    }
    builder.put_u32(scrolls + 0x1c, 100);
    builder.put_u32(scrolls + 0x20, 200);
    builder.put_u32(scrolls + 0x24, 0x0000_0102);
    builder.put_u32(scrolls + 0x28, 0xbeef);
    builder.put_u32(scrolls + 0x2c, 0.25f32.to_bits());
    let bytes = builder.finish();
    let segment = as_segment(&bytes);

    let orders = texture_order::order_records(&segment, 16)?;
    assert_eq!(orders.len(), 1);
    assert_eq!((orders[0].slot, orders[0].id), (12, 0xfeed));

    let scrolls = texture_order::scroll_records(&segment, 16)?;
    assert_eq!(scrolls.len(), 1);
    assert_eq!(scrolls[0].slot, 3);
    assert_eq!(scrolls[0].window, [7, 9, 40, 60]);
    assert_eq!(scrolls[0].far, [100, 200]);
    // `sb` keeps only the low byte of the stored word.
    assert_eq!(scrolls[0].mode, 2);
    assert_eq!(scrolls[0].id, 0xbeef);
    assert_eq!(scrolls[0].rate(), 0.25);

    // A null pointer and a non-positive count both mean "no attachments".
    let mut empty = PayloadBuilder::new();
    let at = empty.table(0x48, 0, 16);
    empty.put_u32(at - 4, u32::MAX);
    let bytes = empty.finish();
    assert!(texture_order::order_records(&as_segment(&bytes), 16)?.is_empty());
    let plain = PayloadBuilder::new().finish();
    assert!(texture_order::order_records(&as_segment(&plain), 16)?.is_empty());
    assert!(texture_order::scroll_records(&as_segment(&plain), 16)?.is_empty());
    Ok(())
}
