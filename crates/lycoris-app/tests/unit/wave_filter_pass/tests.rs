use super::*;
#[test]
fn manager_capture_precedes_bucket_eight_and_preserves_mixed_creation_order() {
    // MakePaintingList0x00205E34..44 capture, bucket8 at+43C8, restore
    // after it0x00205FCC. Sorted buckets outside8 remain untouched.
    let objects = [
        (0, 0, 2),
        (7, 3, 9),
        (8, 0, 2),
        (8, 0, 2),
        (8, 0, 6),
        (8, 1, 1),
        (9, 0, 0),
    ];
    assert_eq!(
        order_keys(&objects, &[(0, 4), (0, 1), (1, 3)]),
        Order {
            capture_at: 2,
            after: vec![
                Command::Filter(1),
                Command::Scene(2..4),
                Command::Filter(0),
                Command::Scene(4..6),
                Command::Filter(2),
                Command::Scene(6..7)
            ]
        }
    );
}

#[test]
fn character_loads_restore_the_explicit_background_capture_mode() -> io::Result<()> {
    assert_eq!(capture_mode([None, None])?, 1);
    assert_eq!(capture_mode([Some(0), None, None])?, 0);
    assert_eq!(capture_mode([None, Some(2), None])?, 2);
    assert!(capture_mode([Some(0), Some(1)]).is_err());
    assert_eq!(profile(0)?, [576, 416]);
    assert_eq!(profile(1)?, [512, 512]);
    assert_eq!(profile(2)?, [512, 256]);
    Ok(())
}
