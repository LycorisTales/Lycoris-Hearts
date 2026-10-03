use super::*;

/// Lay one engine, one pool, one bit array and `capacity` elements into a
/// small EE image, at the offsets §"The layout" names.
/// One live slot: `(slot, position, colour, quad, sprite record)`.
type Live = (usize, [f32; 4], [f32; 4], [f32; 4], i32);

fn image(live: &[Live], capacity: u32) -> Vec<u8> {
    const ENGINE: u32 = 0x0001_0000;
    const POOL: u32 = 0x0002_0000;
    const BITS: u32 = 0x0003_0000;
    const ARRAY: u32 = 0x0004_0000;
    let mut bytes = vec![0u8; 0x0010_0000];
    let mut word = |address: u32, value: u32| {
        let at = address as usize;
        bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
    };
    word(ENGINE, ENGINE_VTABLES[1]);
    word(ENGINE + 0xA80, POOL);
    word(ENGINE + 0xAAC, live.len() as u32);
    word(POOL + 0x0C, capacity);
    word(POOL + 0x14, ARRAY);
    word(POOL + 0x1C, BITS);
    word(POOL + 0x28, 1.0f32.to_bits());
    word(BITS + 0x08, BITS + 0x40);
    word(ENGINE + 0xAA0, 45.254833f32.to_bits());
    word(ENGINE + 0xAA4, 10.0f32.to_bits());
    word(ENGINE + 0xAA8, 10.0f32.to_bits());
    // The identity draw matrix with a translation, in the console's own
    // `M * point` layout: the translation is each row's `w`.
    for row in 0..4u32 {
        for lane in 0..4u32 {
            let value = if row == lane { 1.0f32 } else { 0.0 };
            word(ENGINE + 0x90 + row * 16 + lane * 4, value.to_bits());
        }
    }
    for (row, value) in [7.0f32, 8.0, 9.0].into_iter().enumerate() {
        word(ENGINE + 0x90 + row as u32 * 16 + 12, value.to_bits());
    }
    let mut alive = 0u32;
    for (slot, position, colour, quad, record) in live {
        alive |= 1 << slot;
        let element = ARRAY + *slot as u32 * ELEMENT_STRIDE;
        for lane in 0..4u32 {
            word(element + 0x10 + lane * 4, position[lane as usize].to_bits());
            word(element + 0x20 + lane * 4, colour[lane as usize].to_bits());
            word(element + 0x80 + lane * 4, quad[lane as usize].to_bits());
        }
        word(element + 0xA4, *record as u32);
    }
    word(BITS + 0x40, alive);
    bytes
}

#[test]
fn one_pool_reads_back_its_live_slots_and_only_those() -> io::Result<()> {
    let bytes = image(
        &[
            (
                0,
                [1.0, 2.0, 3.0, 1.0],
                [135.8791, 24.73298, 0.0, 35.52549],
                [0.05286423, 0.8393891, 0.9033555, 0.0],
                3,
            ),
            (
                4,
                [0.0, -10.0, 0.0, 1.0],
                [200.0, 100.0, 0.0, 60.0],
                [0.0, 1.0, 1.0, 0.0],
                1,
            ),
        ],
        7,
    );
    let engines = read_engine_image(bytes)?;
    assert_eq!(engines.len(), 1);
    let engine = &engines[0];
    assert_eq!(engine.capacity, 7);
    assert_eq!(engine.live, 2);
    assert_eq!(engine.elements.len(), 2);
    assert_eq!(engine.elements[0].slot, 0);
    assert_eq!(engine.elements[1].slot, 4);
    assert_eq!(engine.elements[0].record, 3);
    assert_eq!(engine.width, 1.0);
    assert_eq!(engine.translation(), [7.0, 8.0, 9.0]);
    // The stored position is engine-local and the draw matrix carries it.
    assert_eq!(
        engine.world_position(&engine.elements[0]),
        [8.0, 10.0, 12.0]
    );
    Ok(())
}

