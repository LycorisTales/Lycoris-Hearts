//! CHeroDoorHit (step0_00 r_collision.cpp): the member at
//! CChrCollisionManager+0x20 that keeps the hero out of a swinging map door.
//!
//! CharacterRun_Field 2A24F0 calls Run 2A1100 on the walk's first Collision
//! call (manager+0x1D58 set, 2A2520..2A2530), before FirstSetting 2A1B30.
//! Battle2 29FDA0 never calls it. Run edits the hero's pending differ
//! (CCharacter+0x10) with Set/AddCharaDiffer, so the hero's own Collision and
//! Reflect of this walk consume the pushed vector.
use super::{
    EventAssets, World,
    fall_control::{apply_vector, set_differ_transform},
    fall_ground::{atan2f, fmodf},
    map_object_animation,
};
use crate::fall_control::ee;
use std::io;

const HALF_PI: f32 = f32::from_bits(0x3fc9_0fdb);
const PI: f32 = f32::from_bits(0x4049_0fdb);
const TAU: f32 = f32::from_bits(0x40c9_0fdb);
/// 2A1430 and the constructor's 2A4974: the "no position" word.
const MAX: f32 = f32::from_bits(0x7f7f_ffff);
/// 2A1324: a door further than this from the hero is not looked at.
const NEAR: f32 = 250.0;
/// CheckHit 2A17EC: the door's reach from its origin.
const REACH: f32 = 200.0;
/// 2A1578: the ring a hero stepping into the swing is put back on.
const RING: f32 = 201.0;
/// CheckHit 2A1958..2A199C: the swept edge is 74 - min(frame + 20, 90)
/// degrees from the door's rest yaw.
const FRAME_LEAD: f32 = 20.0;
const FRAME_LIMIT: f32 = 90.0;
const EDGE: f32 = 74.0;
const DEGREE: f32 = f32::from_bits(0x3c8e_fa35);
/// 2A16C0, 2A16D0..2A16F4: the push per Run when the hero did not move,
/// inside 192 units, and beyond.
const PUSH_STUCK: f32 = 16.0;
const PUSH_CLOSE: f32 = 8.0;
const PUSH_FAR: f32 = 1.0;
const CLOSE: f32 = 192.0;
/// 2A1250: EVA_DOOR01..EVA_DOOR50.
const DOORS: u8 = 50;

/// One +0x04 object row with its +0xCC yaw.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Door {
    /// The nn of EVA_DOORnn.
    pub number: u8,
    /// CQuaternion::ToEuler's Y of the object's +0x90 when the map was first
    /// seen (2A11FC..2A1234); never refreshed while the map stays.
    pub yaw: f32,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct HeroDoorHit {
    /// +0x00: the map number the rows were collected for; 0 is none.
    pub map: u32,
    /// +0x04/+0xCC rows in name order; +0x19C is the length.
    pub doors: Vec<Door>,
    /// +0x194/+0x198: the hero's X/Z on the last pushed Run.
    pub last: [f32; 2],
}

impl Default for HeroDoorHit {
    /// CChrCollisionManager 2A49AC..2A49B8.
    fn default() -> Self {
        Self {
            map: 0,
            doors: Vec::new(),
            last: [MAX, 0.0],
        }
    }
}

/// SetCharaDiffer 28B3E0 or AddCharaDiffer 28B180, both with flag 1: a
/// vector in world axes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Push {
    Set([f32; 3]),
    Add([f32; 3]),
}

/// What Run 2A13D0..2A176C reads once a door within 250 units plays.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Contact {
    /// The hero handler's +0x90 translation.
    pub hero: [f32; 3],
    /// The door object's +0x90 translation.
    pub door: [f32; 3],
    /// Their distance (2A13A0), kept in f21 for 2A16DC.
    pub distance: f32,
    pub yaw: f32,
    /// GetPlayingAnimationFrame 277C90's frame.
    pub frame: f32,
    /// CCharacter+0x10 through the handler's +0x90 (2A1498..2A14F0).
    pub differ: [f32; 3],
    /// CCharacter+0x14 as stored (2A15F4, 2A169C).
    pub differ_y: f32,
}

