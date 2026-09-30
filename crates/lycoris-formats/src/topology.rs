//! Consecutive strip indices. Winding resets for each strip; degenerates retained.
use std::io;
pub fn triangles(
    lengths: &[u32],
    vertices: u32,
    max_triangles: usize,
) -> io::Result<Vec<[u32; 3]>> {
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "strip topology exceeds vertex or triangle bounds",
        )
    };
    let mut sum = 0u32;
    let mut count = 0usize;
    for &length in lengths {
        sum = sum.checked_add(length).ok_or_else(invalid)?;
        count = count
            .checked_add(length.saturating_sub(2) as usize)
            .ok_or_else(invalid)?;
    }
    if sum != vertices || count > max_triangles {
        return Err(invalid());
    }
    let mut output = Vec::new();
    output.try_reserve_exact(count).map_err(io::Error::other)?;
    let mut base = 0;
    for &length in lengths {
        for i in 0..length.saturating_sub(2) {
            let a = base + i;
            let b = a + 1;
            let c = a + 2;
            output.push(if i & 1 == 0 { [a, b, c] } else { [a, c, b] });
        }
        base += length;
    }
    Ok(output)
}
