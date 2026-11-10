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
fn native_walkability_early_exits_and_line_attributes() {
    let collision = Some(WalkCollision {
        flags: 4,
        radius: 8.0,
    });
    let mut line = LandscapeLine {
        start: [-20.0, 0.0],
        end: [20.0, 0.0],
        w: [1.0, 1.0],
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

fn boundary(z: f32) -> LandscapeLine {
    LandscapeLine {
        start: [20.0, z],
        end: [-20.0, z],
        w: [1.0, 1.0],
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
        w: [1.0, 1.0],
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

#[test]
fn move_to_direction_turns_with_libm_and_adds_on_vu0() {
    // State_Run_MoveToDirection 3A89E4..3A8B44: sinf/cosf 1214D0/1212F8 of
    // +0x50 turn (0, 0, 1, 0), `vmulx` by +0x78, `vadd` the own position.
    let query = Query::default();
    let mut state = MovementState::default();
    state.set_avert_distance(50.0).unwrap();
    state
        .start(
            id(0),
            MovementRequest::Direction {
                mode: -1,
                magnitude: 1.0,
                yaw: 1.0,
                flags: 0,
            },
            0.0,
        )
        .unwrap();
    let mut own = facts();
    own.position = [3.0, 7.0, -2.0];
    state.process(own, &query).unwrap();
    let destination = query.requests.borrow()[0].destination;
    let (sine, cosine) = (crate::libm_trig::sinf(1.0), crate::libm_trig::cosf(1.0));
    assert_eq!(sine.to_bits(), 0x3F57_6AA5);
    assert_eq!(
        destination[0].to_bits(),
        crate::vu0::add(crate::vu0::mul(sine, 50.0), 3.0).to_bits()
    );
    assert_eq!(destination[1], 7.0);
    assert_eq!(
        destination[2].to_bits(),
        crate::vu0::add(crate::vu0::mul(cosine, 50.0), -2.0).to_bits()
    );
}

/// SetMove 392E50..392E70: a non-zero bonus is div.s(cvt.s.w(bonus + 100),
/// 100) then mul.s; the hero's zero bonus becomes 20 (392E40..392E48).
#[test]
fn movement_motion_scales_the_rate_like_set_move() {
    let direction = [3.0, 0.0, 4.0];
    let magnitude = ee::sqrt(ee::add(ee::mul(4.0, 4.0), ee::mul(3.0, 3.0)));
    let hero = movement_motion(direction, 0, [3; 4], true, 0).unwrap();
    assert_eq!(
        hero.rate.to_bits(),
        ee::mul(magnitude, ee::div(ee::cvt_s_w(120), 100.0)).to_bits()
    );
    let capped = movement_motion(direction, 0, [3; 4], false, 80).unwrap();
    assert_eq!(
        capped.rate.to_bits(),
        ee::mul(magnitude, ee::div(ee::cvt_s_w(150), 100.0)).to_bits()
    );
    let plain = movement_motion(direction, 0, [3; 4], false, 0).unwrap();
    assert_eq!(plain.rate.to_bits(), magnitude.to_bits());
}

/// NotObstacleDirection 3AC0A0..3AC304: conj(q) * (0, 0, w, 0) * q on VU0.
#[test]
fn model_forward_turns_the_position_w_axis_by_the_handler_quaternion() {
    // The identity keeps (0, 0, w).
    assert_eq!(model_forward([0.0, 0.0, 0.0, 1.0], 1.0), [0.0, 0.0, 1.0]);
    assert_eq!(model_forward([0.0, 0.0, 0.0, 1.0], 2.0), [0.0, 0.0, 2.0]);
    // A half turn about Y (q = (0, 1, 0, 0)) reverses it.
    let turned = model_forward([0.0, 1.0, 0.0, 0.0], 1.0);
    assert_eq!(turned[2], -1.0);
    assert_eq!(turned[0], 0.0);
}
