use super::*;
use std::cell::RefCell;

fn id(index: u16) -> ActorId {
    ActorId {
        index,
        generation: 1,
    }
}
fn facts() -> MovementFacts {
    MovementFacts {
        owner: id(0),
        position: [0.0; 3],
        public_status: 1,
        holding_target: false,
        sync: 1.0,
    }
}
struct Query {
    target: Option<MovementTarget>,
    geometry: ApproachGeometry,
    special: bool,
    floor: f32,
    steering: Steering,
    requests: RefCell<Vec<SteeringQuery>>,
}
impl Default for Query {
    fn default() -> Self {
        Self {
            target: Some(MovementTarget {
                position: [0.0, 0.0, 100.0],
                attached: true,
                live: true,
                holding_target: false,
            }),
            geometry: ApproachGeometry {
                target_point: [0.0, 0.0, 100.0],
                own_point: [0.0, 0.0, 10.0],
                intersection: [0.0, 0.0, 0.0],
            },
            special: false,
            floor: 0.0,
            steering: Steering {
                direction: [0.0, 0.0, 1.0],
                detour_count: 2,
            },
            requests: RefCell::new(Vec::new()),
        }
    }
}
impl MovementQuery for Query {
    fn target(&self, _: ActorId) -> Option<MovementTarget> {
        self.target
    }
    fn steer(&self, request: SteeringQuery) -> io::Result<Steering> {
        self.requests.borrow_mut().push(request);
        Ok(self.steering)
    }
    fn approach(&self, _: ActorId, _: ActorId, _: bool) -> io::Result<ApproachGeometry> {
        Ok(self.geometry)
    }
    fn special_stop(&self, _: ActorId, _: ActorId) -> io::Result<bool> {
        Ok(self.special)
    }
    fn floor_height(&self, _: ActorId, _: [f32; 3]) -> io::Result<f32> {
        Ok(self.floor)
    }
}
fn character_request() -> MovementRequest {
    MovementRequest::Character {
        target: id(1),
        mode: -1,
        magnitude: 0.8,
        angle_offset: 0.0,
        flags: 4,
    }
}

#[test]
fn direction_request_uses_avert_distance_and_does_not_invent_arrival() {
    let mut state = MovementState::default();
    let query = Query::default();
    state
        .start(
            id(0),
            MovementRequest::Direction {
                mode: -1,
                magnitude: 0.7,
                yaw: 0.0,
                flags: 1,
            },
            0.0,
        )
        .unwrap();
    let frame = state.process(facts(), &query).unwrap();
    assert_eq!(frame.desired_move, Some([0.0, 0.0, 1.0]));
    assert_eq!(frame.result, MovementResult::Moving);
    let requests = query.requests.borrow();
    assert_eq!(requests[0].destination, [0.0, 0.0, 500.0]);
    assert_eq!(requests[0].magnitude, 0.7);
    assert_eq!(requests[0].flags, 1);
    assert_eq!(frame.detour_count, 2);
    assert!(state.is_moving());
}

#[test]
fn point_arrival_is_strict_and_default_zero_never_arrives() {
    let query = Query::default();
    let mut state = MovementState::default();
    let request = MovementRequest::Point {
        point: [0.0, 500.0, 0.0],
        mode: -1,
        magnitude: 1.0,
        angle_offset: 0.0,
        flags: 0,
    };
    state.start(id(0), request, 0.0).unwrap();
    assert_eq!(
        state.process(facts(), &query).unwrap().result,
        MovementResult::Moving
    );
    state.set_suitable_distance(10.0).unwrap();
    state
        .start(
            id(0),
            MovementRequest::Point {
                point: [10.0, 500.0, 0.0],
                mode: -1,
                magnitude: 1.0,
                angle_offset: 0.0,
                flags: 0,
            },
            0.0,
        )
        .unwrap();
    assert_eq!(
        state.process(facts(), &query).unwrap().result,
        MovementResult::Moving
    );
    state.start(id(0), request, 0.0).unwrap();
    assert_eq!(
        state.process(facts(), &query).unwrap().result,
        MovementResult::Arrived
    );
    assert!(!state.is_moving());
}