/// 2A1190..2A11DC: szDoor 32DFE8 with the two digits patched in.
pub(super) fn door_name(number: u8) -> [u8; 16] {
    let mut name = [0; 16];
    name[..8].copy_from_slice(b"EVA_DOOR");
    name[8] = b'0' + number / 10;
    name[9] = b'0' + number % 10;
    name
}

/// 2A1374..2A13A0 and 2A17C0..2A17F0: VU0 (x*x + y*y) + z*z, then VSQRT.
pub(super) fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    ee::vsqrt(ee::length2([
        ee::sub(a[0], b[0]),
        ee::sub(a[1], b[1]),
        ee::sub(a[2], b[2]),
        0.0,
    ]))
}

/// CheckHit 2A17A0: -1 beyond 200 units of the door, 1 inside the swept
/// sector, -2 beside it.
pub(super) fn check_hit(point: [f32; 3], door: [f32; 3], yaw: f32, frame: f32) -> i32 {
    use ee::{add, eq, le, lt, mul, neg, sub};
    if !le(distance(point, door), REACH) {
        return -1;
    }
    // 2A1808..2A1860: atan2f(dx, dz); a zero dz hands it the stored +0.0.
    let dz = sub(point[2], door[2]);
    let dx = sub(point[0], door[0]);
    let heading = atan2f(dx, if eq(0.0, dz) { 0.0 } else { dz });
    // 2A1868..2A18E4: both angles fmodf'd into [0, 2pi).
    let wrap = |angle: f32| {
        let angle = fmodf(angle, TAU);
        if lt(angle, 0.0) {
            add(angle, TAU)
        } else {
            angle
        }
    };
    let (yaw, heading) = (wrap(yaw), wrap(heading));
    // 2A18E8..2A1950: the signed turn from the yaw to the heading.
    let mut turn = sub(heading, yaw);
    let mut positive = true;
    if lt(turn, 0.0) {
        turn = sub(yaw, heading);
        positive = false;
    }
    if lt(PI, turn) {
        positive = !positive;
        turn = sub(TAU, turn);
    }
    if !positive {
        turn = neg(turn);
    }
    // 2A1958..2A19A8.
    let mut swing = add(frame, FRAME_LEAD);
    if !le(swing, FRAME_LIMIT) {
        swing = FRAME_LIMIT;
    }
    let edge = mul(DEGREE, sub(EDGE, swing));
    // 2A19AC..2A19DC.
    if le(turn, edge) || !lt(turn, HALF_PI) {
        -2
    } else {
        1
    }
}

