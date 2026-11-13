//! FISP sprite-pack container tests: synthetic record fixtures and malformed inputs.
use lycoris_formats::{
    chain::Segment,
    fisp::{self, Limits, LoopMode, PackSource},
};
use std::io;

fn put(bytes: &mut [u8], at: usize, value: &[u8]) {
    if let Some(slot) = bytes.get_mut(at..at + value.len()) {
        slot.copy_from_slice(value);
    }
}

fn put_u16(bytes: &mut [u8], at: usize, value: u16) {
    put(bytes, at, &value.to_le_bytes());
}

fn put_u32(bytes: &mut [u8], at: usize, value: u32) {
    put(bytes, at, &value.to_le_bytes());
}

fn put_f32(bytes: &mut [u8], at: usize, value: f32) {
    put(bytes, at, &value.to_le_bytes());
}

/// One animation header plus its sprite table, laid out as the engine reads it.
fn element(frames: u8, passes: u8, loop_mode: u8, durations: &[f32]) -> Vec<u8> {
    let sprites = usize::from(frames) * usize::from(passes);
    let mut bytes = vec![0u8; 0xc0 + sprites * 0x50];
    put(&mut bytes, 0, &[frames, passes, 3, loop_mode]);
    let total: f32 = durations.iter().take(usize::from(frames)).sum();
    put_u16(&mut bytes, 0x04, total as u16);
    put_u16(&mut bytes, 0x06, 0xbeef);
    put_u16(&mut bytes, 0x08, 8); // bounding half width
    put_u16(&mut bytes, 0x0a, 6); // bounding half height
    for pass in 0..usize::from(passes) {
        put(&mut bytes, 0x0c + pass, &[1]);
    }
    // The 10-quadword GS/VIF state packet at +0x10. VU 0x2E0 is the parameter
    // quad the VU reads its pass and frame counts back from.
    put_u32(&mut bytes, 0x1c, 0x6c00_02e0); // UNPACK V4-32 NUM=9 ADDR=0x2E0
    put_u32(&mut bytes, 0x20, u32::from(passes));
    put_u32(&mut bytes, 0x24, u32::from(frames));
    put_u32(&mut bytes, 0x28, u32::from(frames) * 5);
    put_u32(&mut bytes, 0x40, 0x0000_1006); // TEX0_1 template, first copy
    put_u32(&mut bytes, 0x50, 0x0000_1007); // second copy
    for pass in 0..4u32 {
        put_u32(&mut bytes, 0x70 + pass as usize * 0x10, 0x0000_0044 + pass);
    }
    put_u32(&mut bytes, 0xb0, 0x6c00_02e9); // the sprite table's own VIF code
    for sprite in 0..sprites {
        let at = 0xc0 + sprite * 0x50;
        let frame = sprite % usize::from(frames);
        put_f32(&mut bytes, at, -1.0); // P0.x
        put_f32(&mut bytes, at + 4, -2.0); // P0.y
        put_f32(
            &mut bytes,
            at + 12,
            durations.get(frame).copied().unwrap_or_default(),
        );
        put_f32(&mut bytes, at + 0x10, 3.0); // P1.x
        put_f32(&mut bytes, at + 0x14, 4.0); // P1.y
        put_f32(&mut bytes, at + 0x20, 0.25); // ST0.s
        put_f32(&mut bytes, at + 0x24, 0.5); // ST0.t
        put_f32(&mut bytes, at + 0x28, 1.5); // ST0.q
        put_f32(&mut bytes, at + 0x30, 0.75); // ST1.s
        put_f32(&mut bytes, at + 0x34, 1.0); // ST1.t
        for lane in 0..4 {
            put_f32(&mut bytes, at + 0x40 + lane * 4, 0.5);
        }
    }
    bytes
}

