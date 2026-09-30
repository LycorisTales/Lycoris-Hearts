use super::*;

#[test]
fn live_pool_snapshot_preserves_fields_masks_and_relative_successors() {
    let primitive = Primitive {
        masked_word: 0x10000000,
        masked_word_written: true,
        attribute_mask: 0x18000000,
        depth: Some(869),
        position: Some([-331, -119]),
        source_uv: Some([100, 200]),
        origin: Some([2, 4]),
        size: Some([40, 30]),
        scale: Some([-0.0, 1.25]),
        colours: Some([1, 2, 3, 4]),
        texture_page: Some(0x12345678),
        angle: Some(-0.75),
        byte_pair: Some([5, 6]),
        bit_pair: Some([1, 0]),
    };
    let mut pool = Sequence::new(2, [0, 0]);
    pool.primitives[0] = primitive;
    let snapshot = pool.snapshot();
    assert_eq!(snapshot.evaluate(0.0, [0, 0]).primitives, pool.primitives);
    assert_eq!(
        snapshot.evaluate(0.0, [0, 0]).primitives[0]
            .scale
            .map(|scale| scale[0].to_bits()),
        Some((-0.0f32).to_bits())
    );
    let delta = Command {
        slot: 2,
        field: Field::Position,
        kind: CommandKind::Relative(2),
        operand: [7i16, -8].into_iter().flat_map(i16::to_le_bytes).collect(),
    };
    let mut retained = snapshot.evaluate(0.0, [0, 0]);
    apply_command(&mut retained.primitives[0], &delta, [0, 0]);
    apply_command(&mut pool.primitives[0], &delta, [0, 0]);
    assert_eq!(
        retained.snapshot().evaluate(0.0, [0, 0]).primitives,
        pool.primitives
    );
    assert_eq!(retained.snapshot().blocks[0].records.len(), 2);
}

fn transfer(width: u16, height: u16) -> crate::fis::Transfer {
    crate::fis::Transfer {
        bitbltbuf: 1u64 << 48,
        trxpos: 0,
        trxreg: u64::from(width) | (u64::from(height) << 32),
        trxdir: 0,
    }
}

fn binding(csa: u8) -> PageBinding {
    PageBinding {
        psm: PSMT4HL,
        tcc: 1,
        tfx: 0,
        four_bit: true,
        clut_block: 0,
        csa,
        nibble: Some(Nibble::Low),
    }
}

#[test]
fn csm1_palette_mapping_preserves_a_sixteen_wide_upload() -> io::Result<()> {
    assert_eq!(
        csm1_palette_sources(&transfer(16, 16), &binding(0), 256)?,
        [0, 1, 2, 3, 4, 5, 6, 7, 16, 17, 18, 19, 20, 21, 22, 23,]
    );
    Ok(())
}

#[test]
fn csm1_palette_mapping_uses_the_actual_thirty_two_wide_rows() -> io::Result<()> {
    assert_eq!(
        csm1_palette_sources(&transfer(32, 16), &binding(0), 512)?,
        [0, 1, 2, 3, 4, 5, 6, 7, 32, 33, 34, 35, 36, 37, 38, 39,]
    );
    assert_eq!(
        csm1_palette_sources(&transfer(32, 16), &binding(7), 512)?,
        [
            200, 201, 202, 203, 204, 205, 206, 207, 232, 233, 234, 235, 236, 237, 238, 239,
        ]
    );
    Ok(())
}