#[test]
fn target_losses_and_holding_stop_before_geometry_queries() {
    let mut state = MovementState::default();
    state.start(id(0), character_request(), 0.0).unwrap();
    let query = Query {
        target: None,
        ..Query::default()
    };
    assert_eq!(
        state.process(facts(), &query).unwrap().result,
        MovementResult::TargetLost
    );
    assert!(!state.is_moving());
    assert!(query.requests.borrow().is_empty());
    let query = Query {
        target: Some(MovementTarget {
            holding_target: true,
            ..Query::default().target.unwrap()
        }),
        ..Query::default()
    };
    state.start(id(0), character_request(), 0.0).unwrap();
    assert_eq!(
        state.process(facts(), &query).unwrap().result,
        MovementResult::TargetHeld
    );
    assert!(!state.is_moving());
    assert!(query.requests.borrow().is_empty());
}

#[test]
fn orbit_angle_rotates_steering_and_excludes_the_target() {
    let mut state = MovementState::default();
    let query = Query::default();
    state
        .start(
            id(0),
            MovementRequest::Character {
                target: id(1),
                mode: -1,
                magnitude: 1.0,
                angle_offset: std::f32::consts::FRAC_PI_2,
                flags: 0,
            },
            0.0,
        )
        .unwrap();
    let movement = state
        .process(facts(), &query)
        .unwrap()
        .desired_move
        .unwrap();
    assert!(movement[0] > 0.99999 && movement[2].abs() < 1e-6);
    assert_eq!(query.requests.borrow()[0].exclude_target, Some(id(1)));
}

#[test]
fn move_stop_preserves_result_and_self_target_refusal_preserves_old_request() {
    let mut state = MovementState::default();
    let old = character_request();
    state.start(id(0), old, 0.0).unwrap();
    assert!(
        state
            .start(
                id(0),
                MovementRequest::Character {
                    target: id(0),
                    mode: -1,
                    magnitude: 1.0,
                    angle_offset: 0.0,
                    flags: 0
                },
                0.0
            )
            .is_err()
    );
    assert_eq!(state.request, Some(old));
    state.result = MovementResult::TargetHeld;
    state.stop();
    assert_eq!(state.result, MovementResult::TargetHeld);
}

#[test]
fn physical_approach_uses_closest_point_difference_and_apc_stop_range() {
    let mut state = MovementState::default();
    let attack = AttackApproach {
        stop_range: 20.0,
        class: 0,
        reach: 80.0,
        angle: 1.0,
        weapon_extent: true,
    };
    let request = MovementRequest::Attack {
        target: id(1),
        mode: -1,
        magnitude: 1.0,
        flags: 0,
        attack,
    };
    assert_eq!(
        state.start(id(0), request, -20.0).unwrap(),
        Some(AttackArea {
            range: 60.0,
            angle: 1.0
        })
    );
    // The auxiliary point is the chosen self volume's centre. A far target
    // must keep moving: native f7-f1 is100-10, not10-100.
    let query = Query::default();
    assert_eq!(
        state.process(facts(), &query).unwrap().result,
        MovementResult::Moving
    );
    assert_eq!(query.requests.borrow()[0].exclude_target, Some(id(1)));
    let query = Query {
        geometry: ApproachGeometry {
            target_point: [0.0, -500.0, 29.0],
            own_point: [0.0, 200.0, 10.0],
            intersection: [0.0; 3],
        },
        ..Query::default()
    };
    assert_eq!(
        state.process(facts(), &query).unwrap().result,
        MovementResult::Arrived
    );
    let query = Query {
        geometry: ApproachGeometry {
            target_point: [0.0, -500.0, 30.0],
            own_point: [0.0, 200.0, 10.0],
            intersection: [0.0; 3],
        },
        ..Query::default()
    };
    state.start(id(0), request, -20.0).unwrap();
    assert_eq!(
        state.process(facts(), &query).unwrap().result,
        MovementResult::Moving
    ); // gap==20, strict<.
    assert_eq!(query.requests.borrow()[0].exclude_target, Some(id(1)));
}

