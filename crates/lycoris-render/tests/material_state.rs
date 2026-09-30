//! The per-frame material bindings the scene pass consumes.
use lycoris_assets::material_animation::{
    MaterialAnimationState, MaterialTarget, MaterialWrite, SPECIAL_PROJECTOR, SPECIAL_UV_SHIFT,
    material_write,
};
use lycoris_formats::texture_order::{OrderRecord, ScrollRecord, TextureOrder};
use lycoris_render::material_state::MaterialFrame;
use std::io;

fn order_record(slot: i32, id: u32) -> OrderRecord {
    OrderRecord {
        index: 0,
        offset: 0,
        slot,
        id,
        unread: [0, 0],
    }
}

fn scroll_record(slot: i32) -> ScrollRecord {
    ScrollRecord {
        index: 0,
        offset: 0,
        slot,
        window: [4, 8, 16, 32],
        far: [64, 96],
        mode: 1,
        id: 0,
        rate_bits: 0,
    }
}

fn order() -> TextureOrder {
    TextureOrder {
        mode: 0,
        span: 6,
        textures: vec![0x100, 0x200, 0x300],
        durations: vec![2, 3, 1],
    }
}

/// One object with a flip-book on slot 3 and a scroll on slot 1: the published
/// frame is sorted by slot, carries the selected texture, the scroll origin and
/// the colour scale, and answers per-record lookups.
#[test]
fn published_frame_binds_texture_uv_and_colour_per_slot() -> io::Result<()> {
    let orders = [order_record(3, 0x77)];
    let scrolls = [scroll_record(1)];
    let mut state =
        MaterialAnimationState::from_records(&orders, &scrolls, &[], |_| Ok(Some(order())), 11)?;
    let handle = state.order_handles()[0];

    let mut frame = MaterialFrame::new();
    frame.publish(&state, |_| Ok(false))?;
    let slots: Vec<i32> = frame.slots().iter().map(|slot| slot.slot).collect();
    assert_eq!(
        slots,
        [1, 3],
        "bindings are published in ascending slot order"
    );

    let flip = frame
        .binding(3)
        .ok_or_else(|| io::Error::other("slot 3 binds"))?;
    assert_eq!(flip.texture, Some(0x100));
    assert_eq!(flip.frame, Some(0));
    assert_eq!(flip.uv_offset(), [0, 0]);
    assert_eq!(flip.morph_parameter, None);

    let scroll = frame
        .binding(1)
        .ok_or_else(|| io::Error::other("slot 1 binds"))?;
    assert_eq!(scroll.texture, None);
    assert_eq!(scroll.uv_offset(), [4, 8]);
    assert_eq!(
        frame.binding(2),
        None,
        "an untouched slot keeps its authored material"
    );

    // Advance the flip-book and the scroll one tick and republish.
    let Some(MaterialWrite::OrderFrame(update)) = material_write(33, 0, 5.0, 0, 0, 0, 0.0)? else {
        return Err(io::Error::other("type 33 is a flip-book write"));
    };
    state.apply(
        MaterialTarget::Order(handle),
        MaterialWrite::OrderFrame(update),
    )?;
    state.scroll_mut(0)?.write_counter(0, 20);
    state.colour_rate_mut().set_multiplier_lane(3, 0.5)?;
    frame.publish(&state, |_| Ok(false))?;

    let flip = frame
        .binding(3)
        .ok_or_else(|| io::Error::other("slot 3 binds"))?;
    assert_eq!((flip.texture, flip.frame), (Some(0x300), Some(5)));
    let scroll = frame
        .binding(1)
        .ok_or_else(|| io::Error::other("slot 1 binds"))?;
    // 20 % 16 = 4, plus the record's own origin 4.
    assert_eq!(scroll.uv_offset(), [8, 8]);
    assert_eq!(frame.colour_scale(), [1.0, 1.0, 1.0, 0.5]);
    assert!(frame.extends_transparent());
    Ok(())
}

