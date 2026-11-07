//! CChrGroundEffect's surface-table effects: per-step dust, splashes and
//! footprints, the jump landing's dust and thud, the water-entry splash and
//! the wading wake (USA ChrGroundEffectRun294500, `m_GroundTypeData` 372380).
use super::{EventAssets, World, audio};
use crate::actors::ActorId;
use crate::placement::Posture;
use std::io;

type NodeName = [u8; crate::animation_driver::TRACK_NAME_BYTES];

const fn node(text: &[u8]) -> NodeName {
    let mut name = [0; crate::animation_driver::TRACK_NAME_BYTES];
    let mut index = 0;
    while index < text.len() {
        name[index] = text[index];
        index += 1;
    }
    name
}

const SMOKE: NodeName = node(b"P_smoke01");
const LEAF: NodeName = node(b"P_leaf01");
const SPORE: NodeName = node(b"P_spore01");
const SAND: NodeName = node(b"P_sand01");
const GRAVEL: NodeName = node(b"P_gravel01");
const SLIME: NodeName = node(b"P_slime01");
const SPLASH: NodeName = node(b"P_splash01");

/// +0x14 bit0: dust at each landing foot (294A60).
const STEP_DUST: u16 = 1 << 0;
/// +0x14 bit1: a footprint at each landing foot (294C28).
const PRINTS: u16 = 1 << 1;
/// +0x14 bit2: footprints while the wet countdown runs (294C38..294C58).
const WET_PRINTS: u16 = 1 << 2;
/// +0x14 bit3: a water surface. The wet countdown restarts (294880) and
/// effects stand on the group's water height (2947C0..2947FC).
const WATER: u16 = 1 << 3;
/// +0x14 bit5: the wading wake and its countdown (294800, 295884).
const WAKE: u16 = 1 << 5;
/// +0x14 bit6: a splash at each landing foot (294B38).
const STEP_SPLASH: u16 = 1 << 6;
/// +0x15 bit0: the resident ripple (294DD0, 2950E0).
const RIPPLE: u16 = 1 << 8;

/// `PlayCharacterEffect(0xFAE, -1, 3, 3, 1)` at 294E1C..294E44 and 29512C.
const GROUND_RIPPLE: [u32; 4] = [4014, 3, 3, 1];
/// `(0xFAE, -1, 2, 2, 2)`: the step splash (294B94) and the wake (295988).
const GROUND_SPLASH: [u32; 4] = [4014, 2, 2, 2];
/// `(0xFAE, -1, 2, 2, 4)` at 294D9C..294DA4.
const GROUND_PRINT: [u32; 4] = [4014, 2, 2, 4];
/// `(0xFAE, -1, 2, 2, 3)` at 2953E4..2953F8.
const GROUND_ENTRY: [u32; 4] = [4014, 2, 2, 3];

/// One 24-byte `m_GroundTypeData` row, indexed by the land surface.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub(super) struct GroundType {
    /// +0x00 and the +0x04/+0x08 count range: the per-step and wake dust.
    step: Option<NodeName>,
    counts: [i32; 2],
    /// +0x0C/+0x10: the jump landing's dust.
    landing: Option<NodeName>,
    landing_count: i32,
    /// +0x14 in the low byte, +0x15 in the high byte.
    flags: u16,
}

const fn row(
    step: Option<NodeName>,
    counts: [i32; 2],
    landing: Option<NodeName>,
    landing_count: i32,
    flags: u16,
) -> GroundType {
    GroundType {
        step,
        counts,
        landing,
        landing_count,
        flags,
    }
}

