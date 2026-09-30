//! Scalar MINI/MAX selection, SCEI VU Manual v3.1 pp.91–96.
//! Normal values (including exponent255) use sign/magnitude order, not host
//! IEEE NaN rules. Unresolved raw-zero cases return errors; flags are unchanged.
//! Denormal ordering/preservation follows cottonvibes' first-hand VU research;
//! raw-zero cases remain explicitly unsupported.
use std::{cmp::Ordering, io};

fn compare(a: u32, b: u32) -> io::Result<Ordering> {
    if a & 0x7fff_ffff == 0 && b & 0x7fff_ffff == 0 && a != b {
        return Err(super::invalid(
            "VU mixed-sign zero comparison needs hardware evidence",
        ));
    }
    let negative_a = a >> 31 != 0;
    let negative_b = b >> 31 != 0;
    Ok(match (negative_a, negative_b) {
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        (true, true) => b.cmp(&a),
        (false, false) => a.cmp(&b),
    })
}

/// Preserve selected operand bits, choosing the second operand on equality.
pub fn mini(a: u32, b: u32) -> io::Result<u32> {
    Ok(if compare(a, b)? == Ordering::Less {
        a
    } else {
        b
    })
}

/// Preserve selected operand bits, choosing the second operand on equality.
pub fn max(a: u32, b: u32) -> io::Result<u32> {
    Ok(if compare(a, b)? == Ordering::Greater {
        a
    } else {
        b
    })
}

#[cfg(test)]
#[path = "../../tests/unit/sac/comparison/tests.rs"]
mod tests;
