//! Texture and material animation: frame sequences, scroll counters,
//! palette morphing, and colour-rate slots.
//!
//! Source-backed cases use assets supplied through `LYCORIS_GAME_PATH`.
use lycoris_assets::material_animation::{
    ColourRate, MORPH_CHANNEL_SCALE, MaterialAnimationState, MaterialTarget, MaterialWrite,
    SLOT_FLAG_PALETTE_MORPH, SLOT_FLAG_SCROLL, SLOT_FLAGS, SPECIAL_UV_SHIFT, ScrollAnimation,
    material_write,
};
use lycoris_assets::texture_animation::{selected_texture_offset, texture_order_index};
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
fn flip_book_frame_sequence_is_hand_derived() -> io::Result<()> {
    let durations = [2, 3, 1];
    let expect = |frame: i32, mode: u16| texture_order_index(frame, 6, mode, &durations);

    // Mode 0 repeats: the whole cycle, then the same cycle again.
    let first: Vec<usize> = (0..6)
        .map(|frame| expect(frame, 0))
        .collect::<io::Result<_>>()?;
    assert_eq!(first, [0, 0, 1, 1, 1, 2]);
    let second: Vec<usize> = (6..12)
        .map(|frame| expect(frame, 0))
        .collect::<io::Result<_>>()?;
    assert_eq!(second, first);

    let reflected: Vec<usize> = (6..12)
        .map(|frame| expect(frame, 1))
        .collect::<io::Result<_>>()?;
    assert_eq!(reflected, [2, 1, 1, 1, 0, 0]);

    assert_eq!(expect(6, 2)?, 2);
    assert_eq!(expect(600, 2)?, 2);
    assert_eq!(expect(-1, 2)?, 0);

    assert_eq!(expect(-1, 0)?, 0);
    // Mode 1 on cycle -1 reflects past the table and the engine would read the
    // pointer array at `count`; the selector reports that instead of clamping.
    assert_eq!(expect(-1, 1)?, durations.len());
    assert!(selected_texture_offset(&order(1, 6, &[10, 20, 30], &durations), -1).is_err());
    assert_eq!(
        selected_texture_offset(&order(0, 6, &[10, 20, 30], &durations), 5)?,
        30
    );
    Ok(())
}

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

/// The camera branch (mode 2) the legacy reader left unimplemented.
#[test]
fn camera_driven_scroll_reproduces_the_reflected_angles() -> io::Result<()> {
    let mut scroll = ScrollAnimation::new(scroll_record(0, [0, 0, 64, 64], [0, 0], 2, 1.0), 1);
    // axis = +y, camera straight along +x: the reflection is (-1, 0, 0), so
    // atan2(|z|, x) = atan2(0, -1) = pi and atan2(y, z) = atan2(0, 0) = 0.
    scroll.camera_counters([0.0, 1.0, 0.0], [1.0, 0.0, 0.0])?;
    // u = 0.5 - pi/(2pi) = 0.0 -> 0; v = 0.5 - 0 = 0.5 -> 0.5 * 64 = 32.
    assert_eq!(scroll.offset, [0, 32]);

    scroll.camera_counters([0.0, 1.0, 0.0], [0.0, 0.0, 1.0])?;
    assert_eq!(scroll.offset, [15, 0]);

    // A non camera-driven record refuses the call rather than scrolling anyway.
    let mut plain = ScrollAnimation::new(scroll_record(0, [0, 0, 64, 64], [0, 0], 1, 1.0), 1);
    assert!(
        plain
            .camera_counters([0.0, 1.0, 0.0], [1.0, 0.0, 0.0])
            .is_err()
    );
    // A zero-length input is a named refusal, not a NaN window.
    assert!(scroll.camera_counters([0.0; 3], [1.0, 0.0, 0.0]).is_err());
    Ok(())
}

