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