#[test]
#[ignore = "requires original USA game source through LYCORIS_GAME_PATH"]
fn source_textureless_primitives_do_not_dereference_console_sprite_records() -> io::Result<()> {
    use lycoris_engine::world::EventAssets;
    use lycoris_session_assets::SourceAssets;

    let path =
        std::env::var_os("LYCORIS_GAME_PATH").ok_or_else(|| other("LYCORIS_GAME_PATH required"))?;
    let (mut assets, build, _) = SourceAssets::open(Path::new(&path))?;
    assert_eq!(build, lycoris_core::GameBuild::Usa);
    let pack = assets
        .map_particle_pack(400)?
        .ok_or_else(|| other("map400 particle source missing"))?;
    let prepared = particle_draw::prepare_pack(&pack)?;
    for (node_index, renderer) in [(101, 0), (102, 2)] {
        let node = pack
            .tree
            .iter()
            .find(|node| node.node_index == node_index)
            .ok_or_else(|| other("textureless source node missing"))?;
        assert_eq!(node.parameters.renderer, renderer);
        assert_eq!(node.parameters.kind, if renderer == 0 { 1 } else { 4 });
        let colour = [70.0, 90.0, 120.0, 128.0];
        let mut engines = read_engine_image(image(
            &[(0, [1.0, 2.0, 3.0, 99.0], colour, [1000.0; 4], 999)],
            1,
        ))?;
        let engine = &mut engines[0];
        engine.matrix =
            std::array::from_fn(|row| std::array::from_fn(|lane| node.engine_matrix[lane][row]));
        engine.elements[0].tail = Some([1.0, 1.0, 3.0, 99.0]);
        // A console tail is observed after native Preprocedure has applied
        // its alpha loss. The draw adapter must not apply it a second time.
        let tail_colour = [70.0, 90.0, 120.0, 64.0];
        engine.elements[0].tail_colour = Some(tail_colour);
        let mut notes = Vec::new();
        let draws = engine_draws(&engines, &pack, &prepared, 0, &mut notes)?;
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(draws.len(), 1);
        assert_eq!(draws[0].node_index, node_index as u32);
        assert!(!draws[0].textured && draws[0].image.is_none());
        assert_eq!(draws[0].elements[0].colour, colour);
        assert_eq!(draws[0].elements[0].record_rgba, [1.0; 4]);
        if renderer == 2 {
            assert!(draws[0].elements[0].tail.is_some());
            assert_eq!(draws[0].elements[0].tail_colour, Some(tail_colour));
            assert_eq!(draws[0].elements[0].tail_element_colour, Some(tail_colour));
        }
    }
    Ok(())
}

#[test]
fn a_chain_count_ahead_of_the_bitmap_is_read_not_refused() -> io::Result<()> {
    // The `506_03 - Inside` shape: capacity 20, two of the twenty retired
    // by the same Run that drew them, so +0xAAC is 20 against 18 alive.
    let live: Vec<Live> = (0..18)
        .map(|slot| {
            (
                slot,
                [slot as f32, 2.0, 3.0, 1.0],
                [122.0, 200.0, 58.0, 15.82],
                [0.0, 1.0, 1.0, 0.0],
                0,
            )
        })
        .collect();
    let mut bytes = image(&live, 20);
    bytes[0x0001_0AAC..0x0001_0AB0].copy_from_slice(&20u32.to_le_bytes());
    let engines = read_engine_image(bytes)?;
    assert_eq!(engines.len(), 1, "the pool is read, not skipped");
    let engine = &engines[0];
    assert_eq!(engine.capacity, 20);
    assert_eq!(engine.live, 20, "engine+0xAAC, the last Run's chain count");
    assert_eq!(engine.alive(), 18, "the bit array popcount");
    assert_eq!(engine.elements.len(), 18, "only the alive slots are walked");
    assert_eq!(engine.chain_lag(), 2, "the two the Run drew and retired");
    Ok(())
}

#[test]
fn a_bitmap_ahead_of_the_chain_count_is_read_too() -> io::Result<()> {
    let live: Vec<Live> = (0..5)
        .map(|slot| (slot, [0.0; 4], [0.0; 4], [0.0; 4], 0))
        .collect();
    let mut bytes = image(&live, 7);
    bytes[0x0001_0AAC..0x0001_0AB0].copy_from_slice(&3u32.to_le_bytes());
    let engines = read_engine_image(bytes)?;
    assert_eq!(engines.len(), 1);
    assert_eq!(engines[0].alive(), 5);
    assert_eq!(engines[0].chain_lag(), -2);
    Ok(())
}

