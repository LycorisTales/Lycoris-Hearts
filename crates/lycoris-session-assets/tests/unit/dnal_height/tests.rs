use super::*;

fn payload(samples: [i16; 4]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for word in [10i32, 10, 2, 2, 0, 0, 10, 10] {
        bytes.extend(word.to_le_bytes());
    }
    for sample in samples {
        bytes.extend(sample.to_le_bytes());
    }
    bytes
}

#[test]
fn runtime_restore_changes_the_first_height_query_without_resampling() -> io::Result<()> {
    let rest = lycoris_assets::transform::translated_root([0.0; 3])?.world;
    let mut grids = HeightGrids {
        grids: vec![Grid {
            node: 3,
            payload: payload([10; 4]).into(),
            world: rest,
            rest_world: rest,
        }],
    };
    grids.grids[0].world[1][3] = 60.0;
    let mut saved = Vec::new();
    grids.capture_runtime(&mut saved);
    grids.grids[0].world[1][3] = -20.0;
    assert_eq!(grids.height([5.0, 0.0, 5.0], 0.0)?, Some(-10.0));
    grids.validate_runtime(&saved)?;
    grids.restore_runtime(&saved);
    assert_eq!(grids.height([5.0, 0.0, 5.0], 0.0)?, Some(70.0));
    grids.reset();
    assert_eq!(grids.height([5.0, 0.0, 5.0], 0.0)?, Some(10.0));
    saved[0].node = 4;
    assert!(grids.validate_runtime(&saved).is_err());
    Ok(())
}

#[test]
fn interpolation_missing_corners_and_strict_contact_window() -> io::Result<()> {
    let bytes = payload([0, 10, 20, 30]);
    let parsed = dnal::parse(&bytes, MAX_SAMPLES)?;
    assert_eq!(local_height(&parsed, 5.0, 5.0)?, Some(15.0));
    assert_eq!(local_height(&parsed, 10.0, 5.0)?, None);
    let missing = payload([dnal::NO_SAMPLE, 10, 20, 30]);
    assert_eq!(
        local_height(&dnal::parse(&missing, MAX_SAMPLES)?, 0.0, 0.0)?,
        Some(10.0)
    );
    let empty = payload([dnal::NO_SAMPLE; 4]);
    assert_eq!(
        local_height(&dnal::parse(&empty, MAX_SAMPLES)?, 5.0, 5.0)?,
        None
    );
    let world = lycoris_assets::transform::translated_root([100.0, 7.0, 200.0])?.world;
    let grids = HeightGrids {
        grids: vec![Grid {
            node: 0,
            payload: bytes.into(),
            world,
            rest_world: world,
        }],
    };
    assert_eq!(grids.height([105.0, 22.0, 205.0], 10.0)?, Some(22.0));
    assert_eq!(grids.height([105.0, 32.0, 205.0], 10.0)?, None);
    assert_eq!(grids.height([105.0, 31.0, 205.0], 10.0)?, Some(22.0));
    Ok(())
}