#[test]
fn ranged_approach_uses_nearest_target_point_and_keeps_area_unchanged() {
    let mut state = MovementState::default();
    let attack = AttackApproach {
        stop_range: 101.0,
        class: 1,
        reach: 0.1,
        angle: 1.0,
        weapon_extent: true,
    };
    let request = MovementRequest::Attack {
        target: id(1),
        mode: -1,
        magnitude: 1.0,
        flags: 0,
        attack,
    };
    assert_eq!(state.start(id(0), request, 20.0).unwrap(), None);
    assert_eq!(
        state.process(facts(), &Query::default()).unwrap().result,
        MovementResult::Arrived
    );
    let attack = AttackApproach {
        stop_range: 0.0,
        ..attack
    };
    state
        .start(
            id(0),
            MovementRequest::Attack {
                target: id(1),
                mode: -1,
                magnitude: 1.0,
                flags: 0,
                attack,
            },
            20.0,
        )
        .unwrap();
    let query = Query {
        special: true,
        ..Query::default()
    };
    assert_eq!(
        state.process(facts(), &query).unwrap().result,
        MovementResult::Arrived
    );
}

#[test]
fn fly_defaults_and_height_adjustment_match_native_coordinate_sign() {
    let mut state = MovementState::new(MovementKind::Flying);
    let query = Query::default();
    assert_eq!(state.avert_distance, 350.0);
    assert_eq!(state.flying_height, 200.0);
    let frame = state.process(facts(), &query).unwrap();
    assert_eq!(frame.position_delta, [0.0, -10.0, 0.0]);
    let frame = state
        .process(
            MovementFacts {
                position: [0.0, -198.0, 0.0],
                ..facts()
            },
            &query,
        )
        .unwrap();
    assert_eq!(frame.position_delta, [0.0, -2.0, 0.0]);
    state.height_mode = 2;
    assert_eq!(
        state.process(facts(), &query).unwrap().set_position,
        Some([0.0, -200.0, 0.0])
    );
    assert_eq!(
        state
            .process(
                MovementFacts {
                    public_status: 10,
                    ..facts()
                },
                &query
            )
            .unwrap()
            .set_position,
        None
    );
    assert_eq!(
        state
            .process(
                MovementFacts {
                    holding_target: true,
                    ..facts()
                },
                &query
            )
            .unwrap()
            .set_position,
        None
    );
}

#[test]
fn run_motion_rate_uses_floor_hero_bonus_and_available_ailment_variant() {
    let motion = movement_motion([0.1, 0.0, 0.0], 4, [3, 3, 0, 0], true, 0).unwrap();
    assert_eq!(motion.variant, 1);
    assert!((motion.rate - 0.84).abs() < 1e-6);
    let motion = movement_motion([0.0, 0.0, 1.0], 2, [3, 3, 0, 0], true, 10).unwrap();
    assert_eq!(motion.variant, 0);
    assert_eq!(motion.rate, 1.1);
    assert_eq!(movement_motion([0.0; 3], 0, [3; 4], true, 0), None);
    assert_eq!(
        movement_motion([0.0, 0.0, 1.0], 0, [3; 4], false, 100)
            .unwrap()
            .rate,
        1.5
    );
}