/// A `FISP` chunk holding the given elements, plus the offset table.
fn fisp(elements: &[Vec<u8>]) -> Vec<u8> {
    let table = 4 + elements.len() * 4;
    let mut body = vec![0u8; table];
    put_u32(&mut body, 0, elements.len() as u32);
    for (index, bytes) in elements.iter().enumerate() {
        let at = body.len() as u32;
        put_u32(&mut body, 4 + index * 4, at);
        body.extend_from_slice(bytes);
    }
    let mut chunk = Vec::new();
    chunk.extend_from_slice(b"FISP");
    chunk.extend_from_slice(&(body.len() as u32).to_le_bytes());
    chunk.extend_from_slice(&0u32.to_le_bytes());
    chunk.extend_from_slice(&0u32.to_le_bytes()); // ends the chain
    chunk.extend_from_slice(&body);
    chunk
}

/// One `LCTP` emitter whose inline chain is a `FIS` image followed by a `FISP`.
///
/// The package is a single segment: the emitter payload carries the
/// particle record, the texture-reference block at `+0x300` and the chunk chain
/// inline at `texref+0x30`, which is how kind 0 ships.
struct Fixture {
    package: Vec<u8>,
    /// Package offset of the emitter payload.
    emitter: usize,
    texref: usize,
    chain: usize,
    fisp: usize,
}

fn emitter_fixture(mode: u8, kind: i16, texture_id: i16, elements: &[Vec<u8>]) -> Fixture {
    const TEXREF: usize = 0x300;
    let mut payload = vec![0u8; TEXREF + 0x30];
    put(&mut payload, 0x1d, &[mode]);
    put(&mut payload, 0x1ce, &[6]); // the version the engine requires
    put_u32(&mut payload, 0x14, TEXREF as u32);
    put(&mut payload, 0x32, &texture_id.to_le_bytes());
    put(&mut payload, TEXREF + 0x04, &kind.to_le_bytes());
    put_u32(&mut payload, TEXREF + 0x08, 0x3130_5f50); // "P_01"
    put_u32(&mut payload, TEXREF + 0x0c, 2);
    let image = vec![0u8; 0x40];
    let mut chain = Vec::new();
    chain.extend_from_slice(b"FIS\0");
    chain.extend_from_slice(&(image.len() as u32).to_le_bytes());
    chain.extend_from_slice(&0u32.to_le_bytes());
    chain.extend_from_slice(&((image.len() + 16) as u32).to_le_bytes());
    chain.extend_from_slice(&image);
    let fisp_in_chain = chain.len();
    chain.extend_from_slice(&fisp(elements));
    payload.extend_from_slice(&chain);
    let mut package = Vec::new();
    package.extend_from_slice(b"LCTP");
    package.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    package.extend_from_slice(&0u32.to_le_bytes());
    package.extend_from_slice(&0u32.to_le_bytes());
    package.extend_from_slice(&payload);
    Fixture {
        package,
        emitter: 16,
        texref: 16 + TEXREF,
        chain: 16 + TEXREF + 0x30,
        fisp: 16 + TEXREF + 0x30 + fisp_in_chain,
    }
}

fn segment(data: &[u8]) -> Segment<'_> {
    Segment {
        magic: *b"LCTP",
        offset: 0,
        previous_size: 0,
        next_delta: 0,
        data,
    }
}

