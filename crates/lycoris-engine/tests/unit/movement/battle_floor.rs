use super::*;

struct Terrain {
    casts: Vec<[f32; 3]>,
    height: f32,
    tag: u32,
    enabled: bool,
}
impl Default for Terrain {
    fn default() -> Self {
        Self {
            casts: Vec::new(),
            height: 0.0,
            tag: 3,
            enabled: true,
        }
    }
}
impl BattleGroundQuery for Terrain {
    fn battle_height(&mut self, point: [f32; 3]) -> io::Result<BattleHeight> {
        self.casts.push(point);
        let mut payload = std::array::from_fn(|word| 0x1234_0000 | word as u32);
        payload[0] = self.tag;
        Ok(BattleHeight {
            height: self.height,
            accepted: self.enabled && point[1] <= self.height,
            payload,
        })
    }
}
fn body(slot: usize, position: [f32; 3]) -> BattleBody {
    BattleBody {
        slot,
        position,
        radius: 2.0,
        eligible: true,
        team: None,
        teammate_collision_disabled: false,
    }
}
fn input(position: [f32; 3], differ: [f32; 3]) -> FloorInput {
    FloorInput {
        sync_count: 1.0,
        world_position: position,
        differ,
        yaw: 0.0,
    }
}
fn follow(attribute: u32) -> FloorFollow {
    FloorFollow {
        attribute,
        landscape_follow: true,
        ..FloorFollow::default()
    }
}

#[test]
fn battle_probe_finds_floor_above_the_current_root() -> io::Result<()> {
    let mut terrain = Terrain::default();
    let mut follow = follow(2);
    // Actual GPU08 Ant motion16/counter39 root, before this missing owner was
    // implemented. Source2A7DC0 supplies the law; capture supplies only input.
    let request = input([364.85913, 30.622437, 228.53835], [0.0, 10.0, 0.0]);
    let result = character_run_battle(
        &mut follow,
        &request,
        body(0, request.world_position),
        &[],
        false,
        false,
        &[],
        &mut terrain,
    )?;
    assert_eq!(
        terrain.casts,
        [[
            request.world_position[0],
            request.world_position[1] + 10.0 - 200.0,
            request.world_position[2]
        ]]
    );
    assert_eq!(
        result.world_position,
        [request.world_position[0], 0.0, request.world_position[2]]
    );
    assert_eq!(follow.last_height, 0.0);
    assert_eq!(follow.battle.accepted.payload[11], 0x1234_000b);
    Ok(())
}

#[test]
fn raw_height_limit_does_not_divide_by_sync() -> io::Result<()> {
    let mut terrain = Terrain::default();
    let mut follow = follow(2);
    let mut request = input([0.0, -50.0, 0.0], [0.0; 3]);
    request.sync_count = 0.25;
    let result = character_run_battle(
        &mut follow,
        &request,
        body(0, request.world_position),
        &[],
        false,
        false,
        &[],
        &mut terrain,
    )?;
    assert_eq!(
        result.world_position[1], 0.0,
        "native50<100, not50/sync<100"
    );
    Ok(())
}

#[test]
fn airborne_actor_publishes_terrain_without_snapping_or_consuming_motion() -> io::Result<()> {
    let mut terrain = Terrain::default();
    let mut follow = follow(0);
    follow.unlimited_once = true;
    let request = input([0.0, -54.6975, 0.0], [1.0, -10.0, 2.0]);
    let result = character_run_battle(
        &mut follow,
        &request,
        body(0, request.world_position),
        &[],
        false,
        false,
        &[],
        &mut terrain,
    )?;
    assert_eq!(result.world_position, [1.0, -64.697495, 2.0]);
    assert_eq!(follow.last_height, 0.0);
    assert!(
        !follow.unlimited_once,
        "CalcTouchGroundRange clears the one-shot even when attr2 is off"
    );
    assert!(result.hit);
    Ok(())
}

#[test]
fn strict_climb_boundary_and_missed_height_preserve_y_and_the_one_shot() -> io::Result<()> {
    let mut terrain = Terrain::default();
    let mut follow = follow(2);
    let request = input([0.0, -100.0, 0.0], [0.0; 3]);
    let at_limit = character_run_battle(
        &mut follow,
        &request,
        body(0, request.world_position),
        &[],
        false,
        false,
        &[],
        &mut terrain,
    )?;
    assert_eq!(at_limit.world_position[1], -100.0);
    follow.unlimited_once = true;
    terrain.enabled = false;
    let missed = character_run_battle(
        &mut follow,
        &request,
        body(0, request.world_position),
        &[],
        false,
        false,
        &[],
        &mut terrain,
    )?;
    assert_eq!(missed.world_position[1], -100.0);
    assert!(follow.unlimited_once);
    assert_eq!(follow.last_height, FOLLOW_OFF_HEIGHT);
    assert_eq!(follow.battle.payload, [0; 12]);
    Ok(())
}

