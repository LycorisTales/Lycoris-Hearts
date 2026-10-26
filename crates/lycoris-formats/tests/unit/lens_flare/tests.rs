use super::*;

fn put(data: &mut Vec<u8>, at: usize, word: u32) {
    if data.len() < at + 4 {
        data.resize(at + 4, 0);
    }
    data[at..at + 4].copy_from_slice(&word.to_le_bytes());
}

fn float(data: &mut Vec<u8>, at: usize, value: f32) {
    put(data, at, value.to_bits());
}

#[test]
fn header_and_each_element_layout_follow_create_tree() -> io::Result<()> {
    let mut data = vec![0u8; 0x10];
    put(&mut data, 4, 0x00C0_8040);
    float(&mut data, 8, 0.75);
    data[0x0C..0x0E].copy_from_slice(&4u16.to_le_bytes());
    data[0x0E] = 1;
    data[0x0F] = 0;
    // Circle at 0x10.
    put(&mut data, 0x10, 0);
    float(&mut data, 0x14, 0.25);
    float(&mut data, 0x18, 0.5);
    for (lane, colour) in [0x11, 0x22, 0x33, 0x44].into_iter().enumerate() {
        put(&mut data, 0x1C + lane * 4, colour);
    }
    float(&mut data, 0x2C, 10.0);
    float(&mut data, 0x30, 4.0);
    float(&mut data, 0x34, 2.0);
    // Ring at 0x38.
    put(&mut data, 0x38, 1);
    float(&mut data, 0x3C, 1.5);
    float(&mut data, 0x40, 0.125);
    for lane in 0..5 {
        put(&mut data, 0x44 + lane * 4, 0x100 + lane as u32);
    }
    float(&mut data, 0x58, 3.0);
    for lane in 0..4 {
        float(&mut data, 0x5C + lane * 4, 1.0 + lane as f32);
    }
    // Iris at 0x6C.
    put(&mut data, 0x6C, 2);
    float(&mut data, 0x70, -0.5);
    float(&mut data, 0x74, 1.0);
    put(&mut data, 0x78, 0x0055_6677);
    put(&mut data, 0x7C, 6);
    float(&mut data, 0x80, 12.0);
    float(&mut data, 0x84, 5.0);
    // Flare at 0x88.
    put(&mut data, 0x88, 3);
    float(&mut data, 0x8C, 0.0);
    float(&mut data, 0x90, 0.9);
    put(&mut data, 0x94, 0xAA);
    put(&mut data, 0x98, 0xBB);
    put(&mut data, 0x9C, 4);
    put(&mut data, 0xA0, 2);
    float(&mut data, 0xA4, 30.0);
    float(&mut data, 0xA8, 40.0);
    float(&mut data, 0xAC, 6.0);
    float(&mut data, 0xB0, 2.0);
    float(&mut data, 0xB4, 3.0);
    float(&mut data, 0xB8, 1.0);
    float(&mut data, 0xBC, 0.3);
    let flare = parse(&data)?;
    assert_eq!(flare.colour, 0x00C0_8040);
    assert_eq!(flare.intensity, 0.75);
    assert!(flare.flag_23c);
    assert!(flare.screen_wash);
    assert_eq!(flare.elements.len(), 4);
    assert_eq!(
        flare.elements[0],
        Element {
            position: 0.25,
            alpha: 0.5,
            shape: Shape::Circle {
                colours: [0x11, 0x22, 0x33, 0x44],
                radius: 10.0,
                inner_width: 4.0,
                outer_width: 2.0,
            },
        }
    );
    assert_eq!(
        flare.elements[1].shape,
        Shape::Ring {
            colours: [0x100, 0x101, 0x102, 0x103, 0x104],
            hole: 3.0,
            widths: [1.0, 2.0, 3.0, 4.0],
        }
    );
    // CreateTree swaps the iris record's sides and radius words.
    assert_eq!(
        flare.elements[2].shape,
        Shape::Iris {
            colour: 0x0055_6677,
            sides: 6,
            radius: 12.0,
            soft: 5.0,
        }
    );
    // Record 0x24 is the length jitter; widths come from 0x28/0x2C.
    assert_eq!(
        flare.elements[3].shape,
        Shape::Flare(FlareShape {
            centre: 0xAA,
            edge: 0xBB,
            streaks: 4,
            rays: 2,
            length: [30.0, 40.0],
            width: [2.0, 3.0],
            length_jitter: 6.0,
            width_jitter: 1.0,
            step: 0.3,
        })
    );
    Ok(())
}

#[test]
fn nonzero_wash_byte_disables_the_wash_and_bad_records_are_refused() {
    let mut data = vec![0u8; 0x10];
    data[0x0F] = 1;
    assert!(!parse(&data).expect("empty flare").screen_wash);

    data[0x0C] = 1;
    put(&mut data, 0x10, 4);
    put(&mut data, 0x18, 0);
    assert!(parse(&data).is_err());

    let mut data = vec![0u8; 0x10];
    data[0x0C] = 1;
    put(&mut data, 0x10, 3);
    put(&mut data, 0x28, 9);
    put(&mut data, 0x44, 0);
    assert!(parse(&data).is_err());
}
