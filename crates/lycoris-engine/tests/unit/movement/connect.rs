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