/// The check that replaces the equality: no bit may be set past the
/// capacity, because neither `Emit` nor the retire ever addresses one.
#[test]
fn a_bit_set_past_the_capacity_is_not_a_pool() -> io::Result<()> {
    let mut bytes = image(&[(0, [0.0; 4], [0.0; 4], [0.0; 4], 0)], 7);
    // Slot 9 in a seven-slot pool.
    bytes[0x0003_0040..0x0003_0044].copy_from_slice(&0b10_0000_0001u32.to_le_bytes());
    assert!(read_engine_image(bytes)?.is_empty());
    Ok(())
}

/// A `+0xAAC` larger than the pool is still refused: `Run` can never
/// accumulate more elements than the pool has slots.
#[test]
fn a_chain_count_larger_than_the_pool_is_refused() -> io::Result<()> {
    let mut bytes = image(&[(0, [0.0; 4], [0.0; 4], [0.0; 4], 0)], 7);
    bytes[0x0001_0AAC..0x0001_0AB0].copy_from_slice(&64u32.to_le_bytes());
    assert!(read_engine_image(bytes)?.is_empty());
    Ok(())
}

/// A live slot whose element is not finite is unrelated heap behind a
/// matching vtable, not a pool.
#[test]
fn a_live_slot_holding_a_non_finite_element_is_refused() -> io::Result<()> {
    let mut bytes = image(&[(0, [1.0, 2.0, 3.0, 1.0], [0.0; 4], [0.0; 4], 0)], 7);
    bytes[0x0004_0010..0x0004_0014].copy_from_slice(&f32::NAN.to_bits().to_le_bytes());
    assert!(read_engine_image(bytes)?.is_empty());
    Ok(())
}

/// Compare the whole reader with an explicitly supplied memory capture.
#[test]
#[ignore = "requires an extracted savestate directory in LYCORIS_SAVESTATE_EE"]
fn the_five_hundred_thirteen_savestate_holds_two_engines_and_ten_elements() -> io::Result<()> {
    let path = std::env::var("LYCORIS_SAVESTATE_EE").map_err(other)?;
    let engines = read_engines(Path::new(&path))?;
    let fireplace: Vec<_> = engines
        .iter()
        .filter(|engine| engine.address == 0x01DE_70B0 || engine.address == 0x01DE_8D40)
        .collect();
    assert_eq!(fireplace.len(), 2, "both 500/13 fireplace engines");
    for engine in &fireplace {
        assert_eq!(engine.vtable, ENGINE_VTABLES[1], "particle engine2");
        // Both 500/13 states were taken with the chain and the bitmap in
        // step; a lag would be reported, not refused.
        assert_eq!(engine.chain_lag(), 0);
        assert_eq!(engine.renderer, 3, "the sprite renderer");
        assert_eq!(engine.layer, 1, "SSFPARTICLE+0x6E");
        assert_eq!(engine.blend_index, 0, "SSFPARTICLE+0x2F");
        assert_eq!(engine.width, 1.0, "GetWidth, pool +0x28");
        // The live GS packet the engine hands the GS: pass 0 is the
        // additive equation, whatever the authored index says.
        assert_eq!(engine.alpha_registers[0], 0x48);
    }
    Ok(())
}

#[test]
#[ignore = "requires an extracted savestate directory in LYCORIS_SAVESTATE_EE"]
fn the_506_3_inside_engine_is_read_although_its_chain_count_is_ahead() -> io::Result<()> {
    let path = std::env::var("LYCORIS_SAVESTATE_EE").map_err(other)?;
    let engines = read_engines(Path::new(&path))?;
    assert_eq!(engines.len(), 1, "the state holds exactly one pool");
    let engine = &engines[0];
    assert_eq!(engine.address, 0x01DE_70B0);
    assert_eq!(engine.vtable, ENGINE_VTABLES[1], "particle engine2");
    assert_eq!(engine.capacity, 20);
    assert_eq!(engine.live, 20, "engine+0xAAC");
    assert_eq!(engine.alive(), 18, "the bit array popcount");
    assert_eq!(engine.chain_lag(), 2);
    assert_eq!(engine.renderer, 3);
    assert_eq!(engine.layer, 1);
    assert_eq!(engine.width, 1.0);
    assert_eq!(engine.alpha_registers[0], 0x44);
    Ok(())
}