#[test]
fn native_walkability_early_exits_and_line_attributes() {
    let collision = Some(WalkCollision {
        flags: 4,
        radius: 8.0,
    });
    let mut line = LandscapeLine {
        start: [-20.0, 0.0],
        end: [20.0, 0.0],
        attribute: None,
    };
    assert!(
        can_walk_2d(
            [0.0; 3],
            None,
            WalkFloorFacts {
                bad_height: true,
                flags: 0x80
            },
            &[line]
        )
        .unwrap()
    );
    assert!(
        !can_walk_2d(
            [0.0; 3],
            collision,
            WalkFloorFacts {
                bad_height: true,
                flags: 0
            },
            &[]
        )
        .unwrap()
    );
    assert!(
        can_walk_2d(
            [0.0; 3],
            Some(WalkCollision {
                flags: 0,
                radius: 8.0
            }),
            WalkFloorFacts {
                bad_height: false,
                flags: 0x80
            },
            &[line]
        )
        .unwrap()
    );
    assert!(!can_walk_2d([0.0; 3], collision, WalkFloorFacts::default(), &[line]).unwrap());
    line.attribute = Some([0, 0x80]);
    assert!(can_walk_2d([0.0; 3], collision, WalkFloorFacts::default(), &[line]).unwrap());
    line.attribute = Some([1, 0]);
    assert!(can_walk_2d([0.0; 3], collision, WalkFloorFacts::default(), &[line]).unwrap());
}

#[test]
fn walkability_capsule_has_inclusive_line_and_strict_endpoints() {
    let collision = Some(WalkCollision {
        flags: 4,
        radius: 8.0,
    });
    let line = LandscapeLine {
        start: [0.0, 0.0],
        end: [20.0, 0.0],
        attribute: None,
    };
    assert!(
        !can_walk_2d(
            [10.0, 0.0, 10.0],
            collision,
            WalkFloorFacts::default(),
            &[line]
        )
        .unwrap()
    );
    assert!(
        can_walk_2d(
            [-10.0, 0.0, 0.0],
            collision,
            WalkFloorFacts::default(),
            &[line]
        )
        .unwrap()
    );
    assert!(
        !can_walk_2d(
            [-9.0, 0.0, 0.0],
            collision,
            WalkFloorFacts::default(),
            &[line]
        )
        .unwrap()
    );
}

#[test]
fn invalid_snapshots_return_errors_and_clone_captures_request_and_settings() {
    let mut state = MovementState::default();
    state.start(id(0), character_request(), 0.0).unwrap();
    assert!(
        state
            .process(
                MovementFacts {
                    sync: f32::NAN,
                    ..facts()
                },
                &Query::default()
            )
            .is_err()
    );
    assert!(state.set_flying_height(200.0, f32::INFINITY).is_err());
    let copy = state.clone();
    assert_eq!(state, copy);
    let digest = |s: &MovementState| {
        let mut values = Vec::new();
        s.fold_digest(&mut |v| values.push(v));
        values
    };
    assert_eq!(digest(&state), digest(&copy));
    state.stop();
    assert_ne!(digest(&state), digest(&copy));
}

fn boundary(z: f32) -> LandscapeLine {
    LandscapeLine {
        start: [20.0, z],
        end: [-20.0, z],
        attribute: None,
    }
}
fn steer_query(flags: u32) -> SteeringQuery {
    SteeringQuery {
        owner: id(0),
        position: [0.0; 3],
        destination: [0.0, 0.0, 100.0],
        flags,
        look_ahead: 50.0,
        magnitude: 1.0,
        exclude_target: None,
    }
}
fn obstacle() -> SteeringCharacter {
    SteeringCharacter {
        actor: id(1),
        position: [5.0, 10000.0, 20.0],
        radius: 10.0,
        team: 1,
        effect: false,
        sucking: false,
    }
}

#[test]
fn cross_query_counts_all_edges_selects_nearest_and_keeps_first_tie() {
    let first = boundary(10.0);
    let second = LandscapeLine {
        start: [40.0, 10.0],
        end: [-40.0, 10.0],
        attribute: None,
    };
    let cross = find_cross_line_2d(
        [0.0, 2.0, 0.0],
        [0.0, 12.0, 100.0],
        &[boundary(20.0), first, second],
    )
    .unwrap()
    .unwrap();
    assert_eq!(cross.count, 3);
    assert_eq!(cross.line, first);
    assert!((cross.point[1] - 3.0).abs() < 1e-6);
    assert!((cross.point[2] - 10.0).abs() < 1e-6);
    assert!(
        find_cross_line_2d([0.0; 3], [0.0; 3], &[first])
            .unwrap()
            .is_none()
    );
}

