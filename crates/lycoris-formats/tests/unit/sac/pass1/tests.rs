use super::*;

#[test]
fn static_table_shape_preserves_raw_bits_and_rejects_corruption() -> io::Result<()> {
    let mut bytes = Vec::new();
    let mut sample = 0x8000_0000_u32;
    for (destination, count, components) in [
        (0x1f0_u32, 16_u32, 4_u32),
        (0x200, 128, 2),
        (0x280, 128, 2),
        (0x300, 128, 2),
        (0x380, 128, 2),
    ] {
        bytes.extend_from_slice(&0x0100_0404_u32.to_le_bytes());
        let command = if components == 4 {
            0x6c00_0000
        } else {
            0x6400_0000
        } | (count << 16)
            | destination;
        bytes.extend_from_slice(&command.to_le_bytes());
        for _ in 0..count * components {
            bytes.extend_from_slice(&sample.to_le_bytes());
            sample += 1;
        }
    }
    bytes.extend_from_slice(&0x1400_0000_u32.to_le_bytes());
    bytes.extend_from_slice(&0x1100_0000_u32.to_le_bytes());
    let tables = Tables::from_static_reference(&bytes)?;
    assert_eq!(tables.transform[0][0], 0x8000_0000);
    assert_eq!(tables.transform[15][3], 0x8000_003f);
    assert_eq!(tables.lookup[0][0], 0x8000_0040);
    assert_eq!(tables.lookup[511][1], 0x8000_043f);
    assert!(Tables::from_static_reference(&bytes[..4399]).is_err());
    bytes[4] ^= 1;
    assert!(Tables::from_static_reference(&bytes).is_err());
    Ok(())
}

// Test-only ordinary IEEE arithmetic. This is not a VU fidelity claim.
struct TestArithmetic;
impl VuAccumulator for TestArithmetic {
    type Accumulator = u32;
    fn mula(&mut self, a: u32, b: u32) -> io::Result<u32> {
        self.mul(a, b)
    }
    fn madd(&mut self, acc: u32, a: u32, b: u32) -> io::Result<u32> {
        let product = self.mul(a, b)?;
        self.add(acc, product)
    }
    fn msub(&mut self, acc: u32, a: u32, b: u32) -> io::Result<u32> {
        let product = self.mul(a, b)?;
        self.sub(acc, product)
    }
}
impl VuArithmetic for TestArithmetic {
    fn itof0(&mut self, value: i32) -> io::Result<u32> {
        Ok((value as f32).to_bits())
    }
    fn ftoi0(&mut self, bits: u32) -> io::Result<i32> {
        Ok(f32::from_bits(bits) as i32)
    }
    fn add(&mut self, a: u32, b: u32) -> io::Result<u32> {
        Ok((f32::from_bits(a) + f32::from_bits(b)).to_bits())
    }
    fn sub(&mut self, a: u32, b: u32) -> io::Result<u32> {
        Ok((f32::from_bits(a) - f32::from_bits(b)).to_bits())
    }
    fn mul(&mut self, a: u32, b: u32) -> io::Result<u32> {
        Ok((f32::from_bits(a) * f32::from_bits(b)).to_bits())
    }
    fn div(&mut self, a: u32, b: u32) -> io::Result<u32> {
        Ok((f32::from_bits(a) / f32::from_bits(b)).to_bits())
    }
}

#[test]
fn interpolation_exact_fraction_sign_and_bounds() -> io::Result<()> {
    let curve = [2.0_f32.to_bits(), 6.0_f32.to_bits(), 10.0_f32.to_bits()];
    // 1 * (1/1024) is exactly halfway between lookup indices 0 and 1.
    let scale = (1.0_f32 / 1024.0).to_bits();
    assert_eq!(
        interpolate(1, scale, &curve, &mut TestArithmetic)?,
        4.0_f32.to_bits()
    );
    assert_eq!(
        interpolate(-1, scale, &curve, &mut TestArithmetic)?,
        (-4.0_f32).to_bits()
    );
    assert_eq!(interpolate(0, scale, &[], &mut TestArithmetic)?, 0);
    assert!(interpolate(1, scale, &[], &mut TestArithmetic).is_err());
    assert!(interpolate(8, scale, &curve, &mut TestArithmetic).is_err());
    Ok(())
}

