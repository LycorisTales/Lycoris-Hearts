use super::{decode, encode};

/// A picture that takes every chunk kind: runs longer than one chunk, table
/// hits, small and medium colour steps, full colours and alpha changes.
fn picture() -> ([u32; 2], Vec<[u8; 4]>) {
    let mut pixels = Vec::new();
    pixels.extend([[0, 0, 0, 255]; 70]);
    pixels.extend([[10, 20, 30, 255]; 200]);
    for step in 0..64u8 {
        pixels.push([
            10 + step % 2,
            20u8.wrapping_sub(step % 3),
            30 + step % 2,
            255,
        ]);
    }
    for step in 0..64u8 {
        pixels.push([step * 3, step * 4, step * 3 + 5, 255]);
    }
    let mut state = 0x1234_5678u32;
    for _ in 0..600 {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let [r, g, b, a] = state.to_be_bytes();
        pixels.push([r, g, b, if a < 128 { 128 } else { a }]);
    }
    pixels.extend([
        [10, 20, 30, 255],
        [0, 0, 0, 0],
        [0, 0, 0, 0],
        [10, 20, 30, 255],
    ]);
    let width = 40;
    while pixels.len() % width != 0 {
        pixels.push([1, 2, 3, 4]);
    }
    ([width as u32, (pixels.len() / width) as u32], pixels)
}

#[test]
fn a_picture_decodes_to_the_pixels_it_was_encoded_from() {
    let (dimensions, pixels) = picture();
    let stream = encode(dimensions, &pixels).unwrap();
    assert_eq!(decode(&stream, pixels.len()).unwrap(), (dimensions, pixels));
}

#[test]
fn the_stream_is_the_formats_own_bytes() {
    // Two runs of the opening pixel, a full colour, a table hit, a small step
    // and a medium step, between the header and the end marker.
    let pixels = [
        [0, 0, 0, 255],
        [0, 0, 0, 255],
        [200, 100, 50, 255],
        [0, 0, 0, 255],
        [200, 100, 50, 255],
        [201, 99, 51, 255],
        [211, 104, 56, 255],
        [1, 2, 3, 4],
    ];
    let stream = encode([4, 2], &pixels).unwrap();
    let expected: &[u8] = &[
        b'q',
        b'o',
        b'i',
        b'f',
        0,
        0,
        0,
        4,
        0,
        0,
        0,
        2,
        4,
        0,    // header
        0xc1, // run of two
        0xfe,
        200,
        100,
        50, // full colour
        0xfe,
        0,
        0,
        0,                          // the opening pixel was never stored by the encoder
        0x00 | 31,                  // table hit: (200*3 + 100*5 + 50*7 + 255*11) % 64
        0x40 | 3 << 4 | 1 << 2 | 3, // +1, -1, +1
        0x80 | 37,
        13 << 4 | 8, // green +5; red and blue +10 and +5
        0xff,
        1,
        2,
        3,
        4, // alpha changed
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        1,
    ];
    assert_eq!(stream, expected);
    assert_eq!(decode(&stream, 8).unwrap().1, pixels);
}

#[test]
fn a_damaged_or_oversized_stream_is_refused() {
    let (dimensions, pixels) = picture();
    let stream = encode(dimensions, &pixels).unwrap();
    assert!(decode(&stream, pixels.len() - 1).is_err());
    assert!(decode(&stream[..stream.len() - 9], pixels.len()).is_err());
    let mut extra = stream.clone();
    extra.insert(stream.len() - 8, 0xc0);
    assert!(decode(&extra, pixels.len()).is_err());
    let mut magic = stream;
    magic[0] = b'x';
    assert!(decode(&magic, pixels.len()).is_err());
    assert!(encode([3, 3], &pixels[..8]).is_err());
}
