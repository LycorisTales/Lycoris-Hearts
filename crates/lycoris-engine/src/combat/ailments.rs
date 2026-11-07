//! Native CBtlChrQueerControl subclasses (USA 3B0E80..3B61E0).
//!
//! The level2 SE manager owns ailment duration/struggle. Param401 runs these
//! onset and poison/fire controllers later in native actor order; damage
//! callbacks return before timer/base stores on KO (3B2900/3B36F8).
use crate::actors::ActorId;
use std::io;

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum AilmentOp {
    MakeEffect {
        number: u16,
        animation: u16,
    },
    Synchronize([u8; 4]),
    Scale(u8),
    Motion {
        number: u32,
        kind: u32,
        repeats: i32,
        speed: f32,
    },
    Sound(u32),
    Palette {
        index: u32,
        value: f32,
        immediate: bool,
    },
    OwnerFreeze {
        enabled: bool,
        exclude_particles: bool,
    },
    Persistence(bool),
    ClearTeamTactics,
    CollisionEnabled(bool),
    AbortBattleEffects,
    ConfuseTarget,
    RestoreConfusedTarget,
    /// Per-class authored node work, including shell geometry and offset.
    VisualSetup(u8),
    VisualRun(u8),
    VisualCure(u8),
    VisualNeglect(bool),
    ReleaseEffect {
        finish_animation: bool,
    },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AilmentObservation {
    /// Animation +C0 low24: the currently running motion number, or zero.
    pub effect_motion: u32,
    /// IsDoingMotion also admits the current controller when +C0 is zero.
    pub effect_motion_busy: bool,
    pub controlled_hero: bool,
    pub owner_attached: bool,
    pub owner_model_generation: u32,
    pub owner_tiny: bool,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AilmentControl {
    /// Portable identity of the native allocated controller pointer. Zero is
    /// an unowned pure constructor; World assigns a fresh identity on admission.
    pub incarnation: u64,
    pub ailment: u8,
    pub stage: u8,
    pub carried_from_field: bool,
    pub neglect: bool,
    pub elapsed: f32,
    pub effect: Option<ActorId>,
    pub synchronizer: [u8; 4],
    pub scaling: u8,
    pub model_generation: u32,
    pub model_changed: bool,
    pub initialised: bool,
    pub snow_face_pending: bool,
    /// Poison subclass +24; constructed at180 (3B2A60).
    pub poison_timer: f32,
    /// Fire subclass +28 damage timer60 and +24 reaction timer180 (3B3800).
    pub fire_timer: f32,
    pub fire_jump_timer: f32,
}

impl AilmentControl {
    pub fn new(ailment: u8, carried_from_field: bool) -> io::Result<Self> {
        if !(1..=10).contains(&ailment) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "ailment controller outside native class table",
            ));
        }
        Ok(Self {
            incarnation: 0,
            ailment,
            stage: 0,
            carried_from_field,
            neglect: false,
            elapsed: 0.0,
            effect: None,
            synchronizer: [0; 4],
            scaling: 0,
            model_generation: 0,
            model_changed: false,
            initialised: false,
            snow_face_pending: ailment == 3,
            poison_timer: if ailment == 6 { 180.0 } else { 0.0 },
            fire_timer: if ailment == 4 { 60.0 } else { 0.0 },
            fire_jump_timer: if ailment == 4 { 180.0 } else { 0.0 },
        })
    }
    /// Fire and Death use the inherited predicate (3AF4E0); the other eight
    /// subclasses add their onset-step test. In particular Fire never reaches2.
    pub fn effective(&self) -> bool {
        !self.neglect && (matches!(self.ailment, 4 | 10) || self.stage >= 2)
    }
    pub fn initialize(&mut self) -> Vec<AilmentOp> {
        if self.initialised {
            return Vec::new();
        }
        self.initialised = true;
        if self.ailment == 10 {
            vec![
                AilmentOp::ClearTeamTactics,
                AilmentOp::CollisionEnabled(false),
                AilmentOp::AbortBattleEffects,
            ]
        } else {
            Vec::new()
        }
    }
    fn synchronize(&mut self, value: [u8; 4], out: &mut Vec<AilmentOp>) {
        self.synchronizer = value;
        out.push(AilmentOp::Synchronize(value));
    }
    fn scale(&mut self, value: u8, out: &mut Vec<AilmentOp>) {
        self.scaling = value;
        out.push(AilmentOp::Scale(value));
    }
    fn onset(&mut self, observation: AilmentObservation, out: &mut Vec<AilmentOp>) {
        let q = self.ailment;
        out.push(AilmentOp::MakeEffect {
            number: 0xfa2 + u16::from(q),
            animation: 1,
        });
        let sync = match q {
            1 | 3 => Some([3, 0, 0, 1]),
            2 => Some([3, 3, 0, 1]),
            4 if observation.owner_tiny => Some([1, 2, 1, 1]),
            4 => Some([2, 0, 2, 1]),
            5 | 7 => Some([4, 2, 0, 1]),
            6 => Some([5, 0, 0, 1]),
            9 => Some([4, 1, 0, 1]),
            _ => None,
        };
        if let Some(sync) = sync {
            self.synchronize(sync, out);
        }
        if matches!(q, 2 | 3 | 4 | 8) {
            out.push(AilmentOp::VisualSetup(q));
        }
        if q != 3 {
            self.scale(1, out);
        }
        match q {
            3 => out.push(motion(
                1,
                7,
                0,
                if self.carried_from_field { 1000.0 } else { 1.0 },
            )),
            8 if observation.controlled_hero => {
                if !self.carried_from_field {
                    out.push(motion(3, 7, 0, 1.0));
                }
            }
            8 => out.push(motion(
                1,
                7,
                0,
                if self.carried_from_field { 1000.0 } else { 1.0 },
            )),
            4 => {}
            _ if !self.carried_from_field => out.push(motion(1, 7, 0, 1.0)),
            _ => {}
        }
        if !self.carried_from_field {
            out.push(AilmentOp::Sound(match q {
                1 => 0x4e,
                2 => 0x5c,
                3 => 0x52,
                4 => 0x56,
                5 => 0x5a,
                6 => 0x4c,
                7 => 0x54,
                8 => 0x50,
                9 => 0x58,
                _ => unreachable!(),
            }));
        }
        if matches!(q, 2 | 6 | 9) {
            out.push(motion(2, 6, -1, 1.0));
        }
        if q == 3 {
            self.scale(1, out);
        }
        if let Some(index) = palette(q) {
            out.push(AilmentOp::Palette {
                index,
                value: 1.0,
                immediate: false,
            });
        }
        if q == 5 {
            out.push(AilmentOp::VisualSetup(q));
            out.push(AilmentOp::ClearTeamTactics);
        }
        if q == 9 {
            out.push(AilmentOp::VisualSetup(q));
        }
        self.stage = 1;
    }
    /// Pure onset/base adapter. The live world uses the two phases separately
    /// so native poison/fire callbacks occur before inherited Process.
    pub fn run(
        &mut self,
        sync: f32,
        battle_loop: bool,
        observation: AilmentObservation,
    ) -> io::Result<Vec<AilmentOp>> {
        Self::check_sync(sync)?;
        let mut out = self.run_onset(observation);
        out.extend(self.run_base(sync, battle_loop, observation)?);
        Ok(out)
    }
    fn check_sync(sync: f32) -> io::Result<()> {
        if !sync.is_finite() || sync < 0.0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid ailment Run sync",
            ));
        }
        Ok(())
    }
    pub fn run_onset(&mut self, observation: AilmentObservation) -> Vec<AilmentOp> {
        let mut out = Vec::new();
        if self.ailment != 10 {
            match self.stage {
                0 => self.onset(observation, &mut out),
                1 => {
                    if self.ailment == 3 && self.snow_face_pending {
                        out.push(AilmentOp::VisualRun(3));
                    }
                    let waiting = if matches!(self.ailment, 2 | 6 | 9) {
                        observation.effect_motion == 1
                    } else {
                        observation.effect_motion_busy
                    };
                    if self.ailment != 4 && !waiting {
                        match self.ailment {
                            1 => out.push(AilmentOp::Persistence(true)),
                            2 => out.push(AilmentOp::ConfuseTarget),
                            3 | 5 | 7 => out.push(AilmentOp::OwnerFreeze {
                                enabled: true,
                                exclude_particles: self.ailment == 7,
                            }),
                            6 => self.synchronize([4, 2, 0, 1], &mut out),
                            _ => {}
                        }
                        self.stage = 2;
                    }
                }
                2 if self.ailment == 5 => {
                    out.push(AilmentOp::VisualRun(5));
                    out.push(motion(2, 6, 0, 1.0));
                    self.stage = 3;
                }
                _ => {}
            }
        }
        // Myopia::Process places its effect only while the LOOK pointer +0x24
        // is live (USA 3B1FA0..3B1FB4). ModelingChanged 3B5C20 clears it and
        // ModelingChangeFinished 3B5C50 resolves it again only after base
        // Process sees the owner reattached (3B56A0..3B56CC).
        if self.ailment == 8
            && !self.model_changed
            && self.model_generation == observation.owner_model_generation
        {
            out.push(AilmentOp::VisualRun(8));
        }
        out
    }
    /// Call only after the subclass's synchronous damage returned non-KO.
    pub fn run_base(
        &mut self,
        sync: f32,
        battle_loop: bool,
        observation: AilmentObservation,
    ) -> io::Result<Vec<AilmentOp>> {
        Self::check_sync(sync)?;
        let out = self.run_model_change(observation);
        self.advance_elapsed(sync, battle_loop)?;
        Ok(out)
    }
    /// Base Process's callback precedes its fresh BattleLoop query.
    pub fn run_model_change(&mut self, observation: AilmentObservation) -> Vec<AilmentOp> {
        let mut out = Vec::new();
        // Base Process runs after the subclass. A modelling change reapplies
        // synchronization and owner state only once Attach2 is actually done.
        if self.model_generation != observation.owner_model_generation {
            self.model_changed = true;
            self.model_generation = observation.owner_model_generation;
        }
        if self.model_changed && observation.owner_attached {
            self.model_changed = false;
            out.push(AilmentOp::Synchronize(self.synchronizer));
            out.push(AilmentOp::Scale(self.scaling));
            match self.ailment {
                1 => out.push(AilmentOp::Persistence(!self.neglect)),
                3 | 5 | 7 => {
                    out.push(AilmentOp::OwnerFreeze {
                        enabled: !self.neglect,
                        exclude_particles: self.ailment == 7,
                    });
                    out.push(AilmentOp::Palette {
                        // This arm admits only3/5/7: native palette IDs are2/3/4.
                        index: u32::from(self.ailment / 2) + 1,
                        value: f32::from(u8::from(!self.neglect)),
                        immediate: true,
                    });
                }
                // Myopia's ModelingChangeFinished (USA 3B5C50) only resolves
                // LOOK again; its mosaic filter belongs to stage0 alone.
                4 => out.push(AilmentOp::VisualSetup(self.ailment)),
                _ => {}
            }
        }
        out
    }
    pub fn advance_elapsed(&mut self, sync: f32, battle_loop: bool) -> io::Result<()> {
        Self::check_sync(sync)?;
        if battle_loop {
            self.elapsed = crate::camera_runtime::r5900::add(self.elapsed, sync);
        }
        Ok(())
    }
    pub fn set_neglect(&mut self, value: bool) -> Vec<AilmentOp> {
        if self.neglect == value {
            return Vec::new();
        }
        self.neglect = value;
        let mut out = vec![AilmentOp::VisualNeglect(value)];
        match self.ailment {
            1 => out.push(AilmentOp::Persistence(!value)),
            3 | 5 | 7 => {
                out.push(AilmentOp::OwnerFreeze {
                    enabled: !value,
                    exclude_particles: self.ailment == 7,
                });
                out.push(AilmentOp::Palette {
                    // This arm admits only3/5/7: native palette IDs are2/3/4.
                    index: u32::from(self.ailment / 2) + 1,
                    value: f32::from(u8::from(!value)),
                    immediate: true,
                });
            }
            // Myopia::SetNeglect (USA 3B1C90) toggles only its filter's
            // +0x6C bit0 (VisualNeglect); it does not place the effect.
            _ => {}
        }
        out
    }
    pub fn delete(&mut self, finish_animation: bool) -> Vec<AilmentOp> {
        let mut out = Vec::new();
        let q = self.ailment;
        if q == 10 {
            out.push(AilmentOp::CollisionEnabled(true));
        } else if finish_animation {
            if q == 1 {
                out.push(AilmentOp::Persistence(false));
            }
            if matches!(q, 3 | 5 | 7) {
                out.push(AilmentOp::OwnerFreeze {
                    enabled: false,
                    exclude_particles: q == 7,
                });
            }
            if matches!(q, 1 | 3) {
                self.synchronize([4, 2, 0, 1], &mut out);
            }
            if q == 6 {
                self.synchronize([0, 0, 0, 1], &mut out);
            }
            if matches!(q, 2 | 8) {
                out.push(AilmentOp::VisualCure(q));
            } else {
                out.push(motion(
                    match q {
                        4 => 1,
                        5 | 6 | 9 => 3,
                        _ => 2,
                    },
                    7,
                    0,
                    1.0,
                ));
            }
            out.push(AilmentOp::Sound(match q {
                1 => 0x4f,
                2 => 0x5d,
                3 => 0x53,
                4 => 0x57,
                5 => 0x5b,
                6 => 0x4d,
                7 => 0x55,
                8 => 0x51,
                9 => 0x59,
                _ => unreachable!(),
            }));
            if let Some(index) = palette(q) {
                out.push(AilmentOp::Palette {
                    index,
                    value: 0.0,
                    immediate: false,
                });
            }
            if q == 2 {
                out.push(AilmentOp::RestoreConfusedTarget);
            }
        }
        out.push(AilmentOp::ReleaseEffect { finish_animation });
        out
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(self.incarnation as u32);
        fold((self.incarnation >> 32) as u32);
        for value in [
            u32::from(self.ailment),
            u32::from(self.stage),
            u32::from(self.carried_from_field),
            u32::from(self.neglect),
            self.elapsed.to_bits(),
            self.model_generation,
            u32::from(self.model_changed),
            u32::from(self.initialised),
            u32::from(self.scaling),
            u32::from(self.snow_face_pending),
            self.poison_timer.to_bits(),
            self.fire_timer.to_bits(),
            self.fire_jump_timer.to_bits(),
        ] {
            fold(value);
        }
        super::character::fold_actor(self.effect, fold);
        for value in self.synchronizer {
            fold(u32::from(value));
        }
    }
}
/// Literal unsigned-to-float lane from387F30/3B3680. Native uses the
/// half/odd conversion for the high bit, before the ordered f32 arithmetic.
fn unsigned_float(value: u32) -> f32 {
    let high_bit = (value as i32) < 0;
    let lane = if high_bit {
        (value >> 1) | (value & 1)
    } else {
        value
    };
    let mut converted = lane as f32;
    if f64::from(converted) > f64::from(lane) {
        converted = f32::from_bits(converted.to_bits() - 1);
    }
    if high_bit {
        crate::camera_runtime::r5900::add(converted, converted)
    } else {
        converted
    }
}
fn damage_integer(value: f32) -> io::Result<i32> {
    if !value.is_finite() || !(-2_147_483_648.0..2_147_483_648.0).contains(&value) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "ailment CVT.W.S amount is unrepresentable",
        ));
    }
    Ok(value as i32)
}
pub fn poison_damage(level: u32, random_three: u32) -> io::Result<i32> {
    if random_three >= 3 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "poison roll is not native Random(3)",
        ));
    }
    let level = crate::camera_runtime::r5900::div(unsigned_float(level), 5.0);
    let rolled = crate::camera_runtime::r5900::add(level, unsigned_float(random_three));
    damage_integer(crate::camera_runtime::r5900::add(
        rolled,
        f32::from_bits(0x3f7d70a4),
    ))
}
pub fn fire_damage(hp_max: u32) -> io::Result<i32> {
    let amount =
        crate::camera_runtime::r5900::mul(f32::from_bits(0x3c23d70a), unsigned_float(hp_max));
    damage_integer(crate::camera_runtime::r5900::add(
        amount,
        f32::from_bits(0x3f7d70a4),
    ))
}

fn palette(q: u8) -> Option<u32> {
    match q {
        3 => Some(2),
        5 => Some(3),
        7 => Some(4),
        _ => None,
    }
}
fn motion(number: u32, kind: u32, repeats: i32, speed: f32) -> AilmentOp {
    AilmentOp::Motion {
        number,
        kind,
        repeats,
        speed,
    }
}

#[cfg(test)]
#[path = "../../tests/unit/combat/ailments.rs"]
mod tests;