#[test]
fn contact_uses_live_xz_circles_without_vertical_overlap() -> io::Result<()> {
    let mut terrain = Terrain::default();
    let mut follow = FloorFollow::default();
    let request = input([0.0, -1000.0, 0.0], [1.0, -10.0, 0.0]);
    let other = body(1, [3.0, 1000.0, 0.0]);
    let result = character_run_battle(
        &mut follow,
        &request,
        body(0, request.world_position),
        &[other],
        false,
        false,
        &[],
        &mut terrain,
    )?;
    assert_eq!(result.differ, [0.0, -10.0, 0.0]);
    assert!(follow.battle.contact);
    assert!(terrain.casts.is_empty());
    Ok(())
}

#[test]
fn slip_contact_pushes_with_one_unit_margin_and_ignores_ineligible_rows() -> io::Result<()> {
    let mut terrain = Terrain::default();
    let mut follow = FloorFollow {
        attribute: 0x100,
        ..FloorFollow::default()
    };
    let request = input([0.0; 3], [1.0, 0.0, 0.0]);
    let other = body(1, [3.0, 0.0, 0.0]);
    let result = character_run_battle(
        &mut follow,
        &request,
        body(0, request.world_position),
        &[other],
        false,
        false,
        &[],
        &mut terrain,
    )?;
    assert_eq!(result.world_position, [-2.0, 0.0, 0.0]);
    let mut excluded = other;
    excluded.eligible = false;
    let result = character_run_battle(
        &mut follow,
        &request,
        body(0, request.world_position),
        &[excluded],
        false,
        false,
        &[],
        &mut terrain,
    )?;
    assert_eq!(result.differ, request.differ);
    assert!(!follow.battle.contact);
    Ok(())
}

#[test]
fn near_stationary_no_hit_back_reports_contact_without_push() -> io::Result<()> {
    let mut terrain = Terrain::default();
    let mut follow = FloorFollow {
        attribute: 0x100,
        ..FloorFollow::default()
    };
    follow.battle.no_hit_back = true;
    let request = input([0.0; 3], [0.01, 0.0, 0.0]);
    let result = character_run_battle(
        &mut follow,
        &request,
        body(0, request.world_position),
        &[body(1, [3.0, 0.0, 0.0])],
        false,
        false,
        &[],
        &mut terrain,
    )?;
    assert_eq!(result.differ, request.differ);
    assert!(follow.battle.contact);
    Ok(())
}

#[test]
fn same_team_collision_bypass_does_not_bypass_team_f_or_opponents() {
    let mut me = body(0, [0.0; 3]);
    me.team = Some(2);
    me.teammate_collision_disabled = true;
    let mut other = body(1, [1.0, 0.0, 0.0]);
    other.team = Some(2);
    assert_eq!(contacts(me, [0.0; 3], &[other]), None);
    other.team = Some(3);
    assert_eq!(contacts(me, [0.0; 3], &[other]), Some(1));
    other.team = Some(0xf);
    me.team = Some(0xf);
    assert_eq!(contacts(me, [0.0; 3], &[other]), Some(1));
}

fn wall() -> LandscapeLine {
    LandscapeLine {
        start: [0.0, -10.0],
        end: [0.0, 10.0],
        attribute: Some([0; 2]),
    }
}

#[test]
fn no_slip_reverts_xz_but_preserves_airborne_y_and_marks_boundary() -> io::Result<()> {
    let mut terrain = Terrain::default();
    let mut follow = follow(4);
    let request = input([-4.0, -20.0, 0.0], [4.0, -10.0, 1.0]);
    let result = character_run_battle(
        &mut follow,
        &request,
        body(0, request.world_position),
        &[],
        false,
        false,
        &[wall()],
        &mut terrain,
    )?;
    assert_eq!(result.world_position, [-4.0, -30.0, 0.0]);
    assert!(follow.battle.boundary_corrected);
    assert_eq!(terrain.casts, [[-4.0, -220.0, 0.0]]);
    Ok(())
}