#[test]
fn cross_accepts_endpoint_contacts_but_skips_collinear_and_flagged_lines() {
    let mut excluded = boundary(20.0);
    excluded.attribute = Some([0, 0x80]);
    let collinear = LandscapeLine {
        start: [0.0, 0.0],
        end: [0.0, 100.0],
        attribute: None,
    };
    let endpoint = LandscapeLine {
        start: [0.0, 10.0],
        end: [20.0, 10.0],
        attribute: None,
    };
    let cross = find_cross_line_2d(
        [0.0; 3],
        [0.0, 0.0, 100.0],
        &[excluded, collinear, endpoint],
    )
    .unwrap()
    .unwrap();
    assert_eq!(cross.count, 1);
    assert_eq!(cross.line, endpoint);
}

#[test]
fn special_stop_requires_one_crossing_enabled_attribute_and_opposed_normal() {
    let collision = Some(WalkCollision {
        flags: 8,
        radius: 10.0,
    });
    assert!(special_stop_2d([0.0; 3], [0.0, 0.0, 100.0], collision, &[boundary(20.0)]).unwrap());
    assert!(!special_stop_2d([0.0; 3], [0.0, 0.0, 100.0], collision, &[boundary(20.1)]).unwrap());
    assert!(
        !special_stop_2d(
            [0.0; 3],
            [0.0, 0.0, 100.0],
            collision,
            &[boundary(10.0), boundary(20.0)]
        )
        .unwrap()
    );
    assert!(
        !special_stop_2d(
            [0.0; 3],
            [0.0, 0.0, 100.0],
            Some(WalkCollision {
                flags: 0,
                radius: 10.0
            }),
            &[boundary(10.0)]
        )
        .unwrap()
    );
    let mut reversed = boundary(10.0);
    std::mem::swap(&mut reversed.start, &mut reversed.end);
    assert!(!special_stop_2d([0.0; 3], [0.0, 0.0, 100.0], collision, &[reversed]).unwrap());
    assert!(!special_stop_2d([0.0; 3], [0.0, 0.0, 100.0], collision, &[boundary(0.0)]).unwrap());
}

#[test]
fn character_steering_uses_strict_horizontal_distance_and_source_exclusions() {
    let query = steer_query(1);
    let detour = obstacle_direction(query, [0.0, 0.0, 1.0], 10.0, 0, &[obstacle()], &[]).unwrap();
    assert_eq!(detour.detour_count, 1);
    assert!(detour.direction[0] < -0.99);
    let at_limit = SteeringCharacter {
        position: [0.0, 5000.0, 50.0],
        ..obstacle()
    };
    assert_eq!(
        obstacle_direction(query, [0.0, 0.0, 1.0], 10.0, 0, &[at_limit], &[])
            .unwrap()
            .detour_count,
        0
    );
    for excluded in [
        SteeringCharacter {
            effect: true,
            ..obstacle()
        },
        SteeringCharacter {
            sucking: true,
            ..obstacle()
        },
        SteeringCharacter {
            actor: id(0),
            ..obstacle()
        },
    ] {
        assert_eq!(
            obstacle_direction(query, [0.0, 0.0, 1.0], 10.0, 0, &[excluded], &[])
                .unwrap()
                .detour_count,
            0
        );
    }
    assert_eq!(
        obstacle_direction(
            SteeringQuery {
                exclude_target: Some(id(1)),
                ..query
            },
            [0.0, 0.0, 1.0],
            10.0,
            0,
            &[obstacle()],
            &[]
        )
        .unwrap()
        .detour_count,
        0
    );
    let friendly = SteeringCharacter {
        team: 0,
        ..obstacle()
    };
    assert_eq!(
        obstacle_direction(steer_query(9), [0.0, 0.0, 1.0], 10.0, 0, &[friendly], &[])
            .unwrap()
            .detour_count,
        0
    );
}