const GROUND_TYPES: [GroundType; 16] = [
    row(None, [0, 0], None, 12, 0),
    row(None, [2, 8], Some(SMOKE), 12, WET_PRINTS),
    row(None, [2, 8], Some(SMOKE), 12, WET_PRINTS),
    row(None, [2, 8], Some(SMOKE), 12, WET_PRINTS),
    row(None, [2, 8], Some(SMOKE), 12, WET_PRINTS),
    row(None, [2, 8], Some(SMOKE), 12, WET_PRINTS),
    row(None, [2, 8], Some(SMOKE), 12, WET_PRINTS),
    row(Some(LEAF), [2, 4], Some(LEAF), 9, 0x85),
    row(Some(SPORE), [2, 8], Some(SPORE), 12, 0x87),
    row(Some(SAND), [2, 8], Some(SAND), 12, 0x87),
    row(Some(GRAVEL), [2, 8], Some(GRAVEL), 12, 0x85),
    row(Some(SLIME), [2, 8], Some(SLIME), 12, 0x85),
    row(None, [0, 0], None, 0, RIPPLE),
    row(None, [2, 8], Some(SMOKE), 12, WET_PRINTS),
    row(Some(SPLASH), [2, 8], Some(SPLASH), 12, 0xD9),
    row(Some(SPLASH), [0, 5], Some(SPLASH), 12, 0x39),
];

impl GroundType {
    pub(super) fn of(surface: u8) -> Self {
        GROUND_TYPES[usize::from(surface & 15)]
    }

    pub(super) fn water(self) -> bool {
        self.flags & WATER != 0
    }

    pub(super) fn wake(self) -> bool {
        self.flags & WAKE != 0
    }

    pub(super) fn foot_effects(self) -> bool {
        self.flags & (STEP_DUST | PRINTS | WET_PRINTS | STEP_SPLASH) != 0
    }
}

/// The constructor's per-foot record (295FB8..2961AC) from the FootBox
/// node's +40 scale: +10 the dust scale, +20 the print scale, +0C the step
/// splash's.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub(super) struct FootLane {
    dust: [f32; 3],
    print: [f32; 3],
    splash: f32,
}

impl FootLane {
    pub(super) fn new(scale: [f32; 3]) -> Self {
        let small = f32::from_bits(0x3D23_D70A);
        let half = [0.5 * scale[0], 0.5 * scale[2]];
        let dust = [small * half[0], small * half[1]];
        let print = [half[0] / 7.5, 1.0, half[1] / 17.5];
        Self {
            dust: [dust[0], 0.5 * (dust[0] + dust[1]), dust[1]],
            print,
            splash: print[0].max(print[2]),
        }
    }
}

/// What one ChrGroundEffectRun reads before its foot loop (2946C8..2947FC).
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub(super) struct GroundContext {
    pub row: GroundType,
    /// The root's world position after MakeMatrix, and its local posture.
    pub root: [f32; 3],
    pub posture: Posture,
    /// The pending differ's Y, and its length over sync capped at 15.
    pub delta_y: f32,
    pub speed: f32,
    /// The group's water height under a water row.
    pub water: Option<f32>,
    /// Collision+30: the floor triangle's normal.
    pub normal: [f32; 3],
    /// Collision+64: the last floor height.
    pub floor_height: f32,
    /// Ground+D0: the constructor's body scale.
    pub body: [f32; 4],
    /// Collision+0C, the walk volume.
    pub walk: Option<crate::movement::WalkVolume>,
    /// Attribute +0x0B bit6 clear.
    pub sound: bool,
    /// Character+0C bit1.
    pub turning: bool,
    /// FallControl+85 bit0: the previous Option tail's landing pulse.
    pub landed: bool,
    /// Ground+E8 is positive.
    pub wet: bool,
}

impl GroundContext {
    fn euler(&self) -> [f32; 3] {
        [self.posture.pitch, self.posture.yaw, self.posture.roll]
    }

    /// GetMoveCollisionPosition2A1EF0 with the root's local yaw (0x2A4).
    fn body_position(&self) -> [f32; 3] {
        self.walk.map_or(self.root, |walk| {
            crate::movement::move_collision_position(self.root, walk, self.posture.yaw)
        })
    }

