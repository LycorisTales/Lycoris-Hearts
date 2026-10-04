use super::*;
use lycoris_engine::world::background_vibration::RootPosition;

fn put(data: &mut [u8], at: usize, value: u32) {
    data[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn scene() -> Vec<u8> {
    let mut data = vec![0; 32 + 3 * 0xa0 + 4];
    let payload = data.len() - 16;
    data[..4].copy_from_slice(b"FSS\0");
    put(&mut data, 4, payload as u32);
    // FSS header flag1 admits the following sixteen-byte node names.
    for (at, value) in [(16, 2), (20, 1), (24, 3), (28, 3)] {
        put(&mut data, at, value);
    }
    for (index, (name, position)) in [
        ("Root", [900.0_f32, 800.0, 700.0]),
        ("child", [2.0, 3.0, 4.0]),
        ("outside", [-2.0, -3.0, -4.0]),
    ]
    .into_iter()
    .enumerate()
    {
        let at = 32 + index * 0xa0;
        data[at..at + 2].copy_from_slice(&0xa0_u16.to_le_bytes());
        data[at + 2..at + 4].copy_from_slice(&0x90_u16.to_le_bytes());
        put(&mut data, at + 4, if index == 2 { u32::MAX } else { 0 });
        data[at + 14] = if index == 0 { 3 } else { 0 };
        data[at + 15] = if index == 0 { 0 } else { 1 };
        put(&mut data, at + 0x1c, 0x1ff);
        for offset in [0x20, 0x30, 0x44, 0x48, 0x4c, 0x60, 0x74, 0x78, 0x7c] {
            put(&mut data, at + offset, 1.0_f32.to_bits());
        }
        for (axis, value) in position.into_iter().enumerate() {
            put(&mut data, at + 0x34 + axis * 4, value.to_bits());
        }
        put(&mut data, at + 0x84, name.bytes().map(u32::from).sum());
        data[at + 0x90..at + 0x90 + name.len()].copy_from_slice(name.as_bytes());
    }
    let end = data.len() - 4;
    put(&mut data, end, 1);
    data
}

fn animation(kind: i16, axis: u8, values: &[f32]) -> Vec<u8> {
    let mut body = vec![0; 0x20 + 0x10];
    body[..4].copy_from_slice(b"Root");
    body[0x14..0x16].copy_from_slice(&1_i16.to_le_bytes());
    body[0x22] = axis;
    body[0x24..0x26].copy_from_slice(&kind.to_le_bytes());
    body[0x26..0x28].copy_from_slice(&1_i16.to_le_bytes());
    if kind == 1 {
        for value in values {
            body.extend_from_slice(&value.to_le_bytes());
        }
        body.extend_from_slice(&0.0_f32.to_le_bytes());
    } else {
        body.extend_from_slice(&0.0_f32.to_le_bytes());
        body.extend_from_slice(&values[0].to_le_bytes());
    }
    put(
        &mut body,
        0x28,
        (0x10 + if kind == 1 { 16 } else { 8 }) as u32,
    );
    let mut header = vec![0; 0x24];
    put(&mut header, 0, 1);
    put(&mut header, 4, 7);
    put(&mut header, 8, lycoris_formats::fas::HFAS_VERSION);
    put(&mut header, 12, 99.0_f32.to_bits());
    put(&mut header, 0x20, 16);
    let mut output = Vec::new();
    for (index, (magic, part)) in [(*b"FAS\0", body), (*b"HFAS", header)]
        .into_iter()
        .enumerate()
    {
        let mut segment = vec![0; 16];
        segment[..4].copy_from_slice(&magic);
        put(&mut segment, 4, part.len() as u32);
        put(
            &mut segment,
            12,
            if index == 0 {
                part.len() as u32 + 16
            } else {
                0
            },
        );
        segment.extend(part);
        output.extend(segment);
    }
    output
}

fn named(name: &[u8]) -> [u8; 16] {
    let mut output = [0; 16];
    output[..name.len()].copy_from_slice(name);
    output
}

fn state(position: [f32; 3]) -> BackgroundPoseState {
    BackgroundPoseState {
        map: Some(241),
        position_before_animation: Some(RootPosition { node: 0, position }),
        ..Default::default()
    }
}

#[test]
fn static_root_store_is_absolute_and_moves_only_its_prepared_subtree() -> io::Result<()> {
    let source = scene();
    let nodes = Nodes::prepare(&source, None)?.unwrap();
    assert_eq!(nodes.root_position_target()?, RootPositionTarget::Node(0));
    let mut checkpoint = state([11.0, 22.0, 33.0]);
    for _ in 0..2 {
        let child = nodes
            .sample(
                &mut None,
                241,
                &named(b"child"),
                None,
                0.0,
                &[],
                &mut checkpoint,
            )?
            .unwrap();
        assert_eq!([child[0][3], child[1][3], child[2][3]], [13.0, 25.0, 37.0]);
        let root = nodes
            .sample(
                &mut None,
                241,
                &named(b"Root"),
                None,
                0.0,
                &[],
                &mut checkpoint,
            )?
            .unwrap();
        assert_eq!([root[0][3], root[1][3], root[2][3]], [11.0, 22.0, 33.0]);
        let outside = nodes
            .sample(
                &mut None,
                241,
                &named(b"outside"),
                None,
                0.0,
                &[],
                &mut checkpoint,
            )?
            .unwrap();
        assert_eq!(
            [outside[0][3], outside[1][3], outside[2][3]],
            [-2.0, -3.0, -4.0]
        );
    }
    assert!(
        checkpoint.locals.is_empty(),
        "static scene sampling never creates animation state"
    );
    Ok(())
}

#[test]
fn background_root_saf_axis_and_whole_position_override_the_prior_store() -> io::Result<()> {
    let source = scene();
    for (kind, values, expected) in [
        (10_i16, vec![91.0], [11.0, 91.0, 33.0]),
        (1_i16, vec![7.0, 8.0, 9.0], [7.0, 8.0, 9.0]),
    ] {
        let saf = animation(kind, 1, &values);
        let nodes = Nodes::prepare(&source, Some(&saf))?.unwrap();
        let mut checkpoint = state([11.0, 22.0, 33.0]);
        let mut sampler = None;
        let root = nodes
            .sample(
                &mut sampler,
                241,
                &named(b"Root"),
                Some(0.0),
                0.0,
                &[],
                &mut checkpoint,
            )?
            .unwrap();
        assert_eq!(checkpoint.locals[0].position, expected);
        assert_eq!([root[0][3], root[1][3], root[2][3]], expected);
        // A later Background.Run installs a new Root position before the same
        // source controller, so axis-only writes keep the new unselected lanes.
        checkpoint
            .position_before_animation
            .as_mut()
            .unwrap()
            .position = [41.0, 42.0, 43.0];
        nodes.sample(
            &mut sampler,
            241,
            &named(b"Root"),
            Some(0.0),
            0.0,
            &[],
            &mut checkpoint,
        )?;
        assert_eq!(
            checkpoint.locals[0].position,
            if kind == 10 {
                [41.0, 91.0, 43.0]
            } else {
                expected
            }
        );
    }
    Ok(())
}