#[test]
fn landscape_steering_needs_two_crossings_and_uses_line_tangent_and_normal() {
    let query = steer_query(2);
    assert_eq!(
        obstacle_direction(query, [0.0, 0.0, 1.0], 10.0, 0, &[], &[boundary(10.0)])
            .unwrap()
            .detour_count,
        0
    );
    let detour = obstacle_direction(
        query,
        [0.0, 0.0, 1.0],
        10.0,
        0,
        &[],
        &[boundary(10.0), boundary(20.0)],
    )
    .unwrap();
    assert_eq!(detour.detour_count, 2);
    assert!(detour.direction[2] < -0.99);
    let along = obstacle_direction(
        query,
        [1.0, 0.0, 0.0],
        10.0,
        0,
        &[],
        &[boundary(10.0), boundary(20.0)],
    )
    .unwrap();
    assert!(along.direction[0] > 0.9);
}

#[test]
fn directly_ahead_obstacle_does_not_invent_a_side_or_raise_host_nan() {
    let direct = SteeringCharacter {
        position: [0.0, 0.0, 20.0],
        ..obstacle()
    };
    let steering =
        obstacle_direction(steer_query(1), [0.0, 0.0, 1.0], 10.0, 0, &[direct], &[]).unwrap();
    assert_eq!(steering.detour_count, 1);
    assert_eq!(steering.direction, [0.0; 3]);
}

#[test]
fn character_detour_retains_native_third_lane_during_partial_turn() {
    let character = SteeringCharacter {
        position: [6.0, 0.0, 36.0],
        ..obstacle()
    };
    let steering =
        obstacle_direction(steer_query(1), [0.0, 0.0, 1.0], 10.0, 0, &[character], &[]).unwrap();
    // USA3AB01C makes the side vector[-1,0,1]. Normalize3 gives
    // [-1/sqrt(2),0,1/sqrt(2)], then the native weight is
    // 2-2*sqrt(6^2+36^2)/50. Final world normalization uses only the X/Z
    // endpoint because the character branch explicitly restores W=1.
    let expected = [-0.638_915_24, 0.0, 0.769_277_1];
    for (actual, expected) in steering.direction.into_iter().zip(expected) {
        assert!((actual - expected).abs() < 2e-6);
    }
    assert_eq!(steering.detour_count, 1);
}

#[test]
fn character_wall_probe_keeps_normalized_homogeneous_lane() {
    let wall = LandscapeLine {
        start: [-80.0, -5.0],
        end: [-80.0, 5.0],
        attribute: None,
    };
    let steering = obstacle_direction(
        steer_query(1),
        [0.0, 0.0, 1.0],
        10.0,
        0,
        &[obstacle()],
        &[wall],
    )
    .unwrap();
    // Full detour weight:3AB278..B288 probes100/sqrt(2) in X. The
    // wall at-80 is beyond that probe; a premature unit2 probes-100 and
    // incorrectly rejects the native left turn in favor of straight ahead.
    assert_eq!(steering.detour_count, 1);
    assert!((steering.direction[0] + 1.0).abs() < 1e-6);
    assert_eq!(steering.direction[1..], [0.0, 0.0]);
}

#[test]
fn crowded_fallback_cannot_reintroduce_an_actor_outside_initial_search() {
    let query = SteeringQuery {
        destination: [0.0, 0.0, 20.0],
        ..steer_query(1)
    };
    let first = SteeringCharacter {
        position: [5.0, 0.0, 15.0],
        ..obstacle()
    };
    let second = SteeringCharacter {
        actor: id(2),
        position: [5.0, 0.0, 16.0],
        ..obstacle()
    };
    let outside = SteeringCharacter {
        actor: id(3),
        position: [-50.0, 0.0, 0.0],
        ..obstacle()
    };
    let baseline =
        obstacle_direction(query, [0.0, 0.0, 1.0], 10.0, 0, &[first, second], &[]).unwrap();
    let with_outside = obstacle_direction(
        query,
        [0.0, 0.0, 1.0],
        10.0,
        0,
        &[first, second, outside],
        &[],
    )
    .unwrap();
    // 3AAD84 admitted only actors within20;3AB448 can only reduce that
    // set. It must not add the actor50 units away and restore forward motion.
    assert_eq!(baseline, with_outside);
    assert_eq!(with_outside.detour_count, 1);
    assert!(with_outside.direction[0] < -0.99);
}