#[test]
fn emitter_reference_kinds_follow_create_particles() -> io::Result<()> {
    let limits = Limits::default();
    let elements = [element(2, 1, 0, &[10.0, 20.0])];
    let fixture = emitter_fixture(3, 0, 0, &elements);
    let texture = fisp::emitter_texture(&fixture.package, &segment(&fixture.package))?
        .ok_or_else(|| io::Error::other("expected a texture reference"))?;
    assert_eq!(texture.emitter, fixture.emitter);
    assert_eq!(texture.texref, fixture.texref);
    assert_eq!(texture.mode, 3);
    assert_eq!(texture.kind, 0);
    assert_eq!(texture.version, 6);
    assert_eq!(texture.keys, [0x3130_5f50, 2]);
    assert_eq!(texture.texture_id, 0);
    // Kind 0 and every kind but 1 and 4 start the chain inline at texref+0x30.
    assert_eq!(texture.source, PackSource::Inline(fixture.chain));
    let chain = fisp::emitter_chain(&fixture.package, &texture, limits)?
        .ok_or_else(|| io::Error::other("expected a resolvable chain"))?;
    assert_eq!(chain.chunks.len(), 2);
    assert_eq!(chain.chunks[0].magic, fisp::FIS_MAGIC);
    assert_eq!(chain.fis, Some(fixture.chain));
    assert_eq!(chain.fisp, Some(fixture.fisp));

    for mode in 0..=8u8 {
        let fixture = emitter_fixture(mode, 0, 0, &elements);
        let found = fisp::emitter_texture(&fixture.package, &segment(&fixture.package))?;
        assert_eq!(
            found.is_some(),
            fisp::TEXTURE_MODES.contains(&mode),
            "mode {mode}"
        );
    }
    // Kind 1 needs the runtime texture database; it has no offline answer.
    let fixture = emitter_fixture(3, 1, 0, &elements);
    let texture = fisp::emitter_texture(&fixture.package, &segment(&fixture.package))?
        .ok_or_else(|| io::Error::other("expected a texture reference"))?;
    assert_eq!(
        texture.source,
        PackSource::Database {
            keys: [0x3130_5f50, 2]
        }
    );
    assert!(fisp::emitter_chain(&fixture.package, &texture, limits)?.is_none());
    // Kind 4 is a signed delta from the reference block, routinely negative,
    // landing on another emitter's inline pack earlier in the same package.
    let mut fixture = emitter_fixture(3, 4, 0, &elements);
    let delta = fixture.chain as i32 + 0x10 - fixture.texref as i32;
    put_u32(&mut fixture.package, fixture.texref + 0x28, delta as u32);
    let texture = fisp::emitter_texture(&fixture.package, &segment(&fixture.package))?
        .ok_or_else(|| io::Error::other("expected a texture reference"))?;
    assert_eq!(
        texture.source,
        PackSource::Indirect {
            start: fixture.chain,
            delta
        }
    );
    let chain = fisp::emitter_chain(&fixture.package, &texture, limits)?
        .ok_or_else(|| io::Error::other("expected a resolvable chain"))?;
    assert_eq!(chain.fisp, Some(fixture.fisp));
    // A negative delta reaching before the package start is refused, not wrapped.
    put_u32(
        &mut fixture.package,
        fixture.texref + 0x28,
        (-(fixture.texref as i32) - 0x100) as u32,
    );
    assert!(fisp::emitter_texture(&fixture.package, &segment(&fixture.package)).is_err());
    Ok(())
}