#[test]
fn slip_boundary_projects_to_radius_plus_one_and_retains_safe_snapshot() -> io::Result<()> {
    let mut terrain = Terrain::default();
    let mut follow = follow(0x106);
    let request = input([-4.0, 0.0, 0.0], [3.0, 0.0, 1.0]);
    let result = character_run_battle(
        &mut follow,
        &request,
        body(0, request.world_position),
        &[],
        false,
        false,
        &[wall()],
        &mut terrain,
    )?;
    assert_eq!(result.world_position, [-3.0, 0.0, 1.0]);
    assert!(follow.battle.boundary_corrected);
    assert_eq!(follow.battle.accepted.position, result.world_position);
    assert_eq!(follow.battle.walkable, follow.battle.accepted);
    Ok(())
}

#[test]
fn boundary_failure_recovers_full_prior_snapshot_and_survives_clone_restore() -> io::Result<()> {
    let mut terrain = Terrain::default();
    let mut follow = follow(6);
    let first = input([-4.0, 0.0, 0.0], [0.0; 3]);
    character_run_battle(
        &mut follow,
        &first,
        body(0, first.world_position),
        &[],
        false,
        false,
        &[wall()],
        &mut terrain,
    )?;
    let mut restored = follow;
    let request = input([-0.25, 9.0, 0.0], [1.0, 2.0, 0.0]);
    terrain.enabled = false;
    let result = character_run_battle(
        &mut follow,
        &request,
        body(0, request.world_position),
        &[],
        false,
        false,
        &[wall()],
        &mut terrain,
    )?;
    let replay = character_run_battle(
        &mut restored,
        &request,
        body(0, request.world_position),
        &[],
        false,
        false,
        &[wall()],
        &mut terrain,
    )?;
    assert_eq!(result.world_position, [-4.0, 0.0, 0.0]);
    assert_eq!(result, replay);
    assert_eq!(follow, restored);
    assert_eq!(follow.battle.payload[11], 0x1234_000b);
    assert!(follow.battle.boundary_corrected);
    Ok(())
}

#[test]
fn parent_attachment_bypasses_boundaries_and_rejected_walkability_only() -> io::Result<()> {
    let mut terrain = Terrain {
        tag: 0x80,
        ..Terrain::default()
    };
    let mut follow = follow(6);
    let request = input([-4.0, 0.0, 0.0], [6.0, 0.0, 0.0]);
    let result = character_run_battle(
        &mut follow,
        &request,
        body(0, request.world_position),
        &[],
        true,
        false,
        &[wall()],
        &mut terrain,
    )?;
    assert_eq!(result.world_position, [2.0, 0.0, 0.0]);
    assert_eq!(follow.battle.accepted.position, result.world_position);
    assert_eq!(follow.battle.walkable, FloorSnapshot::default());
    Ok(())
}

