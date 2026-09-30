use super::{self as movement, CrossSegment, GroundHit, GroundQuery};
use std::io;

// A floor terminating at the authored edge z=0. This exercises solver
// policy independently of asset parsing; production uses real RLF edges.
#[derive(Default)]
struct EdgeFloor {
    casts: Vec<u8>,
    destination_group: u8,
}

impl GroundQuery for EdgeFloor {
    fn height(&mut self, point: [f32; 3]) -> io::Result<GroundHit> {
        Ok(GroundHit {
            height: 7.0,
            accepted: point[2] <= 0.0,
            payload: 0,
            group: self.destination_group,
            land_event: 42,
            camera_payload: 0,
        })
    }

    fn cross_line(
        &mut self,
        group: u8,
        from: [f32; 3],
        to: [f32; 3],
    ) -> io::Result<Option<CrossSegment>> {
        self.casts.push(group);
        if group != self.destination_group {
            return Ok(None);
        }
        let t = -from[2] / (to[2] - from[2]);
        Ok(Some(CrossSegment {
            a: [-100.0, 0.0, 0.0],
            b: [100.0, 0.0, 0.0],
            cross: [from[0] + t * (to[0] - from[0]), 0.0, 0.0],
        }))
    }
}

#[test]
fn world_rotated_root_step_can_retreat_from_the_same_wall() -> io::Result<()> {
    let mut floor = EdgeFloor::default();
    let from = [0.0, 7.0, -1.0];
    let local = [0.0, 0.0, 2.0];
    let advance = movement::rotate_local_step(local, 0.0, 0.0);
    let blocked = movement::cross_vector(
        &mut floor,
        from,
        [from[0] + advance[0], from[1], from[2] + advance[2]],
        0x100,
    )?;
    assert!(!blocked.hit);
    assert_eq!(blocked.out, from);
    let retreat = movement::rotate_local_step(local, 0.0, std::f32::consts::PI);
    let recovered = movement::cross_vector(
        &mut floor,
        from,
        [from[0] + retreat[0], from[1], from[2] + retreat[2]],
        0x100,
    )?;
    assert!(recovered.hit);
    assert!(recovered.out[2] < from[2]);
    Ok(())
}

#[test]
fn wall_blocks_without_native_slide_flag() -> io::Result<()> {
    let mut floor = EdgeFloor::default();
    let from = [0.0, 7.0, -1.0];
    let result = movement::cross_vector(&mut floor, from, [3.0, 7.0, 1.0], 0x100)?;
    assert!(!result.hit);
    assert_eq!(result.out, from);
    assert_eq!(result.land_event, 42);
    Ok(())
}

#[test]
fn native_slide_flag_follows_edge_and_rechecks_floor() -> io::Result<()> {
    let mut floor = EdgeFloor::default();
    let result = movement::cross_vector(&mut floor, [0.0, 7.0, -1.0], [3.0, 7.0, 1.0], 0x500)?;
    assert!(result.hit);
    assert!(result.out[0] > 1.5);
    assert!(result.out[2] < 0.0);
    assert_eq!(result.out[1], 7.0);
    Ok(())
}

#[test]
fn perpendicular_wall_approach_is_blocked_even_with_slide_flag() -> io::Result<()> {
    let mut floor = EdgeFloor::default();
    let from = [0.0, 7.0, -1.0];
    let result = movement::cross_vector(&mut floor, from, [0.0, 7.0, 1.0], 0x500)?;
    assert!(!result.hit);
    assert_eq!(result.out, from);
    Ok(())
}

#[test]
fn accepted_floor_destination_needs_no_edge_cast() -> io::Result<()> {
    let mut floor = EdgeFloor::default();
    let result = movement::cross_vector(&mut floor, [0.0, 7.0, -2.0], [3.0, 9.0, -1.0], 0x500)?;
    assert!(result.hit);
    assert_eq!(result.out, [3.0, 7.0, -1.0]);
    assert!(floor.casts.is_empty());
    Ok(())
}

#[test]
fn edge_cast_retries_actual_destination_group() -> io::Result<()> {
    let mut floor = EdgeFloor {
        destination_group: 2,
        ..EdgeFloor::default()
    };
    let result = movement::cross_vector(&mut floor, [0.0, 7.0, -1.0], [3.0, 7.0, 1.0], 0x500)?;
    assert!(result.hit);
    assert_eq!(floor.casts, [0, 2]);
    Ok(())
}

#[test]
fn native_landscape_block_retains_contact_on_block_and_clears_on_follow_off() -> io::Result<()> {
    struct TaggedFloor {
        accepted: bool,
        queries: usize,
    }
    impl GroundQuery for TaggedFloor {
        fn height(&mut self, _: [f32; 3]) -> io::Result<GroundHit> {
            self.queries += 1;
            Ok(GroundHit {
                height: 7.0,
                accepted: self.accepted,
                payload: 0x0300_0003,
                group: 3,
                land_event: 0x0800_c900,
                camera_payload: 0x0200_0001,
            })
        }
        fn cross_line(
            &mut self,
            _: u8,
            _: [f32; 3],
            _: [f32; 3],
        ) -> io::Result<Option<CrossSegment>> {
            Ok(None)
        }
    }
    let mut query = TaggedFloor {
        accepted: true,
        queries: 0,
    };
    let mut follow = movement::FloorFollow {
        attribute: 2,
        landscape_follow: true,
        ..Default::default()
    };
    let input = movement::FloorInput {
        sync_count: 1.0,
        world_position: [0.0, 7.0, 0.0],
        differ: [1.0, 0.0, 0.0],
        yaw: 0.0,
    };
    let collision = movement::CharacterCollision::default();
    let accepted = movement::character_run_field(&mut follow, &input, &collision, &mut query)?;
    assert!(accepted.hit);
    assert_eq!(follow.group, 3);
    assert_eq!(follow.land_normal, 0x0300_0003);
    assert_eq!(follow.land_camera, 0x0200_0001);
    assert_eq!(accepted.land_camera, 0x0200_0001);

    query.accepted = false;
    let blocked = movement::character_run_field(&mut follow, &input, &collision, &mut query)?;
    assert!(!blocked.hit);
    assert_eq!(follow.group, 3);
    assert_eq!(follow.land_normal, 0x0300_0003);
    assert_eq!(follow.land_event, 0x0800_c900);
    assert_eq!(blocked.land_event, 0x0800_c900);
    // Actual map740/script201 tests this byte before restoring white.
    assert_eq!(
        movement::land_attribute_byte(4, follow.land_normal, follow.land_event, follow.land_camera),
        Some(201)
    );
    assert_eq!(follow.land_camera, 0x0200_0001);
    assert_eq!(blocked.land_camera, 0x0200_0001);

    query.accepted = true;
    movement::character_run_field(&mut follow, &input, &collision, &mut query)?;
    assert_eq!(follow.group, 3);
    follow.landscape_follow = false;
    let queries = query.queries;
    movement::character_run_field(&mut follow, &input, &collision, &mut query)?;
    assert_eq!(follow.group, 0);
    assert_eq!(follow.land_normal, 0);
    assert_eq!(follow.land_camera, 0);
    assert_eq!(query.queries, queries);
    Ok(())
}
