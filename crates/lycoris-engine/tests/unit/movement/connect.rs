use super::*;

fn sample(point: [f32; 3]) -> Option<CaptureSample> {
    let mut matrix = crate::dynamics::IDENTITY;
    for lane in 0..3 {
        matrix[lane][3] = point[lane];
    }
    Some(CaptureSample {
        matrix,
        character: Some(ActorId {
            index: 3,
            generation: 7,
        }),
    })
}

fn controller(kind: u8) -> MovementConnect {
    let mut connection = MovementConnect::default();
    connection.initialize(
        kind,
        CaptureTarget::Character {
            number: 1,
            variant: 0,
        },
    );
    connection
}

fn frame(point: [f32; 3], own: [f32; 3], sync: f32) -> ConnectFrame {
    ConnectFrame {
        sample: sample(point),
        self_position: own,
        incoming_differ: [0.0; 3],
        sync,
    }
}

#[test]
fn root_capture_uses_local_offset_and_stops_on_missing_target() -> io::Result<()> {
    let mut connection = controller(1);
    connection.capture_local = true;
    connection.capture_offset = [1.0, -85.0, 3.0, 0.0];
    connection.params.priority_delta = 4;
    assert_eq!(
        connection.process(frame([10.0, 20.0, 30.0], [100.0; 3], 3.0))?,
        ConnectOutcome::Position([11.0, -65.0, 33.0])
    );
    assert_eq!(
        connection.cached_character,
        Some(ActorId {
            index: 3,
            generation: 7
        })
    );
    assert_eq!(
        connection.process(ConnectFrame {
            sample: None,
            ..frame([0.0; 3], [0.0; 3], 1.0)
        })?,
        ConnectOutcome::Disconnected { priority_delta: 4 }
    );
    assert_eq!(connection.kind, 0);
    assert_eq!(connection.params.priority_delta, 0);
    assert_eq!(connection.cached_character, None);
    assert_eq!(connection.captured_matrix, crate::dynamics::IDENTITY);
    assert_eq!(connection.captured_position, [1.0, -85.0, 3.0]);
    assert!(connection.has_retained_state());
    assert_eq!(
        connection.process(frame([50.0; 3], [0.0; 3], 1.0))?,
        ConnectOutcome::Idle
    );
    Ok(())
}

#[test]
fn capture_offset_uses_full_matrix_when_local_and_translation_when_world() -> io::Result<()> {
    let mut connection = controller(1);
    connection.capture_offset = [2.0, 3.0, 4.0, 0.0];
    let matrix = [
        [0.0, -1.0, 0.0, 10.0],
        [1.0, 0.0, 0.0, 20.0],
        [0.0, 0.0, 1.0, 30.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let sample = Some(CaptureSample {
        matrix,
        character: None,
    });
    connection.capture_local = true;
    assert!(connection.capture(sample)?);
    assert_eq!(connection.captured_position, [7.0, 22.0, 34.0]);
    connection.capture_local = false;
    assert!(connection.capture(sample)?);
    assert_eq!(connection.captured_position, [12.0, 23.0, 34.0]);
    Ok(())
}

#[test]
fn type_four_blends_without_sync_and_only_positive_rate_gaps_are_limited() -> io::Result<()> {
    let mut connection = controller(4);
    connection.params.rate_a = 0.0;
    connection.params.rate_b = 0.5;
    connection.params.limit_a = 0.125;
    let mut duplicate = connection.clone();
    assert_eq!(
        connection.process(frame([100.0, 0.0, 0.0], [20.0, 0.0, 0.0], 2.0))?,
        ConnectOutcome::Position([40.0, 0.0, 0.0])
    );
    assert_eq!(connection.params.rate_a, 0.25);
    duplicate.params.limit_a = -1.0;
    duplicate.params.rate_b = 0.25;
    assert_eq!(
        duplicate.process(frame([100.0, 0.0, 0.0], [20.0, 0.0, 0.0], 9.0))?,
        ConnectOutcome::Position([40.0, 0.0, 0.0])
    );
    connection.params.rate_b = -0.25;
    assert_eq!(
        connection.process(frame([100.0, 0.0, 0.0], [20.0, 0.0, 0.0], 1.0))?,
        ConnectOutcome::Position([0.0, 0.0, 0.0])
    );
    assert_eq!(
        connection.params.rate_a, -0.25,
        "the native decrease snaps rather than ramps"
    );
    Ok(())
}

#[test]
fn spring_retains_velocity_and_includes_differ_only_when_requested() -> io::Result<()> {
    let mut connection = controller(3);
    connection.params.rate_b = 0.25;
    connection.params.speed_b = 0.5;
    connection.params.second = [2.0, 0.0, 0.0, 1.0];
    connection.params.field_152 = 1;
    let input = ConnectFrame {
        incoming_differ: [4.0, 0.0, 0.0],
        ..frame([10.0, 0.0, 0.0], [0.0; 3], 2.0)
    };
    assert_eq!(
        connection.process(input)?,
        ConnectOutcome::Position([10.0, 0.0, 0.0])
    );
    assert_eq!(connection.params.second, [3.0, 0.0, 0.0, 0.5]);
    connection.params.field_152 = 0;
    assert_eq!(
        connection.process(frame([10.0, 0.0, 0.0], [0.0; 3], 2.0))?,
        ConnectOutcome::Position([10.0, 0.0, 0.0])
    );
    assert_eq!(connection.params.second, [5.0, 0.0, 0.0, 0.5]);
    Ok(())
}

#[test]
fn retarget_keeps_offset_and_parameters_but_clears_node_matrix_and_pointer() -> io::Result<()> {
    let mut connection = controller(4);
    connection.capture_offset = [1.0, 2.0, 3.0, 0.0];
    connection.params.rate_b = 0.065;
    connection.capture(sample([20.0; 3]))?;
    let before = connection.captured_position;
    connection.retarget_name(CaptureTarget::Map, *b"0123456789ABCDEF");
    assert_eq!(&connection.name, b"0123456789ABCDE\0");
    assert_eq!(connection.capture_offset, [1.0, 2.0, 3.0, 0.0]);
    assert_eq!(connection.params.rate_b, 0.065);
    assert_eq!(connection.captured_position, before);
    assert_eq!(connection.captured_matrix, crate::dynamics::IDENTITY);
    assert_eq!(connection.cached_character, None);
    Ok(())
}

#[test]
fn priority_setter_obeys_signed_native_range_and_connection_survives_clear() {
    assert_eq!(set_priority(100, 101, false), 100);
    assert_eq!(set_priority(100, -1, true), 99);
    assert_eq!(set_priority(-100, -1, true), -100);
    let mut movement = crate::movement::CharacterMove::new();
    *movement.connection_mut() = controller(4);
    movement.connection_mut().params.rate_b = -0.0;
    let before = movement.connection().clone();
    movement.clear();
    assert_eq!(
        movement.connection(),
        &before,
        "Clear299CD0 preserves the embedded connection"
    );
    let mut words = Vec::new();
    movement.fold_special_digest(&mut |word| words.push(word));
    movement.connection_mut().params.rate_b = 0.0;
    let mut changed = Vec::new();
    movement.fold_special_digest(&mut |word| changed.push(word));
    assert_ne!(
        words, changed,
        "signed-zero writes are retained in state identity"
    );
}