    /// 294A34..294A5C, 295020..29504C: on water, effects stand one unit
    /// above its surface while the root is below it.
    pub(super) fn standing(&self, mut position: [f32; 3]) -> [f32; 3] {
        if let Some(water) = self.water
            && self.root[1] > water
        {
            position[1] = water - 1.0;
        }
        position
    }
}

fn posture(euler: [f32; 3]) -> Posture {
    Posture {
        pitch: euler[0],
        yaw: euler[1],
        roll: euler[2],
    }
}

impl World {
    /// One gdwFastRandomSeed draw. The face controller holds the live word
    /// through the Option stages; particle emission reads it from there.
    fn ground_fast_unit(&mut self) -> f32 {
        let mut fast = self.faces.fast_random_state();
        let unit = fast.next_unit();
        self.faces.set_fast_random_state(fast);
        self.particles.random_mut().set_fast_state(fast);
        unit
    }

    /// 2947B8..2947FC: a water row's group water height, through the same
    /// prepared ground as the persistent water effect.
    #[inline(never)]
    pub(super) fn ground_water_height(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        group: u8,
    ) -> io::Result<Option<f32>> {
        let mut ground = super::fall_ground::PreparedFallGround::new(self, assets)?;
        let height = ground.water_surface_height(group)?;
        ground.commit(self, id)?;
        Ok(height)
    }

    #[inline(never)]
    pub(super) fn ground_foot_lanes(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        names: &[NodeName; 4],
    ) -> io::Result<[Option<FootLane>; 4]> {
        let Some(actor) = self.actors.get(id) else {
            return Ok([None; 4]);
        };
        let Some(file) = actor.file else {
            return Ok([None; 4]);
        };
        let Some(tree) = assets.actor_node_tree(file.disk, actor.modelling_selector)? else {
            return Ok([None; 4]);
        };
        Ok(names.map(|name| {
            tree.0
                .iter()
                .position(|candidate| *candidate == name)
                .and_then(|index| tree.1.get(index))
                .map(|channels| FootLane::new(channels.scale))
        }))
    }

