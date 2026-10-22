use super::*;

fn reference(sample: impl Fn(usize, usize, usize) -> u8) -> Frame {
    let mut frame = Frame::default();
    frame.allocate(32, 32);
    for (plane, data) in frame.planes_mut().into_iter().enumerate() {
        let width = if plane == 0 { 32 } else { 16 };
        for (i, value) in data.iter_mut().enumerate() {
            *value = sample(plane, i % width, i / width);
        }
    }
    frame
}

fn predict(reference: &Frame, motion: &Motion, average: bool, current: &mut Frame) {
    let mut planes = current.planes_mut();
    predict_macroblock(&mut planes, reference, 0, 0, motion, average);
}

#[test]
fn frame_prediction_interpolates_and_averages() {
    let source = reference(|_, x, y| (2 * x + 4 * y) as u8);
    let mut current = Frame::default();
    current.allocate(32, 32);
    // (3, 5) half samples: integer (1, 2), both half flags.
    let motion = Motion {
        vectors: [(3, 5), (0, 0)],
        ..Motion::ZERO
    };
    predict(&source, &motion, false, &mut current);
    let [luma, cb, _] = current.planes();
    for j in 0..16 {
        for i in 0..16 {
            // (4 * (2x + 4y) + 12 + 2) >> 2 with x = 1 + i, y = 2 + j.
            assert_eq!(usize::from(luma[j * 32 + i]), 2 * (1 + i) + 4 * (2 + j) + 3);
        }
    }
    // Chroma vector (3 / 2, 5 / 2) = (1, 2): half x, integer y + 1, so the
    // average of samples (0, 1) = 4 and (1, 1) = 6, rounded up.
    assert_eq!(cb[0], 5);

    // Averaging a zero-vector prediction of the same picture into it.
    let zero = Motion::ZERO;
    predict(&source, &zero, true, &mut current);
    let [luma, ..] = current.planes();
    // (13 + 0 + 1) / 2.
    assert_eq!(luma[0], 7);
}

#[test]
fn field_prediction_reads_the_selected_fields() {
    let source = reference(|_, _, y| if y % 2 == 0 { 10 } else { 200 });
    let mut current = Frame::default();
    current.allocate(32, 32);
    let motion = Motion {
        motion_type: MotionType::Field,
        vectors: [(0, 0), (0, 2)],
        field_select: [true, false],
    };
    predict(&source, &motion, false, &mut current);
    let [luma, cb, cr] = current.planes();
    for row in 0..16 {
        // Top field lines come from the bottom reference field.
        let expected = if row % 2 == 0 { 200 } else { 10 };
        assert!(luma[row * 32..row * 32 + 16].iter().all(|&v| v == expected));
    }
    for row in 0..8 {
        let expected = if row % 2 == 0 { 200 } else { 10 };
        assert_eq!((cb[row * 16], cr[row * 16 + 7]), (expected, expected));
    }
}

#[test]
fn vectors_outside_the_picture_replicate_edges() {
    let source = reference(|_, x, _| x as u8 * 4);
    let mut current = Frame::default();
    current.allocate(32, 32);
    let motion = Motion {
        vectors: [(-4, 0), (0, 0)],
        ..Motion::ZERO
    };
    predict(&source, &motion, false, &mut current);
    let [luma, ..] = current.planes();
    assert_eq!(&luma[..4], &[0, 0, 0, 4]);
}