#[test]
fn uv_shift_lanes_accumulate_per_lane_and_publish_under_the_flag() -> io::Result<()> {
    let mut state = MaterialAnimationState::from_records(&[], &[], &[], |_| Ok(None), 9)?;
    assert_eq!(state.uv_shift(), [0.0; 4]);
    assert_eq!(state.published_uv_shift(), None);

    for (type_id, value, lane) in [
        (249i16, 0.25f32, 0usize),
        (251, 0.5, 0),
        (252, -0.125, 1),
        (255, 1.5, 2),
        (260, -2.0, 3),
    ] {
        let Some(write) = material_write(type_id, 0, value, 0, 0, 0, 0.0)? else {
            return Err(io::Error::other("type is a UV shift write"));
        };
        assert_eq!(write, MaterialWrite::UvShift { lane, value });
        state.apply(MaterialTarget::Object, write)?;
    }
    // 251 replaced 249's lane 0 rather than adding to it (`swc1 f20`).
    assert_eq!(state.uv_shift(), [0.5, -0.125, 1.5, -2.0]);
    assert_eq!(state.published_uv_shift(), None);
    state.set_special_flags(SPECIAL_UV_SHIFT);
    assert_eq!(state.published_uv_shift(), Some([0.5, -0.125, 1.5, -2.0]));
    // A type id with no transcribed handler is reported, never routed.
    assert_eq!(material_write(261, 0, 1.0, 0, 0, 0, 0.0)?, None);
    assert_eq!(material_write(0, 0, 1.0, 0, 0, 0, 0.0)?, None);
    assert!(material_write(249, 0, f32::NAN, 0, 0, 0, 0.0).is_err());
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

/// The 32-byte flag array at `obj+0x748`: a scroll stores 1, a palette morph ORs
/// 2, and a slot past the array is a diagnostic instead of a stray write.
#[test]
fn slot_flags_follow_the_attachment_stores() -> io::Result<()> {
    let bytes = morph_payload(0.0, 2);
    let segment = as_segment(&bytes);
    let records = palette_morph::records(&segment, 16)?;
    let scrolls = [
        scroll_record(2, [0, 0, 8, 8], [0, 0], 0, 0.0),
        scroll_record(9, [0, 0, 8, 8], [0, 0], 0, 0.0),
    ];
    let state = MaterialAnimationState::from_records(&[], &scrolls, &records, |_| Ok(None), 1)?;
    let flags = state.slot_flags();
    assert_eq!(flags[2], SLOT_FLAG_SCROLL | SLOT_FLAG_PALETTE_MORPH);
    assert_eq!(flags[9], SLOT_FLAG_SCROLL);
    assert_eq!(flags[0], 0);
    assert_eq!(flags.len(), SLOT_FLAGS);

    let far = [scroll_record(
        SLOT_FLAGS as i32,
        [0, 0, 8, 8],
        [0, 0],
        0,
        0.0,
    )];
    assert!(MaterialAnimationState::from_records(&[], &far, &[], |_| Ok(None), 1).is_err());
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

    // Slot 0 is +0x570, slots 1 and 2 are +0x820 and +0x830.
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

// ---------------------------------------------------------------------------
// Real assets
// ---------------------------------------------------------------------------

fn game_path() -> Option<std::path::PathBuf> {
    let path = std::path::PathBuf::from(std::env::var_os("LYCORIS_GAME_PATH")?);
    if path.exists() {
        Some(path)
    } else {
        println!(
            "skipped: LYCORIS_GAME_PATH {} does not exist",
            path.display()
        );
        None
    }
}

#[test]
fn ridley_face_palette_morph_animates_over_the_stored_parameter() -> io::Result<()> {
    use lycoris_formats::{
        chain::segments,
        source::{DEFAULT_READ_LIMIT, open_source},
        texture::{self, ImageReference},
        vfs::Vfs,
    };
    let Some(path) = game_path() else {
        println!("skipped: LYCORIS_GAME_PATH is not set");
        return Ok(());
    };
    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let address = "1209#0.1/1~0".parse()?;
    let package = Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize).read(&address)?;
    let chain = segments(&package, 4096)?;
    let limits = Limits::default();
    let mut checked = 0usize;
    let mut animated_slots = 0usize;
    for segment in chain.iter().filter(|s| &s.magic == b"FPS\0") {
        let records = palette_morph::records(segment, limits.records)?;
        if records.is_empty() {
            continue;
        }
        let payload = segment.payload();
        let entries = texture::entries(&package, segment, limits.textures)?;
        let mut state =
            MaterialAnimationState::from_records(&[], &[], &records, |_| Ok(None), 1209)?;
        let mut slots = Vec::new();
        state.morph_slots(&mut slots)?;
        for slot in slots {
            let Some(entry) = entries.iter().find(|entry| entry.id == slot) else {
                continue;
            };
            let ImageReference::ClutHeader { package_offset } = entry.image else {
                continue;
            };
            let Some(start) = package_offset.checked_sub(16) else {
                continue;
            };
            let image = lycoris_formats::fis::parse(&package, start, limits.image_bytes)?;
            let stored = image.palette_storage;
            let mut at_load = Vec::new();
            let outcome = state.morph_slot_into(payload, slot, stored, &mut at_load, limits)?;
            assert_eq!(outcome.applied.entries_past_storage, 0);
            assert_eq!(outcome.applied.non_finite_lanes, 0);
            checked += 1;

            for index in 0..state.morphs().len() {
                if state.morphs()[index].record.slot == slot {
                    state.morph_mut(index)?.set_parameter(1.0)?;
                }
            }
            let mut full = Vec::new();
            state.morph_slot_into(payload, slot, stored, &mut full, limits)?;
            if full != at_load {
                animated_slots += 1;
            }
            for index in 0..state.morphs().len() {
                if state.morphs()[index].record.slot == slot {
                    let stored_parameter = state.morphs()[index].record.parameter();
                    state.morph_mut(index)?.set_parameter(stored_parameter)?;
                }
            }
            let mut again = Vec::new();
            state.morph_slot_into(payload, slot, stored, &mut again, limits)?;
            assert_eq!(
                again, at_load,
                "restoring the parameter restores the palette"
            );
        }
    }
    println!("1209#0.1/1~0: {checked} morphed slots, {animated_slots} moved by the parameter");
    assert!(checked > 0, "Ridley's face carries palette-morph slots");
    assert!(
        animated_slots > 0,
        "a full morph parameter changes at least one slot's CLUT"
    );
    source.validate_revision(&revision)?;
    Ok(())
}

/// A bounded corpus sweep for the two attachment tables no reader had before:
/// how many packages carry FISA flip-books and texture scrolls, which scroll
/// modes ship, and whether every scroll window has a positive span.
#[test]
fn attachment_tables_decode_across_a_bounded_entity_sweep() -> io::Result<()> {
    use lycoris_formats::{
        chain::segments,
        datacenter::{entity_ids, entity_lookup},
        source::{DEFAULT_READ_LIMIT, open_source},
        vfs::{Address, Vfs},
    };
    let Some(path) = game_path() else {
        println!("skipped: LYCORIS_GAME_PATH is not set");
        return Ok(());
    };
    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let mut vfs = Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let (mut orders, mut scrolls, mut with_orders, mut with_scrolls) = (0usize, 0, 0, 0);
    let mut modes = [0usize; 256];
    let mut degenerate = 0usize;
    let mut read = 0usize;
    let mut flip_book_packages: Vec<u32> = Vec::new();
    for entity in entity_ids().take(400) {
        // The VFS address names the disk index, which `entity_lookup` derives.
        let Some(location) = entity_lookup(entity) else {
            continue;
        };
        let disk = location.disk.0;
        let Ok(address) = format!("{disk}#0.1/1~0").parse::<Address>() else {
            continue;
        };
        let Ok(package) = vfs.read(&address) else {
            continue;
        };
        let Ok(chain) = segments(&package, 4096) else {
            continue;
        };
        read += 1;
        let (mut package_orders, mut package_scrolls) = (0usize, 0usize);
        for segment in chain.iter().filter(|s| &s.magic == b"FPS\0") {
            package_orders += texture_order::order_records(segment, 4096)?.len();
            for record in texture_order::scroll_records(segment, 4096)? {
                package_scrolls += 1;
                modes[usize::from(record.mode)] += 1;
                if ScrollAnimation::new(record, 1).span().is_err() {
                    degenerate += 1;
                }
            }
        }
        orders += package_orders;
        scrolls += package_scrolls;
        with_orders += usize::from(package_orders > 0);
        with_scrolls += usize::from(package_scrolls > 0);
        if package_orders > 0 && flip_book_packages.len() < 8 {
            flip_book_packages.push(disk);
        }
    }
    let seen: Vec<(usize, usize)> = modes
        .iter()
        .enumerate()
        .filter(|(_, count)| **count > 0)
        .map(|(mode, count)| (mode, *count))
        .collect();
    println!(
        "{read} entity packages read: {orders} flip-book records in {with_orders}, \
         {scrolls} scroll records in {with_scrolls}, scroll modes {seen:?}, \
         {degenerate} degenerate windows; flip-book packages {flip_book_packages:?}"
    );
    source.validate_revision(&revision)?;
    Ok(())
}

#[test]
fn shipped_flip_book_packages_resolve_and_step_their_frames() -> io::Result<()> {
    use lycoris_formats::{
        chain::segments,
        reader::Reader,
        source::{DEFAULT_READ_LIMIT, open_source},
        texture,
        vfs::{Address, Vfs},
    };
    let Some(path) = game_path() else {
        println!("skipped: LYCORIS_GAME_PATH is not set");
        return Ok(());
    };
    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let mut vfs = Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let mut resolved = 0usize;
    let mut unresolved = 0usize;
    let mut stepping = 0usize;
    for disk in [1262u32, 1366, 1367, 1368, 1447, 1449, 1512, 1513] {
        let address: Address = format!("{disk}#0.1/1~0").parse()?;
        let Ok(package) = vfs.read(&address) else {
            println!("note: {disk}#0.1/1~0 is absent from this source");
            continue;
        };
        let chain = segments(&package, 4096)?;
        for segment in chain.iter().filter(|s| &s.magic == b"FPS\0") {
            let records = texture_order::order_records(segment, 4096)?;
            if records.is_empty() {
                continue;
            }
            let entries = texture::entries(&package, segment, 65536)?;
            let mut state = MaterialAnimationState::from_records(
                &records,
                &[],
                &[],
                |record| {
                    let Ok(slot) = i16::try_from(record.slot) else {
                        return Ok(None);
                    };
                    let Some(entry) = entries.iter().find(|entry| entry.id == slot) else {
                        return Ok(None);
                    };

                    let word = Reader::new(entry.raw)
                        .u32(0x28)
                        .map_err(|error| io::Error::other(error.to_string()))?
                        as usize;
                    let (linked, force_inline) = match entry.kind {
                        0 => (None, true),
                        4 if word != 0 => (entry.package_offset.checked_add(word), false),
                        _ => return Ok(None),
                    };

                    match texture_order::find_attachment(
                        &package,
                        entry.package_offset,
                        linked,
                        force_inline,
                        64,
                        4096,
                    ) {
                        Ok(order) => Ok(order),
                        Err(_) => Ok(None),
                    }
                },
                u64::from(disk),
            )?;
            unresolved += records.len() - state.order_handles().len();
            for index in 0..state.order_handles().len() {
                let handle = state.order_handles()[index];
                let slot = state.orders().slot(handle)?;
                let mut sequence = Vec::new();
                for frame in 0..24 {
                    let Some(MaterialWrite::OrderFrame(update)) =
                        material_write(33, 0, frame as f32, 0, 0, 0, 0.0)?
                    else {
                        return Err(io::Error::other("type 33 is a flip-book write"));
                    };
                    state.orders_mut().publish_frame(Some(handle), update)?;
                    sequence.push(state.orders().selected_texture(handle)?);
                }
                if sequence.windows(2).any(|pair| pair[0] != pair[1]) {
                    stepping += 1;
                }
                let distinct = {
                    let mut seen = sequence.clone();
                    seen.sort_unstable();
                    seen.dedup();
                    seen.len()
                };
                println!(
                    "{disk} segment {:#x} slot {slot}: {distinct} distinct over 24 frames, \
                     first eight {:?}",
                    segment.offset,
                    &sequence[..8]
                );
                resolved += 1;
            }
        }
    }
    println!(
        "flip-books resolved {resolved}, {stepping} of them change texture within 24 frames, {unresolved} unresolved"
    );
    if resolved == 0 {
        println!("note: no flip-book package resolved on this source");
    } else {
        // A resolved flip-book table that never selects a second texture in any
        // package would mean the selector is stuck, not that the data is still.
        assert!(stepping > 0, "at least one shipped flip-book steps");
    }
    source.validate_revision(&revision)?;
    Ok(())
}

/// The eight animated title cards the render baseline cannot build statically.
/// Their `#5.1/2` animations are where UV-shift channels would appear; every
/// material-carrying channel is routed through [`material_write`] so an
/// unexpected type id is a failure rather than a silent drop.
#[test]
fn title_card_animations_route_their_material_channels() -> io::Result<()> {
    use lycoris_formats::{
        fas::{Limits as FasLimits, parse},
        source::{DEFAULT_READ_LIMIT, open_source},
        vfs::{Address, Vfs},
    };
    let Some(path) = game_path() else {
        println!("skipped: LYCORIS_GAME_PATH is not set");
        return Ok(());
    };
    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let mut vfs = Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let mut totals: Vec<(u32, usize, usize, usize, usize)> = Vec::new();
    for entity in [2279u32, 2282, 2283, 2284, 2286, 2287, 2292, 2293] {
        let address: Address = format!("{entity}#5.1/2").parse()?;
        let Ok(bytes) = vfs.read(&address) else {
            println!("note: {entity}#5.1/2 is absent from this source");
            continue;
        };
        let Some(animation) = parse(&bytes, 64, FasLimits::default())? else {
            println!("note: {entity}#5.1/2 carries no HFAS");
            continue;
        };
        let (mut uv, mut scroll, mut flip, mut morph) = (0usize, 0, 0, 0);
        for track in &animation.tracks {
            for channel in &track.channels {
                match channel.type_id {
                    30..=32 => scroll += 1,
                    33..=36 => flip += 1,
                    76..=78 => morph += 1,
                    249..=260 => uv += 1,
                    _ => continue,
                }
                // A material type id must classify; 0.0 is a valid sample.
                assert!(
                    material_write(channel.type_id, channel.axis, 0.0, 0, 0, 0, 0.0)?.is_some(),
                    "{entity} type {} is a material channel",
                    channel.type_id
                );
            }
        }
        totals.push((entity, uv, scroll, flip, morph));
    }
    println!("title cards (entity, uv shift, scroll, flip-book, morph): {totals:?}");
    source.validate_revision(&revision)?;
    Ok(())
}