impl HeroDoorHit {
    /// Run 2A13FC..2A176C for the door GetPlayingAnimationFrame answered.
    pub(super) fn resolve(&mut self, contact: &Contact) -> Option<Push> {
        use ee::{add, eq, lt, mul, neg, rsqrt, sub};
        let Contact {
            hero,
            door,
            yaw,
            frame,
            ..
        } = *contact;
        let now = check_hit(hero, door, yaw, frame);
        if now != 1 {
            // 2A1430..2A143C.
            self.last = [MAX, 0.0];
            // 2A1504..2A1534: the differ's lane plus the hero's (add.s).
            let next: [f32; 3] = std::array::from_fn(|lane| add(contact.differ[lane], hero[lane]));
            // 2A153C..2A1548: only a step that ends inside the sector counts.
            if check_hit(next, door, yaw, frame) != 1 {
                return None;
            }
            if now == -1 {
                // 2A1558..2A15F8: the step ends 201 units from the door on
                // the line to where it would have ended; Y keeps +0x14.
                let dx = sub(next[0], door[0]);
                let dz = sub(next[2], door[2]);
                let scale = mul(rsqrt(1.0, add(mul(dx, dx), mul(dz, dz))), RING);
                return Some(Push::Set([
                    sub(add(door[0], mul(dx, scale)), hero[0]),
                    contact.differ_y,
                    sub(add(door[2], mul(dz, scale)), hero[2]),
                ]));
            }
            // 2A1608: beside the sector now, inside it after the step; pushed
            // like a hit.
        }
        // 2A161C..2A1694: the first pushed Run stores the hero's X/Z. Finding
        // him there again arms the stuck push (+0x198 = MAX) until a Run
        // without a hit; otherwise the X word is cleared for the next store.
        if !eq(MAX, self.last[1]) {
            if eq(MAX, self.last[0]) {
                self.last = [hero[0], hero[2]];
            } else if eq(self.last[0], hero[0]) && eq(self.last[1], hero[2]) {
                self.last[1] = MAX;
            } else {
                self.last[0] = MAX;
            }
        }
        // 2A1698..2A16F4.
        let stuck = eq(MAX, self.last[1]);
        let push = if stuck {
            PUSH_STUCK
        } else if lt(contact.distance, CLOSE) {
            PUSH_CLOSE
        } else {
            PUSH_FAR
        };
        // 2A16F8..2A1738: (0, push) turned by the door's yaw, each lane a
        // mula.s/madd.s pair; fast_sincosf 1E8E60 leaves cos in z, sin in w.
        let [cosine, sine] = crate::particles::math::fast_sincos(yaw);
        let vector = [
            add(mul(0.0, cosine), mul(push, sine)),
            contact.differ_y,
            add(mul(0.0, neg(sine)), mul(push, cosine)),
        ];
        // 2A173C..2A176C.
        Some(if stuck {
            Push::Add(vector)
        } else {
            Push::Set(vector)
        })
    }
}

/// GetPlayingAnimationFrame 277C90: the +0x08 frame of the play slot whose
/// +0x04 object is this one. No slot answers -1 (277D58), which Run treats
/// as nothing to do (2A13F4).
fn playing_frame(state: &map_object_animation::State, name: &[u8; 16]) -> Option<f32> {
    let length = |name: &[u8; 16]| name.iter().position(|byte| *byte == 0).unwrap_or(16);
    let end = length(name);
    let node = state
        .pack
        .as_ref()?
        .objects
        .iter()
        .position(|object| object.name[..length(&object.name)] == name[..end])?;
    state
        .entries
        .iter()
        .flatten()
        .find(|entry| entry.node == node)
        .map(|entry| entry.frame)
}