    /// CChrGroundEffect::Emit294350: SetupGroundEffectCharacter294410, then
    /// CChrEffectManager::Emit2939B0 sets the named emitter's rotation and
    /// scale (293A50..293AE4) and emits at the world position.
    #[expect(
        clippy::too_many_arguments,
        reason = "Preserves the native Emit operands."
    )]
    #[inline(never)]
    fn ground_type_emit(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut crate::interpreter::Interpreter>,
        name: NodeName,
        count: i32,
        position: [f32; 3],
        euler: [f32; 3],
        scale: [f32; 3],
    ) -> io::Result<()> {
        let Some(interpreter) = interpreter else {
            self.note_once(
                "session.ground_effect.emit_without_scripts",
                "ground dust needs the session's script random stream; no emission".to_owned(),
                None,
            );
            return Ok(());
        };
        let Some(effect) = self.battle_ground_effect_actor(assets, interpreter)? else {
            return Ok(());
        };
        if count <= 0 {
            return Ok(());
        }
        let rotation = crate::particles::frame::euler_quaternion(euler)?;
        if !self.battle_set_visual_node_transform(
            assets,
            effect,
            &name,
            None,
            Some(rotation),
            Some(scale),
        )? {
            return Ok(());
        }
        self.ensure_actor_particle_tree(assets, effect)?;
        self.particle_emit_request(
            effect,
            Some(name),
            u16::try_from(count).unwrap_or(u16::MAX),
            Some(crate::placement::Vector3::new(
                position[0],
                position[1],
                position[2],
            )),
            Some(&mut interpreter.random),
        )?;
        Ok(())
    }

    /// 294DE0..294EA4, 2950F0..2951B8: one gdwFastRandomSeed draw turns
    /// the ripple about Y.
    #[inline(never)]
    pub(super) fn ground_ripple(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut crate::interpreter::Interpreter>,
        context: &GroundContext,
        position: [f32; 3],
    ) -> io::Result<()> {
        if context.row.flags & RIPPLE == 0 {
            return Ok(());
        }
        let yaw = self.ground_fast_unit() * std::f32::consts::TAU;
        self.battle_play_character_effect_with_scripts(
            assets,
            interpreter,
            GROUND_RIPPLE,
            position,
            Posture {
                yaw,
                ..Posture::default()
            },
            None,
            0,
        )?;
        Ok(())
    }

    /// 294A60..294DCC: dust, splash and print at one landing foot, before
    /// its ripple and sound.
    #[inline(never)]
    pub(super) fn ground_step_effects(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
        context: &GroundContext,
        lane: FootLane,
        position: [f32; 3],
    ) -> io::Result<()> {
        let flags = context.row.flags;
        if flags & STEP_DUST != 0
            && let Some(name) = context.row.step
        {
            let factor = 0.5 + 0.5 * (0.125 * context.speed);
            let [low, high] = context.row.counts;
            let mut count = low + ((high - low) as f32 * (lane.dust[1] * factor)) as i32;
            if count == 1 {
                count = 2;
            }
            if count > 0 {
                let scale = [
                    lane.dust[0] * factor,
                    lane.dust[1] * if factor <= 2.0 { factor } else { 2.0 },
                    lane.dust[2] * factor,
                ];
                self.ground_type_emit(
                    assets,
                    interpreter.as_deref_mut(),
                    name,
                    count,
                    position,
                    context.euler(),
                    scale,
                )?;
            }
        }
        if flags & STEP_SPLASH != 0 {
            let yaw = self.ground_fast_unit() * std::f32::consts::TAU;
            self.battle_play_character_effect_with_scripts(
                assets,
                interpreter.as_deref_mut(),
                GROUND_SPLASH,
                position,
                Posture {
                    yaw,
                    ..Posture::default()
                },
                Some([lane.splash, 1.0, lane.splash]),
                0,
            )?;
        }
        if flags & PRINTS != 0 || (flags & WET_PRINTS != 0 && context.wet) {
            // 294C60..294D80: the floor normal's LookAtYAxis, turned by the
            // root's quaternion, normalized and read back as Euler.
            use crate::particles::frame;
            let [x, y, z] = context.normal;
            let floor = frame::euler_quaternion(crate::movement::look_at_y_axis([-x, -y, z]))?;
            let root = frame::euler_quaternion(context.euler())?;
            let turned = frame::normalize(frame::quaternion_multiply(root, floor));
            self.battle_play_character_effect_with_scripts(
                assets,
                interpreter,
                GROUND_PRINT,
                position,
                posture(frame::quaternion_to_euler(turned)),
                Some(lane.print),
                0,
            )?;
        }
        Ok(())
    }

    /// 294FD8..295518, after the foot loop: the jump landing's dust, ripple
    /// and thud, then the water-entry splash.
    #[inline(never)]
    pub(super) fn ground_landing_effects(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
        id: ActorId,
        context: &GroundContext,
    ) -> io::Result<()> {
        let row = context.row;
        let body = context.body;
        if context.landed {
            let position = context.standing(context.body_position());
            if let Some(name) = row.landing {
                let count = (row.landing_count as f32 * body[1]) as i32;
                let scale = [
                    0.7 + 0.3 * body[0],
                    0.7 + 0.3 * body[1],
                    0.7 + 0.3 * body[2],
                ];
                self.ground_type_emit(
                    assets,
                    interpreter.as_deref_mut(),
                    name,
                    count,
                    position,
                    context.euler(),
                    scale,
                )?;
            }
            self.ground_ripple(assets, interpreter.as_deref_mut(), context, position)?;
            // 2951C0..2952B4: bank 0 sequence 0x48..0x4B by the walk
            // volume's height in hundreds, never on water.
            if let Some(walk) = context.walk
                && context.sound
                && !row.water()
            {
                let size = ((walk.height as i32) / 100).min(3);
                self.ground_root_sound(assets, id, 0, (0x48 + size) as u32)?;
            }
        }
        // 2952C0..295394: crossing the water surface at least 2 units per
        // Run (downward only into water deeper than 30), or a landing pulse
        // in it, fires one splash; the latch rearms on any other Run.
        let fire = context.water.is_some_and(|water| {
            let (y, dy) = (context.root[1], context.delta_y);
            (!(dy < 2.0) && y < water && !(y + dy < water) && !(context.floor_height - y <= 30.0))
                || (dy <= -2.0 && !(y < water) && y + dy < water)
                || (!(y < water) && context.landed)
        });
        let Some(armed) = self
            .actors
            .get_mut(id)
            .and_then(|actor| actor.ground_water.as_mut())
            .map(|state| std::mem::replace(&mut state.splash_armed, !fire))
        else {
            return Ok(());
        };
        if let Some(water) = context.water
            && fire
            && armed
        {
            let mut position = context.body_position();
            position[1] = water - 1.0;
            self.battle_play_character_effect_with_scripts(
                assets,
                interpreter,
                GROUND_ENTRY,
                position,
                context.posture,
                Some([
                    0.5 + 0.5 * body[0],
                    0.9 + 0.1 * body[1],
                    0.5 + 0.5 * body[2],
                ]),
                0,
            )?;
            if context.sound {
                self.ground_root_sound(assets, id, 8, 300)?;
            }
        }
        Ok(())
    }

    /// 295878..295B0C, after the persistent water effect: while wading at
    /// speed 1 or more, every 50 counts a wake effect and its spray.
    #[inline(never)]
    pub(super) fn ground_wake(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
        id: ActorId,
        context: &GroundContext,
    ) -> io::Result<()> {
        let Some(water) = context.water else {
            return Ok(());
        };
        let row = context.row;
        if !row.wake() || context.speed < 1.0 || context.root[1] <= water {
            return Ok(());
        }
        let Some(state) = self
            .actors
            .get_mut(id)
            .and_then(|actor| actor.ground_water.as_mut())
            .filter(|state| state.wake <= 0.0)
        else {
            return Ok(());
        };
        state.wake = 50.0;
        let body = context.body;
        let mut position = context.body_position();
        position[1] = water - 1.0;
        // 29592C..295964 doubles the speed in double precision, exact in f32.
        let mut push = context.speed * 2.0;
        if context.turning {
            push += 2.0;
        }
        let unit = self.ground_fast_unit();
        let spread = 0.05 * push;
        self.play_character_effect_at_speed(
            assets,
            interpreter.as_deref_mut(),
            GROUND_SPLASH,
            position,
            context.posture,
            Some([body[0] + spread, 1.0, body[2] + spread]),
            0,
            1.0 + 0.05 * ((1.0 + push) * unit),
        )?;
        let [low, high] = row.counts;
        let count = low + ((high - low) as f32 * (0.125 * context.speed)) as i32;
        if count > 0
            && let Some(name) = row.step
        {
            let scale = [
                0.7 + 0.3 * body[0],
                (0.7 + 0.3 * body[1]) * 0.5,
                0.7 + 0.3 * body[2],
            ];
            self.ground_type_emit(
                assets,
                interpreter,
                name,
                count,
                position,
                context.euler(),
                scale,
            )?;
        }
        Ok(())
    }

    /// PlaySe(bank, id, 0x40000000, character+5C root, 0, 0x20, 0x40).
    #[inline(never)]
    fn ground_root_sound(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        bank: i32,
        sequence: u32,
    ) -> io::Result<()> {
        let spatial = self.bind_footstep_sound(assets, id, None, 0, 0x4000_0000)?;
        self.push_audio_request(audio::AudioRequestKind::SePlay {
            bank,
            id: sequence,
            packed: 0x4000_0000,
            positional: true,
            spatial,
            params: audio::SeParams {
                p5: 0,
                p6: 0x20,
                p7: 0x40,
                p8: 0,
            },
        });
        Ok(())
    }
}