#[test]
fn exact_last_curve_endpoint_does_not_require_an_unused_upper_entry() -> io::Result<()> {
    let mut curve = [0; 512];
    curve[511] = 0x3fff_5564; // Original last curve value.
    // Actual music3 failure: -128 * scale *512 == -511 exactly.
    assert_eq!(
        interpolate(-128, 0x3bff_8000, &curve, &mut TestArithmetic)?,
        0xbfff_5564
    );
    assert_eq!(
        interpolate(128, 0x3bff_8000, &curve, &mut TestArithmetic)?,
        0x3fff_5564
    );
    // Fractional index511.5 needs actual wrapped scratch and still errors.
    assert!(interpolate(128, 0x3bff_c000, &curve, &mut TestArithmetic).is_err());
    assert!(interpolate(128, 0x3c00_0000, &curve, &mut TestArithmetic).is_err());
    Ok(())
}

#[test]
fn group_expansion_preserves_zero_groups_and_signed_order() -> io::Result<()> {
    let mut tables = Tables {
        transform: [[0; 4]; 16],
        lookup: [[0; 2]; 512],
    };
    tables.lookup[0][0] = 2.0_f32.to_bits();
    tables.lookup[1] = [6.0_f32.to_bits(), 1.0_f32.to_bits()];
    tables.lookup[129][1] = (1.0_f32 / 1024.0).to_bits();
    let mut coefficients = [1_i16; 32];
    coefficients[1] = -1;
    coefficients[2] = 0;
    let empty = super::super::Pass1Group {
        selector: 0,
        coefficients: &[],
    };
    let mut channel = super::super::Pass1Channel {
        initial_table_index: 1,
        groups: [empty; 27],
    };
    channel.groups[2] = super::super::Pass1Group {
        selector: 1,
        coefficients: &coefficients,
    };
    let result = expand_groups(&channel, &tables, &mut TestArithmetic)?;
    assert_eq!(result[0], [0; 32]);
    assert_eq!(result[1], [0; 32]);
    assert_eq!(
        &result[2][..3],
        &[4.0_f32.to_bits(), (-4.0_f32).to_bits(), 0]
    );
    assert_eq!(result[26], [0; 32]);
    channel.groups[2].selector = -1;
    assert!(expand_groups(&channel, &tables, &mut TestArithmetic).is_err());
    channel.groups[2].selector = 0;
    assert!(expand_groups(&channel, &tables, &mut TestArithmetic).is_err());
    Ok(())
}

#[test]
fn transform_pair_reversal_and_unwritten_scratch() -> io::Result<()> {
    let mut memory = [[0; 4]; 256];
    for (q, vector) in memory.iter_mut().enumerate() {
        for (lane, value) in vector.iter_mut().enumerate() {
            *value = ((q * 4 + lane) as f32).to_bits();
        }
    }
    let tables = Tables {
        transform: [[1.0_f32.to_bits(); 4]; 16],
        lookup: [[0; 2]; 512],
    };
    let result = transform_groups(&memory, &tables, &mut TestArithmetic)?;
    assert_eq!(&result[..4], &memory[..4]);
    assert_eq!(&result[220..], &memory[220..]);
    assert_eq!(result[7].map(f32::from_bits), [-7.0, -5.0, -3.0, -1.0]);
    assert_eq!(result[8].map(f32::from_bits), [63.0; 4]);
    assert_eq!(result[219].map(f32::from_bits), [1727.0; 4]);
    Ok(())
}

#[test]
fn scratch_layout_preserves_supplied_register_tail() {
    let mut groups = [[0; 32]; 27];
    for (group, values) in groups.iter_mut().enumerate() {
        for (lane, value) in values.iter_mut().enumerate() {
            *value = (group * 32 + lane) as u32;
        }
    }
    let vf1 = [0, 0x8000_0000, 0x1234_5678, 0xffff_ffff];
    let memory = prepare_scratch(&groups, vf1);
    assert_eq!(memory[0], [0, 1, 2, 3]);
    assert_eq!(memory[8], [32, 33, 34, 35]);
    assert_eq!(memory[215], [860, 861, 862, 863]);
    assert!(memory[216..].iter().all(|vector| *vector == vf1));
}