impl World {
    /// CHeroDoorHit::Run 2A1100. `event` is config event flag 0 or 99
    /// (2A1298..2A12C8).
    pub(super) fn hero_door_hit_run(
        &mut self,
        assets: &mut dyn EventAssets,
        event: bool,
    ) -> io::Result<()> {
        // 2A1134..2A126C: no background handler forgets the rows; another
        // map number collects them again.
        let Some(map) = self.map.data_map() else {
            self.hero_door_hit.doors.clear();
            self.hero_door_hit.map = 0;
            return Ok(());
        };
        if self.hero_door_hit.map != map {
            self.hero_door_hit.doors.clear();
            self.hero_door_hit.map = 0;
            // Without a prepared scene-node answer the rows are collected on
            // a later Run, once SearchName can be answered.
            let Some(doors) = self.collect_hero_doors(assets, map)? else {
                return Ok(());
            };
            self.hero_door_hit.doors = doors;
            self.hero_door_hit.map = map;
        }
        // 2A1270..2A12C8.
        let Some(id) = self.find_character(0x26AC, 0) else {
            return Ok(());
        };
        if event {
            return Ok(());
        }
        // GetPlayingAnimationFrame answers -1 for an object without a play
        // slot and Run returns (2A13F4) before its first write, so without a
        // playing door the search below changes nothing.
        let slots = &self.map.object_animation;
        let playing: Vec<Option<f32>> = if slots.entries.iter().all(Option::is_none) {
            Vec::new()
        } else {
            self.hero_door_hit
                .doors
                .iter()
                .map(|door| playing_frame(slots, &door_name(door.number)))
                .collect()
        };
        if playing.iter().all(Option::is_none) {
            return Ok(());
        }
        let Some(actor) = self.actors.get(id) else {
            return Ok(());
        };
        // 2A12D0..2A131C reads the handler's +0x90 translation. Without a
        // handler Set/AddCharaDiffer return at once (28B3F0, 28B198), so
        // there is nothing to push.
        if !actor.data_attached {
            return Ok(());
        }
        let matrix = actor.world_matrix();
        let hero = [matrix[0][3], matrix[1][3], matrix[2][3]];
        // vcallms 0x5A at 28B43C/28B210: the inverse of the handler's +0x90.
        let world_to_local = crate::dynamics::inverse_rotate(&matrix);
        // CCharacter+0x10 in the handler's frame, and through +0x90 with the
        // VU0 rows of 2A1498..2A14F0.
        let animation = &actor.animation;
        let stored = animation.root_delta;
        let (local, differ) =
            if animation.root_delta_native_frame && !animation.root_delta_world_space {
                (stored, set_differ_transform(&matrix, stored))
            } else {
                let world = animation.world_root_delta_in_frame(&matrix);
                (set_differ_transform(&world_to_local, world), world)
            };
        // 2A1320..2A13D4: the first row within 250 units, in row order.
        let doors = self.hero_door_hit.doors.clone();
        let mut found = None;
        for (door, frame) in doors.iter().zip(&playing) {
            let Some(node) = assets.background_node_matrix(
                map,
                &door_name(door.number),
                self.map.animation.evaluated_frame(),
                self.map.background_phase()?,
                &self.map.object_animation.frames,
                &mut self.map.background_pose,
            )?
            else {
                continue;
            };
            let position = [node[0][3], node[1][3], node[2][3]];
            let apart = distance(hero, position);
            if ee::le(apart, NEAR) {
                found = Some((*door, *frame, position, apart));
                break;
            }
        }
        // 2A13D4, 2A13F4.
        let Some((door, Some(frame), position, distance)) = found else {
            return Ok(());
        };
        let Some(push) = self.hero_door_hit.resolve(&Contact {
            hero,
            door: position,
            distance,
            yaw: door.yaw,
            frame,
            differ,
            differ_y: local[1],
        }) else {
            return Ok(());
        };
        let Some(actor) = self.actors.get_mut(id) else {
            return Ok(());
        };
        actor.animation.root_delta = match push {
            // SetCharaDiffer 28B464..28B4BC replaces the differ.
            Push::Set(vector) => set_differ_transform(&world_to_local, vector),
            // AddCharaDiffer 28B244..28B278: ApplyVector, then add.s per lane.
            Push::Add(vector) => {
                let addition = apply_vector(&world_to_local, vector);
                std::array::from_fn(|lane| ee::add(local[lane], addition[lane]))
            }
        };
        actor.animation.root_delta_world_space = false;
        actor.animation.root_delta_native_frame = true;
        Ok(())
    }

    /// 2A1190..2A1254: SearchName 239960 for EVA_DOOR01..50, MakeMatrix, then
    /// CQuaternion::FromMatrix 1E8720 and ToEuler 1EA360 of +0x90. `None`
    /// when the provider cannot answer for this map yet.
    fn collect_hero_doors(
        &mut self,
        assets: &mut dyn EventAssets,
        map: u32,
    ) -> io::Result<Option<Vec<Door>>> {
        let mut doors = Vec::new();
        for number in 1..=DOORS {
            let name = door_name(number);
            match assets.background_node_exists(map, &name)? {
                None => return Ok(None),
                Some(false) => continue,
                Some(true) => {}
            }
            let Some(matrix) = assets.background_node_matrix(
                map,
                &name,
                self.map.animation.evaluated_frame(),
                self.map.background_phase()?,
                &self.map.object_animation.frames,
                &mut self.map.background_pose,
            )?
            else {
                return Ok(None);
            };
            let posture = crate::dynamics::quaternion_from_matrix(&matrix);
            doors.push(Door {
                number,
                yaw: crate::particles::frame::quaternion_to_euler(posture)[1],
            });
        }
        Ok(Some(doors))
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/hero_door_hit/tests.rs"]
mod tests;
