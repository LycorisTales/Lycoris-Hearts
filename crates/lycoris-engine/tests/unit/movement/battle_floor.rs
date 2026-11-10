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

fn wall() -> LandscapeLine {
    LandscapeLine {
        start: [0.0, -10.0],
        end: [0.0, 10.0],
        w: [1.0, 1.0],
        attribute: Some([0; 2]),
    }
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