/// The UV shift reaches VU1 only under `[obj+0x78C]+0x54` bit 2.
#[test]
fn uv_shift_publishes_only_under_the_special_flag() -> io::Result<()> {
    let mut state = MaterialAnimationState::from_records(&[], &[], &[], |_| Ok(None), 12)?;
    for type_id in [249i16, 252, 255, 258] {
        let Some(write) = material_write(type_id, 0, 0.5, 0, 0, 0, 0.0)? else {
            return Err(io::Error::other("type is a UV shift write"));
        };
        state.apply(MaterialTarget::Object, write)?;
    }
    let mut frame = MaterialFrame::new();
    frame.publish(&state, |_| Ok(false))?;
    assert_eq!(frame.uv_shift(), None);
    assert_eq!(frame.special_flags(), 0);

    state.set_special_flags(SPECIAL_PROJECTOR);
    frame.publish(&state, |_| Ok(false))?;
    assert_eq!(frame.uv_shift(), None);

    state.set_special_flags(SPECIAL_PROJECTOR | SPECIAL_UV_SHIFT);
    frame.publish(&state, |_| Ok(false))?;
    assert_eq!(frame.uv_shift(), Some([0.5; 4]));
    assert_eq!(frame.special_flags(), SPECIAL_PROJECTOR | SPECIAL_UV_SHIFT);
    Ok(())
}

#[test]
fn clut_revision_tracks_the_palette_morph_write_back() -> io::Result<()> {
    let bytes = morph_package(0.0, 5);
    let segment = lycoris_formats::chain::Segment {
        magic: *b"FPS\0",
        offset: 0,
        previous_size: 0,
        next_delta: 0,
        data: &bytes,
    };
    let records = lycoris_formats::palette_morph::records(&segment, 16)?;
    let state = MaterialAnimationState::from_records(&[], &[], &records, |_| Ok(None), 13)?;

    let mut frame = MaterialFrame::new();
    frame.publish(&state, |_| Ok(false))?;
    let binding = frame
        .binding(5)
        .ok_or_else(|| io::Error::other("slot 5 binds"))?;
    assert_eq!(binding.clut_revision, 0);
    assert_eq!(binding.morph_parameter, Some(0.0));
    assert_eq!(binding.texture, None);

    let mut calls = 0usize;
    frame.publish(&state, |slot| {
        calls += 1;
        assert_eq!(slot, 5);
        Ok(true)
    })?;
    assert_eq!(calls, 1);
    assert_eq!(
        frame
            .binding(5)
            .ok_or_else(|| io::Error::other("slot 5 binds"))?
            .clut_revision,
        1
    );
    frame.publish(&state, |_| Ok(false))?;
    assert_eq!(
        frame
            .binding(5)
            .ok_or_else(|| io::Error::other("slot 5 binds"))?
            .clut_revision,
        1,
        "an unchanged write-back keeps the revision"
    );
    Ok(())
}

/// A minimal `FPS\0` package with one palette-morph record on `slot`.
fn morph_package(parameter: f32, slot: i16) -> Vec<u8> {
    let mut payload = vec![0u8; 0x60];
    let record = payload.len();
    payload.resize(record + 4 + 0x20, 0);
    let table = record;
    payload[0x4c..0x50].copy_from_slice(&(table as u32).to_le_bytes());
    payload[table..table + 4].copy_from_slice(&1u32.to_le_bytes());
    let record = table + 4;
    let blocks = payload.len();
    payload.resize(blocks + 16 + 16 + 1, 0);
    for lane in 0..4 {
        payload[blocks + lane * 4..blocks + lane * 4 + 4]
            .copy_from_slice(&(10.0f32 * (lane as f32 + 1.0)).to_bits().to_le_bytes());
        payload[blocks + 16 + lane * 4..blocks + 16 + lane * 4 + 4]
            .copy_from_slice(&1.0f32.to_bits().to_le_bytes());
    }
    payload[blocks + 32] = 0;
    payload[record + 0x0c..record + 0x10].copy_from_slice(&parameter.to_bits().to_le_bytes());
    payload[record + 0x10..record + 0x12].copy_from_slice(&(slot as u16).to_le_bytes());
    payload[record + 0x12..record + 0x14].copy_from_slice(&1u16.to_le_bytes());
    payload[record + 0x14..record + 0x16].copy_from_slice(&1u16.to_le_bytes());
    payload[record + 0x18..record + 0x1c]
        .copy_from_slice(&((blocks - record) as u32).to_le_bytes());
    payload[record + 0x1c..record + 0x20].copy_from_slice(&0x20u32.to_le_bytes());
    let mut bytes = vec![0u8; 16];
    bytes[..4].copy_from_slice(b"FPS\0");
    bytes.extend_from_slice(&payload);
    bytes
}