#[test]
fn elements_decode_headers_state_packets_and_sprite_records() -> io::Result<()> {
    let limits = Limits::default();
    let elements = [
        element(2, 2, 0, &[10.0, 20.0]),
        element(3, 1, 2, &[1.0, 2.0, 3.0]),
    ];
    let fixture = emitter_fixture(3, 0, 1, &elements);
    let pack = fisp::parse(&fixture.package, fixture.fisp, limits)?;
    assert_eq!(pack.count, 2);
    assert_eq!(pack.elements.len(), 2);
    assert_eq!(pack.sprite_count(), 2 * 2 + 3);
    let first = &pack.elements[0];
    assert_eq!(first.index, 0);
    assert_eq!((first.frames, first.passes, first.csa), (2, 2, 3));
    assert_eq!(first.loop_mode, LoopMode::Restart);
    assert_eq!(first.total_ticks, 30);
    assert_eq!(first.unknown_06, 0xbeef);
    assert_eq!((first.half_width, first.half_height), (8, 6));
    assert_eq!(first.bounding_radius(), 10.0);
    assert_eq!(first.pass_flags, [1, 1]);
    assert_eq!(first.gs_packet.len(), fisp::GS_PACKET_BYTES);
    assert_eq!(first.sprite_vif.len(), 16);
    assert_eq!(first.vif_code()?, 0x6c00_02e0);
    // The packet's parameter quad restates the header's own counts.
    assert_eq!(first.vu_parameters()?, [2, 2, 10, 0]);
    assert!(first.vu_parameters_agree()?);
    assert_eq!(first.tex0()?, [0x0000_1006, 0x0000_1007]);
    assert_eq!(first.alpha(0)?, 0x44);
    assert_eq!(first.alpha(3)?, 0x47);
    // The packet carries four ALPHA slots and no more.
    assert!(first.alpha(4).is_err());
    // Sprite records are laid out [pass][frame].
    assert_eq!(first.sequence(0)?.len(), 2);
    assert_eq!(first.sequence(1)?.len(), 2);
    assert!(first.sequence(2).is_err());
    assert_eq!(first.pass_duration_ticks(0)?, f32::from(first.total_ticks));
    let sprite = first.sequence(0)?[1];
    assert_eq!(sprite.duration_ticks(), 20.0);
    assert_eq!(sprite.duration_seconds(), 20.0 / fisp::TICKS_PER_SECOND);
    // The VU builds a strip, not a fan: (P0,P0) (P1,P0) (P0,P1) (P1,P1).
    assert_eq!(
        sprite.corners(),
        [[-1.0, -2.0], [3.0, -2.0], [-1.0, 4.0], [3.0, 4.0]]
    );
    assert_eq!(
        sprite.uvs(),
        [[0.25, 0.5], [0.75, 0.5], [0.25, 1.0], [0.75, 1.0]]
    );
    assert_eq!(sprite.q(), 1.5);
    assert_eq!(sprite.rgba, [0.5; 4]);
    assert_eq!(pack.elements[1].loop_mode, LoopMode::Hold);
    // Loop modes outside the engine's 0..2 dispatch keep their stored byte.
    let mut package = fixture.package.clone();
    put(&mut package, pack.elements[1].offset + 3, &[9]);
    let pack = fisp::parse(&package, fixture.fisp, limits)?;
    assert_eq!(pack.elements[1].loop_mode, LoopMode::Unknown(9));
    assert_eq!(pack.elements[1].loop_mode.byte(), 9);
    assert_eq!(pack.elements[1].loop_mode.name(), "unknown");
    Ok(())
}

#[test]
fn packs_reject_bad_magic_counts_and_truncated_tables() -> io::Result<()> {
    let limits = Limits::default();
    let elements = [element(2, 1, 0, &[10.0, 20.0])];
    let fixture = emitter_fixture(3, 0, 0, &elements);
    assert!(fisp::parse(&fixture.package, fixture.chain, limits).is_err());
    assert!(fisp::parse(&fixture.package, fixture.package.len(), limits).is_err());
    // An element count over the caller's budget, and one the table cannot hold.
    assert!(
        fisp::parse(
            &fixture.package,
            fixture.fisp,
            Limits {
                elements: 0,
                ..limits
            }
        )
        .is_err()
    );
    let mut package = fixture.package.clone();
    put_u32(&mut package, fixture.fisp + 0x10, 0xffff_ffff);
    assert!(fisp::parse(&package, fixture.fisp, limits).is_err());
    let mut package = fixture.package.clone();
    put_u32(&mut package, fixture.fisp + 0x10, 4);
    assert!(fisp::parse(&package, fixture.fisp, limits).is_err());
    // An element offset landing outside the package.
    let mut package = fixture.package.clone();
    put_u32(&mut package, fixture.fisp + 0x14, 0x0010_0000);
    assert!(fisp::parse(&package, fixture.fisp, limits).is_err());
    // A sprite table the package does not hold, and a sprite budget below it.
    let mut package = fixture.package.clone();
    let element = fixture.fisp + 0x10 + 8;
    put(&mut package, element, &[64, 4]);
    assert!(fisp::parse(&package, fixture.fisp, limits).is_err());
    assert!(
        fisp::parse(
            &fixture.package,
            fixture.fisp,
            Limits {
                sprites: 1,
                ..limits
            }
        )
        .is_err()
    );
    // A header truncated before its sprite table starts.
    let short = &fixture.package[..element + 0x40];
    assert!(fisp::parse(short, fixture.fisp, limits).is_err());
    Ok(())
}