#[test]
fn crowded_fallback_uses_the_native_homogeneous_probe_plane() {
    let query = SteeringQuery {
        position: [50.0, 0.0, 50.0],
        destination: [50.0, 0.0, 150.0],
        ..steer_query(1)
    };
    let first = SteeringCharacter {
        position: [55.0, 0.0, 65.0],
        ..obstacle()
    };
    let second = SteeringCharacter {
        actor: id(2),
        position: [55.0, 0.0, 66.0],
        ..obstacle()
    };
    let in_detour = SteeringCharacter {
        actor: id(3),
        position: [35.0, 0.0, 15.0],
        ..obstacle()
    };
    let steering = obstacle_direction(
        query,
        [0.0, 0.0, 1.0],
        10.0,
        0,
        &[first, second, in_detour],
        &[],
    )
    .unwrap();
    // 3AB3B0 crosses [50,50,1] with the retained homogeneous probe.
    // Its normalized plane is [50,-51,50]/sqrt(5101). The third
    // actor is 1035/sqrt(5101) < 20 from that plane, so the native
    // crowd check restores model-forward motion. A plain XZ side
    // test places this actor 35 away and incorrectly keeps the left turn.
    assert_eq!(steering.detour_count, 1);
    assert_eq!(steering.direction, [0.0, 0.0, 1.0]);
}

#[test]
fn landscape_detour_w_survives_unchanged_character_pass_and_final_norm() {
    let query = SteeringQuery {
        destination: [0.0, 0.0, 10.0],
        look_ahead: 5.0,
        ..steer_query(3)
    };
    let steering = obstacle_direction(
        query,
        [0.0, 0.0, 1.0],
        0.0,
        0,
        &[],
        &[boundary(1.0), boundary(2.0)],
    )
    .unwrap();
    // Accepted landscape detour3ABE6C emits[0,0,-10,0]; the empty
    // character pass copies it.3AC480..C4A0 therefore includes(-1)^2
    // when normalizing its difference from the origin[0,0,0,1].
    assert_eq!(steering.detour_count, 2);
    assert!((steering.direction[2] + 10.0 / 101.0f32.sqrt()).abs() < 1e-6);
    assert_eq!(steering.direction[..2], [0.0, 0.0]);
}

#[test]
fn attack_approach_rejects_dead_targets_before_geometry_but_character_move_does_not() {
    // Near/Far variants of both native movement plugins test IsLive first.
    // Ordinary MoveToChara instead tests whether its transmitter is attached.
    for kind in [MovementKind::Ground, MovementKind::Flying] {
        let query = Query {
            target: Some(MovementTarget {
                live: false,
                ..Query::default().target.unwrap()
            }),
            geometry: ApproachGeometry {
                target_point: [f32::NAN; 3],
                own_point: [f32::NAN; 3],
                intersection: [f32::NAN; 3],
            },
            ..Query::default()
        };
        let mut state = MovementState::new(kind);
        for class in [0, 1] {
            state
                .start(
                    id(0),
                    MovementRequest::Attack {
                        target: id(1),
                        mode: -1,
                        magnitude: 1.0,
                        flags: 0,
                        attack: AttackApproach {
                            stop_range: 20.0,
                            class,
                            reach: 50.0,
                            angle: 0.0,
                            weapon_extent: false,
                        },
                    },
                    0.0,
                )
                .unwrap();
            let frame = state.process(facts(), &query).unwrap();
            assert_eq!(frame.result, MovementResult::TargetLost);
            assert!(!state.is_moving());
            assert!(frame.desired_move.is_none());
            assert!(query.requests.borrow().is_empty());
        }
        // The same retained dead actor remains a valid MoveToChara target.
        state.start(id(0), character_request(), 0.0).unwrap();
        let frame = state.process(facts(), &query).unwrap();
        assert_eq!(frame.result, MovementResult::Moving);
        assert_eq!(query.requests.borrow().len(), 1);
    }
}