/// Real USA arena241 RLF2 and recorded Ant481 root. This is opt-in, and an
/// explicitly selected test fails when the source is missing or not USA.
#[test]
#[ignore = "requires LYCORIS_GAME_PATH pointing to the original USA ISO"]
fn usa_arena241_recorded_ant_probe_and_airborne_handling() -> io::Result<()> {
    use lycoris_assets::{
        landscape::{self, BackgroundQuery, GroupState},
        map_archive::PreparedMapArchive,
    };
    use lycoris_formats::{rlf, source::open_source};
    let path = std::env::var_os("LYCORIS_GAME_PATH").ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "LYCORIS_GAME_PATH is required for original USA terrain",
        )
    })?;
    let source = open_source(std::path::Path::new(&path), 64 * 1024 * 1024)?;
    assert!(
        source
            .boot_names()
            .iter()
            .any(|name| name.starts_with("SLUS_212.62")),
        "terrain fixture must be original USA Radiata"
    );
    let archive = PreparedMapArchive::load(source.as_ref(), 241, 64 * 1024 * 1024)?
        .ok_or_else(|| io::Error::other("USA arena241 absent"))?;
    let bytes = archive
        .decode_attachment(5, 32 * 1024 * 1024)?
        .ok_or_else(|| io::Error::other("USA arena241 RLF attachment absent"))?;
    let terrain = rlf::parse(&bytes, 255, 1_000_000)?;
    struct SourceTerrain<'a, 'data> {
        terrain: &'a rlf::Landscape<'data>,
        states: Vec<GroupState>,
        casts: Vec<[f32; 3]>,
    }
    impl BattleGroundQuery for SourceTerrain<'_, '_> {
        fn battle_height(&mut self, point: [f32; 3]) -> io::Result<BattleHeight> {
            self.casts.push(point);
            let result = landscape::query_background(
                Some(self.terrain),
                &mut self.states,
                BackgroundQuery {
                    point,
                    top_parent_y: None,
                    enabled: true,
                    max_triangles_per_group: 1_000_000,
                },
                |_, _| Ok(()),
            )?;
            let selection = result
                .cache_update
                .ok_or_else(|| io::Error::other("original terrain did not publish selection"))?;
            let mut payload = [0; 12];
            payload[..3].copy_from_slice(&[
                selection.normal_payload,
                selection.event_payload,
                selection.camera_payload,
            ]);
            payload[4] = selection.hit_flags;
            for (word, value) in payload[8..].iter_mut().zip(selection.auxiliary_vertex) {
                *word = value.to_bits();
            }
            Ok(BattleHeight {
                height: result.height,
                accepted: selection.hit_flags & 1 != 0,
                payload,
            })
        }
    }
    let states = terrain
        .groups
        .iter()
        .map(GroupState::from_authored)
        .collect::<io::Result<Vec<_>>>()?;
    let mut query = SourceTerrain {
        terrain: &terrain,
        states,
        casts: Vec::new(),
    };
    let position = [364.85913, 30.622437, 228.53835];
    let request = input(position, [0.0; 3]);
    let direct = query.battle_height(position)?;
    assert!(
        direct.accepted,
        "native normal query accepts this surface within its250-unit lookbehind"
    );
    assert_eq!(direct.height, 0.0, "actual arena241 source terrain");
    let mut grounded = follow(2);
    let fixed = character_run_battle(
        &mut grounded,
        &request,
        body(0, position),
        &[],
        false,
        false,
        &[],
        &mut query,
    )?;
    assert!(fixed.hit);
    assert_eq!(fixed.world_position[1], 0.0);
    assert_eq!(grounded.last_height, 0.0);
    assert_eq!(
        query.casts,
        [position, [position[0], position[1] - 200.0, position[2]]]
    );

    // The recorded root itself is within native GetHeight's250 lookbehind;
    // it is not evidence of a Field miss. A deeper root over the very same
    // authored triangle distinguishes the actual Battle2 probe law.
    let deep = [position[0], 300.0, position[2]];
    let ordinary = query.battle_height(deep)?;
    assert!(!ordinary.accepted);
    assert_eq!(ordinary.height, deep[1]);
    let recovered = character_run_battle(
        &mut follow(2),
        &input(deep, [0.0; 3]),
        body(0, deep),
        &[],
        false,
        false,
        &[],
        &mut query,
    )?;
    assert!(recovered.hit);
    assert_eq!(recovered.world_position[1], 0.0);
    let mut airborne = follow(0);
    let airborne_request = input([position[0], -54.6975, position[2]], [0.0, -10.0, 0.0]);
    let airborne_result = character_run_battle(
        &mut airborne,
        &airborne_request,
        body(0, position),
        &[],
        false,
        false,
        &[],
        &mut query,
    )?;
    assert!(airborne_result.hit);
    assert_eq!(airborne_result.world_position[1], -64.697495);
    assert_eq!(airborne.last_height, 0.0);
    Ok(())
}

#[test]
fn no_hit_back_uses_native_xyz_sum_at_strict_stationary_boundary() -> io::Result<()> {
    // USA Battle2 2A0338..2A034C sums Z² + (X² + Y²), then tests strictly
    // below 0x3A83126F. The old XZ-first sum rounds the first case one ULP
    // lower and incorrectly suppresses its contact correction.
    for (dy_bits, should_push) in [(0x3c13_960e, true), (0x3c13_960d, false)] {
        let mut terrain = Terrain::default();
        let mut follow = FloorFollow {
            attribute: 0x100,
            ..FloorFollow::default()
        };
        follow.battle.no_hit_back = true;
        let request = input(
            [0.0; 3],
            [
                f32::from_bits(0x3b77_dc07),
                f32::from_bits(dy_bits),
                f32::from_bits(0x3cf6_6181),
            ],
        );
        let result = character_run_battle(
            &mut follow,
            &request,
            body(0, request.world_position),
            &[body(1, [3.0, 0.0, 0.0])],
            false,
            false,
            &[],
            &mut terrain,
        )?;
        assert!(follow.battle.contact);
        assert_eq!(result.differ[1], request.differ[1]);
        if should_push {
            assert!(result.world_position[0] < -1.0);
        } else {
            assert_eq!(result.differ, request.differ);
        }
    }
    Ok(())
}
