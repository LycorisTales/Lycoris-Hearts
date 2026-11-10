//! USA CBtlCharaEffectBase (38E2C0..38F718) over the source model,
//! retained hierarchy and native Life owners. No effect completion clock.
use super::*;
use crate::{
    combat::ailments::{AilmentControl, AilmentOp},
    complement::AnimationRequest,
    dynamics::Matrix,
    fall_control::ee,
    placement::{Posture, Vector3},
};
use std::collections::BTreeMap;

/// HitmarkRandomRotateTask::Run 39E430..39E44C: RandomFloat 123940, then
/// `mul.s` 2pi * value for the node's Euler Z.
fn hitmark_roll(random: &mut crate::rng::EngineRandom) -> f32 {
    crate::fall_control::ee::mul(f32::from_bits(0x40c9_0fdb), random.draw_float())
}

/// CBtlEffectPrsSynchronizerForFormationLine::Run 38FA30..38FA44.
fn formation_line_length(x: f32, z: f32, point: [f32; 3]) -> f32 {
    let dx = ee::sub(x, point[0]);
    let dz = ee::sub(z, point[2]);
    ee::sqrt(ee::add(ee::mul(dx, dx), ee::mul(dz, dz)))
}

fn unsupported(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, message)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct VisualNode {
    pub actor: ActorId,
    /// None is the actual hierarchy root; named nodes fall back only where
    /// the native SetSynchronizer explicitly does so.
    pub name: Option<[u8; 16]>,
}
impl VisualNode {
    pub fn root(actor: ActorId) -> Self {
        Self { actor, name: None }
    }
    pub fn named(actor: ActorId, name: &[u8]) -> Self {
        let mut bytes = [0; 16];
        let count = name.len().min(16);
        bytes[..count].copy_from_slice(&name[..count]);
        Self {
            actor,
            name: Some(bytes),
        }
    }
}

/// Exact independent PRS links and extra fields of native synchronizer +20..
/// +71. Class-specific ailment owners may modify offset/frame/turn directly.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EffectSynchronizer {
    pub position: Option<VisualNode>,
    pub height: Option<VisualNode>,
    pub rotation: Option<VisualNode>,
    pub scale: Option<VisualNode>,
    pub offset_frame: Option<VisualNode>,
    pub offset: [f32; 4],
    pub turn: [f32; 4],
    pub scale_multiplier: [f32; 4],
    pub ground_height: bool,
    pub root_links_only: bool,
}
impl Default for EffectSynchronizer {
    fn default() -> Self {
        Self {
            position: None,
            height: None,
            rotation: None,
            scale: None,
            offset_frame: None,
            offset: [0.0; 4],
            turn: [0.0, 0.0, 0.0, 1.0],
            scale_multiplier: [1.0; 4],
            ground_height: false,
            root_links_only: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct VisualEffect {
    pub owner: ActorId,
    pub synchronizer: Option<EffectSynchronizer>,
    pub surround_smoke_scale: Option<f32>,
    /// The specialized line PRS task owns this link after its class is freed.
    pub formation_line_other: Option<ActorId>,
    pub surround_area: Option<SurroundAreaSynchronizer>,
}

impl VisualEffect {
    fn tracks_actor(&self, visual: ActorId, actor: ActorId) -> bool {
        visual == actor
            || self.owner == actor
            || self.formation_line_other == Some(actor)
            || self.surround_area.as_ref().is_some_and(|area| {
                area.members
                    .into_iter()
                    .flatten()
                    .any(|member| member == actor)
            })
    }

    fn retire_synchronizer(&mut self) {
        self.synchronizer = None;
        self.surround_smoke_scale = None;
        self.formation_line_other = None;
        self.surround_area = None;
    }
}

/// USA38CEB0 snapshots the four manager members and named model links once.
/// Alpha target/duration are synchronizer+C4/C8 and outlive the heap class.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SurroundAreaSynchronizer {
    pub members: [Option<ActorId>; 4],
    pub nodes: [Option<[u8; 16]>; 4],
    pub missing_pairs: [[u8; 2]; 4],
    pub same_side_order: [u8; 4],
    pub other_side_order: [u8; 4],
    pub alpha: f32,
    pub alpha_duration: f32,
}

fn surround_line_side(a: [f32; 3], b: [f32; 3], point: [f32; 3]) -> i32 {
    // USA3C3CCC: MULA then MSUB, retaining the source product order.
    let side = (b[0] - a[0]) * (point[2] - a[2]) - (b[2] - a[2]) * (point[0] - a[0]);
    if side > 0.0 {
        1
    } else if side < 0.0 {
        -1
    } else {
        0
    }
}

fn surround_lines_cross(a: [f32; 3], b: [f32; 3], c: [f32; 3], d: [f32; 3]) -> bool {
    // USA2A5660 rejects touching/collinear segments: both products must be<0.
    let ab = [b[0] - a[0], b[2] - a[2]];
    let cd = [d[0] - c[0], d[2] - c[2]];
    let cross = |first: [f32; 2], second: [f32; 2]| first[0] * second[1] - first[1] * second[0];
    let ac = [c[0] - a[0], c[2] - a[2]];
    let ad = [d[0] - a[0], d[2] - a[2]];
    let ca = [a[0] - c[0], a[2] - c[2]];
    let cb = [b[0] - c[0], b[2] - c[2]];
    cross(ab, ac) * cross(ab, ad) < 0.0 && cross(cd, ca) * cross(cd, cb) < 0.0
}

/// Native38FF10's missing member is synthesized only after computing the
/// three-member centroid. Source chooses the corresponding opposite midpoint.
fn surround_member_points(
    members: [Option<[f32; 3]>; 4],
    missing_pairs: [[u8; 2]; 4],
) -> Option<([f32; 3], [[f32; 3]; 4])> {
    let mut sum = [0.0; 3];
    let mut count = 0;
    let mut missing = None;
    let mut points = [[0.0; 3]; 4];
    for (index, member) in members.into_iter().enumerate() {
        if let Some(point) = member {
            points[index] = point;
            for axis in 0..3 {
                sum[axis] += point[axis];
            }
            count += 1;
        } else {
            missing = Some(index);
        }
    }
    if count < 3 {
        return None;
    }
    let reciprocal = 1.0 / count as f32;
    let centre = sum.map(|value| value * reciprocal);
    if count == 3 {
        let index = missing?;
        let [a, b] = missing_pairs[index].map(usize::from);
        points[index] = std::array::from_fn(|axis| (points[a][axis] + points[b][axis]) * 0.5);
    }
    Some((centre, points))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum VisualClassKind {
    RunLine,
    Sweat,
    AttackRun,
    Summon,
    GuardBarrier,
    SurroundArea,
}

/// Heap effect classes have their own identity, independently of their model
/// actor. Summon+14 is initialized to zero by USA3C065C and advances only from
/// the caller's real Process, not the general model or PRS task.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct VisualClass {
    pub kind: VisualClassKind,
    pub owner: ActorId,
    pub visual: Option<ActorId>,
    pub countdown: f32,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BattleVisualEffects {
    pub effects: BTreeMap<ActorId, VisualEffect>,
    /// USA39B440 appends task4 owners. Each task retires after its first Run.
    pub hitmark_rotation_tasks: Vec<ActorId>,
    pub classes: BTreeMap<u32, VisualClass>,
    pub next_class: u32,
}
impl BattleVisualEffects {
    pub fn retained_bytes(&self) -> usize {
        self.effects.len()
            * (std::mem::size_of::<(ActorId, VisualEffect)>() + 3 * std::mem::size_of::<usize>())
            + self.hitmark_rotation_tasks.capacity() * std::mem::size_of::<ActorId>()
            + self.classes.len()
                * (std::mem::size_of::<(u32, VisualClass)>() + 3 * std::mem::size_of::<usize>())
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(self.next_class);
        fold(self.classes.len() as u32);
        for (handle, class) in &self.classes {
            fold(*handle);
            fold(class.kind as u32);
            fold(u32::from(class.owner.index));
            fold(class.owner.generation);
            fold(u32::from(class.visual.is_some()));
            if let Some(actor) = class.visual {
                fold(u32::from(actor.index));
                fold(actor.generation);
            }
            fold(class.countdown.to_bits());
        }
        fold(self.hitmark_rotation_tasks.len() as u32);
        for actor in &self.hitmark_rotation_tasks {
            fold(u32::from(actor.index));
            fold(actor.generation);
        }
        fold(self.effects.len() as u32);
        for (actor, effect) in &self.effects {
            for id in [*actor, effect.owner] {
                fold(u32::from(id.index));
                fold(id.generation);
            }
            fold(u32::from(effect.synchronizer.is_some()));
            fold(u32::from(effect.surround_smoke_scale.is_some()));
            fold(u32::from(effect.formation_line_other.is_some()));
            if let Some(other) = effect.formation_line_other {
                fold(u32::from(other.index));
                fold(other.generation);
            }
            if let Some(scale) = effect.surround_smoke_scale {
                fold(scale.to_bits());
            }
            fold(u32::from(effect.surround_area.is_some()));
            if let Some(area) = &effect.surround_area {
                for member in area.members {
                    fold(u32::from(member.is_some()));
                    if let Some(member) = member {
                        fold(u32::from(member.index));
                        fold(member.generation);
                    }
                }
                for node in area.nodes {
                    fold(u32::from(node.is_some()));
                    if let Some(node) = node {
                        for byte in node {
                            fold(u32::from(byte));
                        }
                    }
                }
                for byte in area
                    .missing_pairs
                    .into_iter()
                    .flatten()
                    .chain(area.same_side_order)
                    .chain(area.other_side_order)
                {
                    fold(u32::from(byte));
                }
                fold(area.alpha.to_bits());
                fold(area.alpha_duration.to_bits());
            }
            if let Some(sync) = &effect.synchronizer {
                for link in [
                    sync.position,
                    sync.height,
                    sync.rotation,
                    sync.scale,
                    sync.offset_frame,
                ] {
                    fold(u32::from(link.is_some()));
                    if let Some(link) = link {
                        fold(u32::from(link.actor.index));
                        fold(link.actor.generation);
                        fold(u32::from(link.name.is_some()));
                        if let Some(name) = link.name {
                            for byte in name {
                                fold(u32::from(byte));
                            }
                        }
                    }
                }
                for value in sync
                    .offset
                    .into_iter()
                    .chain(sync.turn)
                    .chain(sync.scale_multiplier)
                {
                    fold(value.to_bits());
                }
                fold(u32::from(sync.ground_height));
                fold(u32::from(sync.root_links_only));
            }
        }
    }
}

impl World {
    /// USA293550 PlayCharacterEffect. This class uses animation slot3 and the
    /// ordinary handler render flags; CBtlCharaEffectBase uses slot0 instead.
    #[expect(
        clippy::too_many_arguments,
        reason = "Preserves the native effect operands and explicit script/RNG ownership."
    )]
    pub(crate) fn battle_play_character_effect_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut crate::interpreter::Interpreter>,
        descriptor: [u32; 4],
        position: [f32; 3],
        posture: Posture,
        scale: Option<[f32; 3]>,
        repeats: i32,
    ) -> io::Result<Option<ActorId>> {
        self.play_character_effect_at_speed(
            assets,
            interpreter,
            descriptor,
            position,
            posture,
            scale,
            repeats,
            1.0,
        )
    }

    /// PlayCharacterEffect's f12 operand, which 29370C passes to
    /// SwitchMotionDirect as the play speed. Every caller but the ground
    /// class's wading wake (295A48) passes 1.
    #[expect(
        clippy::too_many_arguments,
        reason = "Preserves the native effect operands and explicit script/RNG ownership."
    )]
    pub(crate) fn play_character_effect_at_speed(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
        descriptor: [u32; 4],
        position: [f32; 3],
        posture: Posture,
        scale: Option<[f32; 3]>,
        repeats: i32,
        play_speed: f32,
    ) -> io::Result<Option<ActorId>> {
        use crate::commands::{
            actor_semantics::{ActorRef, Call, ModellingSelector},
            request::RequestOrigin,
        };
        let [number, model, animation, motion] = descriptor;
        let model = u8::try_from(model).map_err(|_| {
            unsupported("character effect model selector exceeds native actor representation")
        })?;
        let animation = u16::try_from(animation)
            .map_err(|_| unsupported("character effect animation selector exceeds native u16"))?;
        let instance = self.actors.empty_variant(number, 1, 255)?;
        let reference = ActorRef {
            index: u16::MAX,
            number,
            variant: instance,
        };
        let origin = RequestOrigin {
            tick: self.tick,
            slot: 0,
            mode: 0,
            script: 0,
        };
        let mut id = None;
        for call in [
            Some(Call::CreateCharacter {
                number,
                variant: instance,
                mask: 255,
            }),
            Some(Call::LoadModelingData {
                actor: reference,
                modelling: ModellingSelector::Literal(model),
                second: 0,
                attach: false,
            }),
            (animation != 0).then_some(Call::LoadAnimationData {
                actor: reference,
                slot: 3,
                set: animation | 0x1400,
            }),
            Some(Call::AttachData {
                actor: reference,
                no_render: false,
            }),
        ]
        .into_iter()
        .flatten()
        {
            let result = self.apply_call_with_scripts(
                assets,
                origin,
                0x20,
                call,
                &mut id,
                None,
                interpreter.as_deref_mut(),
            );
            if !matches!(result, Ok(true)) {
                if let Some(id) = id {
                    self.battle_remove_visual_actor_with_scripts(
                        assets,
                        interpreter.as_deref_mut(),
                        id,
                    )?;
                }
                return result.map(|_| None);
            }
        }
        let Some(id) = id else { return Ok(None) };
        {
            let actor = self
                .actors
                .get_mut(id)
                .ok_or_else(|| io::Error::other("required battle visual actor disappeared"))?;
            actor.set_local_position(Vector3::new(position[0], position[1], position[2]));
            actor.set_local_posture(posture);
            actor.rotate.set_chara_posture(posture);
            actor.run_display_matrix();
        }
        if let Some(scale) = scale {
            self.battle_set_visual_node_transform(assets, id, &[0; 16], None, None, Some(scale))?;
        }
        if animation != 0 && motion != 0 {
            // PlayCharacterEffect293718 -> SwitchMotionDirect2BB590 calls
            // SetAnimation28E050. IsAnimOn28D760 checks this exact slot's
            // even Kods member before any request-ring or direct-status write.
            // An absent motion still leaves the model and native Life owner.
            let actor = self
                .actors
                .get(id)
                .ok_or_else(|| io::Error::other("required battle visual actor disappeared"))?;
            let present = match actor.animation.loaded_sources[3].as_ref() {
                Some(source) => {
                    let table = lycoris_formats::kods::Kods::parse(source, 0)?;
                    match usize::try_from(motion)
                        .ok()
                        .and_then(|motion| motion.checked_mul(2))
                    {
                        Some(member) if member < table.count => {
                            table.internal_address(member)?.is_some()
                        }
                        _ => false,
                    }
                }
                None => false,
            };
            if present {
                self.animation.park_direct(
                    &mut self.actors,
                    id,
                    AnimationRequest {
                        slot: 3,
                        index: motion,
                        behaviour: 1,
                        repeats,
                        play_speed,
                        ..Default::default()
                    },
                );
            } else if let Some(file) = actor.file {
                self.animation.note(
                    crate::animation_driver::AnimationDiagnostic::ClipRefusedAbsent {
                        actor: id,
                        address: ClipAddress {
                            disk: file.disk,
                            set: u32::from(animation | 0x1400),
                            index: motion,
                            slot: 3,
                        },
                    },
                );
            }
        }
        if repeats == 0 {
            let life = self.equipment_fades.life.ensure(id)?;
            life.flags |= 1;
            let identity = number | ((instance & 255) << 16);
            life.conditions.try_reserve(2).map_err(io::Error::other)?;
            life.conditions.extend(
                [1, 0x80].map(|flags| crate::life_controller::LifeCondition {
                    kind: 6,
                    subkind: 0,
                    flags,
                    value: identity,
                }),
            );
        }
        Ok(Some(id))
    }

    /// USA GuardCounter Initialize38E1D0 (vt15E7C0), immediately followed
    /// by base DeleteThis(true) at399CD8. The class itself is freed, while
    /// its actor/PRS and native end-motion Life conditions remain owned.
    pub(crate) fn battle_guard_counter_effect_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
        owner: ActorId,
    ) -> io::Result<()> {
        let Some(effect) = self.battle_make_visual_effect_with_scripts(
            assets,
            interpreter.as_deref_mut(),
            owner,
            0x1030,
            1,
            1,
        )?
        else {
            return Ok(());
        };
        if self.battle_visual_synchronize(assets, effect, [1, 4, 0, 1])? < 0 {
            return self.battle_remove_visual_actor_with_scripts(
                assets,
                interpreter.as_deref_mut(),
                effect,
            );
        }
        self.battle_visual_scale(assets, effect, 1)?;
        self.battle_visual_motion(effect, 1, 7, 0, 1.0)?;
        self.battle_visual_release_with_scripts(assets, interpreter, effect, true)
    }

    /// Action Process399494..399698 owns the actual sign-aura transition
    /// and its300-frame Volty Break restriction before the revival tail.
    pub(crate) fn battle_full_volty_aura_run_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut crate::interpreter::Interpreter>,
        owner: ActorId,
        sync: f32,
    ) -> io::Result<()> {
        let Some(character) = self.battle.character(owner) else {
            return Ok(());
        };
        let present = self
            .battle
            .plugins
            .get(&owner)
            .is_some_and(|plugin| plugin.full_volty_aura.is_some());
        let effect = character.action.full_volty_aura_request(
            crate::combat::action::FullVoltyAuraFacts {
                team: character.team,
                volty_percent: if character.volty_enabled {
                    character.volty.percent()
                } else {
                    0.0
                },
                ailment: character.ailment,
                present,
            },
        )?;
        if let Some(effect) = effect {
            self.battle_presentation_action_effect_with_scripts(
                assets,
                interpreter,
                owner,
                &effect,
            )?;
        }
        self.battle
            .character_mut(owner)
            .ok_or_else(|| io::Error::other("full Volty aura battle character disappeared"))?
            .action
            .advance_full_volty_cooldown(sync)
    }

    /// USA38DF80, vt15E760: genuine source actor4054 and PRS followed by
    /// the authored onset and loop requests. Failure retains no aura class.
    pub(crate) fn battle_start_full_volty_aura_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
        owner: ActorId,
    ) -> io::Result<()> {
        if self
            .battle
            .plugins
            .get(&owner)
            .is_none_or(|plugin| plugin.full_volty_aura.is_some())
        {
            return Ok(());
        }
        let Some(effect) = self.battle_make_visual_effect_with_scripts(
            assets,
            interpreter.as_deref_mut(),
            owner,
            0xfd6,
            1,
            1,
        )?
        else {
            return Ok(());
        };
        let initialized: io::Result<bool> = (|| {
            if self.battle_visual_synchronize(assets, effect, [1, 6, 1, 1])? < 0 {
                return Ok(false);
            }
            self.battle_visual_scale(assets, effect, 1)?;
            self.battle_visual_motion(effect, 1, 7, 0, 1.0)?;
            self.battle_visual_motion(effect, 2, 6, -1, 1.0)?;
            Ok(true)
        })();
        match initialized {
            Ok(true) => {
                self.battle
                    .plugins
                    .get_mut(&owner)
                    .ok_or_else(|| io::Error::other("full Volty aura plugin owner disappeared"))?
                    .full_volty_aura = Some(effect);
                self.battle
                    .character_mut(owner)
                    .ok_or_else(|| {
                        io::Error::other("full Volty aura battle character disappeared")
                    })?
                    .action
                    .full_volty_aura_created();
                Ok(())
            }
            Ok(false) => {
                self.battle_visual_release_with_scripts(assets, interpreter, effect, false)
            }
            Err(error) => {
                self.battle_visual_release_with_scripts(assets, interpreter, effect, false)?;
                Err(error)
            }
        }
    }

    /// USA38DEE0 requests a real20-frame alpha fade, then Release(true).
    /// Native animation/particle/AutoRate Life predicates determine retirement.
    pub(crate) fn battle_end_full_volty_aura_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut crate::interpreter::Interpreter>,
        owner: ActorId,
    ) -> io::Result<()> {
        let effect = self
            .battle
            .plugins
            .get(&owner)
            .and_then(|plugin| plugin.full_volty_aura);
        let Some(effect) = effect else {
            return Ok(());
        };
        self.battle_visual_alpha(assets, effect, 0.0, 20.0)?;
        self.battle_visual_release_with_scripts(assets, interpreter, effect, true)?;
        self.battle
            .plugins
            .get_mut(&owner)
            .ok_or_else(|| io::Error::other("full Volty aura plugin owner disappeared"))?
            .full_volty_aura = None;
        self.battle
            .character_mut(owner)
            .ok_or_else(|| io::Error::other("full Volty aura battle character disappeared"))?
            .action
            .full_volty_aura_deleted();
        Ok(())
    }

    /// Type0 is the endured/event heal; types1/2 select native cure motions4/3.
    pub(crate) fn battle_cure_effect_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
        owner: ActorId,
        kind: u8,
    ) -> io::Result<()> {
        let Some(effect) = self.battle_make_visual_effect_with_scripts(
            assets,
            interpreter.as_deref_mut(),
            owner,
            4043,
            1,
            1,
        )?
        else {
            return Ok(());
        };
        if self.battle_visual_synchronize(assets, effect, [1, 0, 0, 1])? < 0 {
            return self.battle_remove_visual_actor_with_scripts(
                assets,
                interpreter.as_deref_mut(),
                effect,
            );
        }
        self.battle_visual_scale(assets, effect, 1)?;
        self.battle_visual_motion(
            effect,
            match kind {
                1 => 4,
                2 => 3,
                _ => 1,
            },
            7,
            0,
            1.0,
        )?;
        // Native callers invoke DeleteThis(true) immediately after Initialize.
        self.battle_visual_release_with_scripts(assets, interpreter, effect, true)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Preserves the native effect operands and explicit script/RNG ownership."
    )]
    pub(crate) fn battle_hit_mark(
        &mut self,
        assets: &mut dyn EventAssets,
        attacker: ActorId,
        victim: ActorId,
        point: [f32; 3],
        direction: f32,
        character: u32,
        number: u32,
        random: &mut crate::rng::EngineRandom,
    ) -> io::Result<()> {
        self.battle_hit_mark_at(
            assets, None, attacker, victim, point, direction, character, number, random,
        )
    }
    #[expect(
        clippy::too_many_arguments,
        reason = "Preserves the native effect operands and explicit script/RNG ownership."
    )]
    pub(crate) fn battle_hit_mark_at(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut crate::interpreter::Interpreter>,
        _attacker: ActorId,
        _victim: ActorId,
        point: [f32; 3],
        direction: f32,
        character: u32,
        number: u32,
        _random: &mut crate::rng::EngineRandom,
    ) -> io::Result<()> {
        if character == 0 || number == 0 {
            return Ok(());
        }
        let descriptor = if character == u32::MAX {
            *self
                .battle
                .tables
                .as_ref()
                .and_then(|tables| tables.put_effect_descriptors.get(number as usize))
                .ok_or_else(|| {
                    unsupported("hitmark put-effect descriptor is unprepared or out of range")
                })?
        } else {
            [character, 1, 1, number]
        };
        let posture = Posture {
            pitch: 0.0,
            yaw: direction,
            roll: 0.0,
        };
        if let Some(effect) = self.battle_play_character_effect_with_scripts(
            assets,
            interpreter,
            descriptor,
            point,
            posture,
            None,
            0,
        )? {
            self.battle
                .visual_effects
                .hitmark_rotation_tasks
                .try_reserve(1)
                .map_err(io::Error::other)?;
            self.battle
                .visual_effects
                .hitmark_rotation_tasks
                .push(effect);
        }
        Ok(())
    }

    /// Task level4, once per enqueued native RandomRotate owner. SearchName
    /// gates each RNG draw; absent numbered nodes consume no draw.
    pub(crate) fn battle_run_hitmark_rotation_tasks(
        &mut self,
        assets: &mut dyn EventAssets,
        random: &mut crate::rng::EngineRandom,
    ) -> io::Result<()> {
        while let Some(actor) = self
            .battle
            .visual_effects
            .hitmark_rotation_tasks
            .first()
            .copied()
        {
            if let Some(entry) = self.actors.get(actor).filter(|actor| actor.data_attached) {
                let file = entry
                    .file
                    .ok_or_else(|| unsupported("hitmark task model file absent"))?;
                let Some(tree) = assets.actor_node_tree(file.disk, entry.modelling_selector)?
                else {
                    return Err(unsupported("hitmark task hierarchy unprepared"));
                };
                for index in 1..5 {
                    let mut name = [0; 16];
                    name[..14].copy_from_slice(format!("RandomRotate{index:02}").as_bytes());
                    let Some(node) = tree.0.iter().position(|candidate| *candidate == name) else {
                        continue;
                    };
                    let rotation = self
                        .actors
                        .get(actor)
                        .filter(|actor| actor.animation.applied.raw_name(node) == Some(name))
                        .and_then(|actor| actor.animation.applied.point(node))
                        .map_or(tree.1[node].rotation, |point| point.rotation);
                    let mut euler = crate::node_billboard::matrix_to_euler(
                        &crate::dynamics::quaternion_rows(rotation, [0.0; 3]),
                    );
                    euler[2] = hitmark_roll(random);
                    self.battle_set_visual_node_transform(
                        assets,
                        actor,
                        &name,
                        None,
                        Some(crate::dynamics::root_quaternion(euler)),
                        None,
                    )?;
                }
            }
            self.battle.visual_effects.hitmark_rotation_tasks.remove(0);
        }
        Ok(())
    }

    pub(crate) fn battle_additional_hit_mark(
        &mut self,
        assets: &mut dyn EventAssets,
        kind: u8,
        point: [f32; 3],
        direction: f32,
        victim: ActorId,
        random: &mut crate::rng::EngineRandom,
    ) -> io::Result<()> {
        self.battle_additional_hit_mark_with_scripts(
            assets, None, kind, point, direction, victim, random,
        )
    }
    #[expect(
        clippy::too_many_arguments,
        reason = "Preserves the native effect operands and explicit script/RNG ownership."
    )]
    pub(crate) fn battle_additional_hit_mark_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
        kind: u8,
        point: [f32; 3],
        direction: f32,
        victim: ActorId,
        _random: &mut crate::rng::EngineRandom,
    ) -> io::Result<()> {
        if kind == 1 {
            // FormationSurroundSmoke38D620, followed by DeleteThis(true).
            let Some(effect) = self.battle_make_visual_effect_with_scripts(
                assets,
                interpreter.as_deref_mut(),
                victim,
                4014,
                1,
                1,
            )?
            else {
                return Ok(());
            };
            let original = self
                .actors
                .get(effect)
                .and_then(|actor| actor.animation.applied.point(0))
                .map_or([1.0; 3], |point| point.scale);
            // NewSynchronizer38D4C0 measures owner scaling but restores the
            // actual effect root scale before installing the PRS subclass.
            let rate = self.battle_visual_scale(assets, effect, 1)?;
            self.battle_set_visual_node_transform(
                assets,
                effect,
                &[0; 16],
                None,
                None,
                Some(original),
            )?;
            self.battle
                .visual_effects
                .effects
                .get_mut(&effect)
                .ok_or_else(|| io::Error::other("required battle visual state disappeared"))?
                .surround_smoke_scale = Some((rate - 1.0) * 0.25 + 1.0);
            self.battle_visual_synchronize(assets, effect, [1, 4, 1, 1])?;
            self.battle_visual_scale(assets, effect, 1)?;
            self.battle_visual_motion(effect, 2, 7, 0, 1.0)?;
            self.battle_visual_release_with_scripts(assets, interpreter, effect, true)?;
        } else if kind == 2 {
            // 39D0C0 rotates [0,0,-100] in XZ, not in the vertical plane.
            let (sine, cosine) = crate::movement::sin_cos(direction);
            let position = [point[0] - 100.0 * sine, point[1], point[2] - 100.0 * cosine];
            let descriptor = self
                .battle
                .tables
                .as_ref()
                .ok_or_else(|| unsupported("additional hitmark descriptors unprepared"))?
                .put_effect_descriptors[1];
            if let Some(effect) = self.battle_play_character_effect_with_scripts(
                assets,
                interpreter,
                descriptor,
                position,
                Posture::from_yaw(direction),
                None,
                0,
            )? {
                self.battle
                    .visual_effects
                    .hitmark_rotation_tasks
                    .try_reserve(1)
                    .map_err(io::Error::other)?;
                self.battle
                    .visual_effects
                    .hitmark_rotation_tasks
                    .push(effect);
                self.battle_visual_colour(assets, effect, [0.9, 0.2, 0.1])?;
            }
        }
        Ok(())
    }

    fn battle_visual_colour(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        to: [f32; 3],
    ) -> io::Result<()> {
        use crate::commands::{
            actor_requests::{AutoRateAction, AutoRateChannel, AutoRatePlay, AutoRateValue},
            actor_semantics::{ActorRef, NodeName},
        };
        let Some(actor) = self.actors.get(id).filter(|actor| actor.data_attached) else {
            return Ok(());
        };
        let target = ActorRef {
            index: id.index,
            number: actor.number,
            variant: actor.packed,
        };
        self.apply_auto_rate(
            assets,
            target,
            &[AutoRateAction::Play(AutoRatePlay {
                channel: AutoRateChannel::ColorRate,
                with_child: true,
                flags: 14,
                mode: Some(1),
                duration: 0.0,
                from: None,
                to: AutoRateValue::Vector(Vector3::new(to[0], to[1], to[2])),
                palette: None,
                name: NodeName::None,
            })],
            None,
        )?;
        Ok(())
    }

    /// Native particle fields must receive the current SAF writes before a
    /// task4 subclass modifies them. Publication later observes this stamp.
    fn battle_visual_particle_writes(&mut self, effect: ActorId) {
        let Some(actor) = self.actors.get(effect) else {
            return;
        };
        for owner in self
            .actor_particle_owners
            .iter_mut()
            .filter(|owner| owner.actor == effect)
        {
            let serial = actor.animation.pose.sample_serial();
            if owner.particle_pose_sample == serial {
                continue;
            }
            if owner.track_clip != actor.animation.clip
                || owner.track_nodes.len() != actor.animation.pose.len()
            {
                owner.track_nodes = (0..actor.animation.pose.len())
                    .map(|track| {
                        let name = actor.animation.pose.raw_name(track);
                        owner
                            .names
                            .iter()
                            .position(|candidate| *candidate == name && candidate[0] != 0)
                            .and_then(|node| u32::try_from(node).ok())
                    })
                    .collect();
                owner.track_clip = actor.animation.clip;
            }
            if let Some(pack) = &owner.pack {
                for (slot, node) in pack.tree.iter().enumerate() {
                    let Some(emitter) = owner.emitters.get(slot).copied() else {
                        continue;
                    };
                    for write in actor.animation.pose.particle_writes() {
                        if owner.track_nodes.get(write.track).copied().flatten()
                            == u32::try_from(node.node_index).ok()
                        {
                            let _ = write.write.apply_to(&mut self.particles, emitter);
                        }
                    }
                }
            }
            owner.particle_pose_sample = serial;
        }
    }

    fn battle_surround_smoke_run(&mut self, effect: ActorId, rate: f32) {
        self.battle_visual_particle_writes(effect);
        for owner in self
            .actor_particle_owners
            .iter()
            .filter(|owner| owner.actor == effect)
        {
            let Some(pack) = &owner.pack else { continue };
            for (slot, node) in pack.tree.iter().enumerate() {
                if owner
                    .names
                    .get(node.node_index)
                    .is_none_or(|name| name != b"P_smoke01\0\0\0\0\0\0\0")
                {
                    continue;
                }
                if let Some(emitter) = owner
                    .emitters
                    .get(slot)
                    .and_then(|index| self.particles.emitters.get_mut(*index))
                {
                    // USA38FCD0 scales +380/+390/+3A0/+3B0. The owned scalar
                    // base/range projections are the consumers of these rows.
                    for value in emitter
                        .parameters
                        .scale
                        .iter_mut()
                        .chain(&mut emitter.parameters.scale_speed)
                    {
                        *value *= rate;
                    }
                }
            }
        }
    }

    /// MakeEffect38F560 uses a fresh ordinary actor, not a shared-resource clone
    /// and not a battle shell. The native base always calls model1; selectors
    /// here also serve the other qualified field-effect creation callers.
    pub(crate) fn battle_make_visual_effect_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
        owner: ActorId,
        number: u32,
        model_selector: u8,
        animation_selector: u16,
    ) -> io::Result<Option<ActorId>> {
        if number == 0 || self.actors.get(owner).is_none() {
            return Ok(None);
        }
        let instance = self.actors.empty_variant(number, 1, 0xff)?;
        let id = match self.actors.create(
            number,
            instance,
            placement::character_file(number, self.build),
            self.tick,
        )? {
            CreateOutcome::Created(id) => {
                self.equipment_character_created(id)?;
                self.stats.actors_created = self.stats.actors_created.saturating_add(1);
                id
            }
            CreateOutcome::Existing(id) => id,
            CreateOutcome::InvalidNumber | CreateOutcome::Full => return Ok(None),
        };
        let admitted = (|| {
            if self.load_shared_actor_model_with_scripts(
                assets,
                interpreter.as_deref_mut(),
                id,
                model_selector,
                0,
                false,
            )? < 0
            {
                return Ok(false);
            }
            if animation_selector != 0
                && !self.load_shared_actor_animation_with_scripts(
                    assets,
                    interpreter.as_deref_mut(),
                    id,
                    0,
                    animation_selector | 0x1400,
                )?
            {
                return Ok(false);
            }
            // Native AttachData asks for developed model pointers immediately.
            // An admitted read is not equivalent to a ready model.
            let key = crate::model_resources::Key {
                character: number as u16,
                selector: u16::from(model_selector),
            };
            if !self
                .model_resources
                .get_model(key)
                .is_ok_and(|model| model.file.data.is_some() && model.attributes.is_some())
            {
                return Ok(false);
            }
            self.attach_actor_model_handler_with_scripts(
                assets,
                interpreter.as_deref_mut(),
                id,
                false,
            )
        })();
        match admitted {
            Ok(true) => {
                let actor = self
                    .actors
                    .get_mut(id)
                    .ok_or_else(|| io::Error::other("required battle visual actor disappeared"))?;
                actor.render.differential_motion = false;
                actor.render.hierarchy_transform = false;
                self.battle.visual_effects.effects.insert(
                    id,
                    VisualEffect {
                        owner,
                        synchronizer: None,
                        surround_smoke_scale: None,
                        formation_line_other: None,
                        surround_area: None,
                    },
                );
                Ok(Some(id))
            }
            Ok(false) => {
                self.battle_remove_visual_actor_with_scripts(
                    assets,
                    interpreter.as_deref_mut(),
                    id,
                )?;
                Ok(None)
            }
            Err(error) => {
                self.battle_remove_visual_actor_with_scripts(assets, interpreter, id)?;
                Err(error)
            }
        }
    }

    pub(crate) fn battle_remove_visual_actor_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut crate::interpreter::Interpreter>,
        actor: ActorId,
    ) -> io::Result<()> {
        self.battle.visual_effects.effects.remove(&actor);
        if self.remove_actor_with_scripts(assets, interpreter, actor)? {
            self.stats.actors_removed = self.stats.actors_removed.saturating_add(1);
        }
        Ok(())
    }

    pub(crate) fn battle_visual_synchronizer_mut(
        &mut self,
        effect: ActorId,
    ) -> Option<&mut EffectSynchronizer> {
        self.battle
            .visual_effects
            .effects
            .get_mut(&effect)?
            .synchronizer
            .as_mut()
    }

    pub(crate) fn battle_set_visual_node_transform(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
        name: &[u8; 16],
        position: Option<[f32; 3]>,
        rotation: Option<[f32; 4]>,
        scale: Option<[f32; 3]>,
    ) -> io::Result<bool> {
        let Some(entry) = self.actors.get(actor) else {
            return Ok(false);
        };
        if !entry.data_attached {
            return Ok(false);
        }
        let Some(file) = entry.file else {
            return Err(unsupported("visual node has no selected model file"));
        };
        let selector = entry.modelling_selector;
        let Some(tree) = assets.actor_node_tree(file.disk, selector)? else {
            return Err(unsupported("visual node hierarchy is unprepared"));
        };
        let node = if name.iter().all(|byte| *byte == 0) {
            Some(0)
        } else {
            tree.0.iter().position(|candidate| candidate == name)
        };
        let Some(node) = node else {
            return Ok(false);
        };
        let entry = self
            .actors
            .get_mut(actor)
            .ok_or_else(|| io::Error::other("required battle visual actor disappeared"))?;
        entry.animation.applied.prepare_nodes(&tree.0, &tree.1)?;
        let changed =
            entry
                .animation
                .applied
                .set_node_transform(node as u32, position, rotation, scale);
        if changed {
            for graph in self
                .attach_graphs
                .iter_mut()
                .filter(|graph| graph.actor == actor)
            {
                graph.posed_this_run = false;
            }
        }
        Ok(changed)
    }

    fn battle_visual_node_matrix(
        &mut self,
        assets: &mut dyn EventAssets,
        node: VisualNode,
    ) -> io::Result<Option<Matrix>> {
        let Some(actor) = self.actors.get(node.actor) else {
            return Ok(None);
        };
        if !actor.data_attached {
            return Ok(None);
        }
        match node.name {
            None => Ok(Some(actor.hierarchy_root())),
            Some(name) => self.actor_node_matrix(assets, node.actor, &name),
        }
    }

    fn battle_visual_named_or_root(
        &mut self,
        assets: &mut dyn EventAssets,
        owner: ActorId,
        name: &[u8],
    ) -> io::Result<VisualNode> {
        let node = VisualNode::named(owner, name);
        Ok(if self.battle_visual_node_matrix(assets, node)?.is_some() {
            node
        } else {
            VisualNode::root(owner)
        })
    }

    pub(crate) fn battle_visual_synchronize(
        &mut self,
        assets: &mut dyn EventAssets,
        effect: ActorId,
        selectors: [u8; 4],
    ) -> io::Result<i32> {
        let Some(owner) = self
            .battle
            .visual_effects
            .effects
            .get(&effect)
            .map(|effect| effect.owner)
        else {
            return Ok(-1);
        };
        if self.actors.get(effect).is_none() {
            return Ok(-1);
        }
        let root = VisualNode::root(owner);
        let bip = self.battle_visual_named_or_root(assets, owner, b"Bip01")?;
        let look = self.battle_visual_named_or_root(assets, owner, b"LOOK")?;
        let walk = self.actors.get(owner).and_then(|actor| {
            actor
                .collision_present
                .then_some(actor.camera_walk)
                .flatten()
        });
        let mut sync = self
            .battle
            .visual_effects
            .effects
            .get(&effect)
            .and_then(|effect| effect.synchronizer.clone())
            .unwrap_or_default();
        let half = walk.map_or([0.0, 0.0, 0.0], |walk| {
            [walk.centre_x, -0.5 * walk.height, walk.centre_z]
        });
        let top = walk.map_or([0.0, 0.0, 0.0], |walk| {
            [walk.centre_x, -walk.height, walk.centre_z]
        });
        let mut bone = false;
        match selectors[0] {
            0 => sync.position = None,
            1 => sync.position = Some(root),
            2 => {
                sync.position = Some(bip);
                bone = true;
            }
            3 => {
                sync.position = Some(look);
                bone = true;
            }
            4 | 5 => {
                sync.position = Some(root);
                sync.offset[..3].copy_from_slice(if selectors[0] == 4 { &half } else { &top });
                sync.offset_frame = None;
            }
            _ => {}
        }
        match selectors[1] {
            0 => sync.height = None,
            1 => sync.height = Some(root),
            2 => {
                sync.height = Some(bip);
                bone = true;
            }
            3 => {
                sync.height = Some(look);
                bone = true;
            }
            4 | 5 => {
                sync.height = Some(root);
                sync.offset[3] = if selectors[1] == 4 { half[1] } else { top[1] };
            }
            6 => {
                sync.height = None;
                sync.ground_height = true;
            }
            _ => {}
        }
        for (selector, link) in [
            (selectors[2], &mut sync.rotation),
            (selectors[3], &mut sync.scale),
        ] {
            match selector {
                0 => *link = None,
                1 => *link = Some(root),
                2 => {
                    *link = Some(bip);
                    bone = true;
                }
                3 => {
                    *link = Some(look);
                    bone = true;
                }
                _ => {}
            }
        }
        sync.root_links_only = !bone;
        self.battle
            .visual_effects
            .effects
            .get_mut(&effect)
            .ok_or_else(|| io::Error::other("required battle visual state disappeared"))?
            .synchronizer = Some(sync);
        self.battle_visual_synchronize_run(assets, effect)?;
        Ok(0)
    }

    /// Each PRS task executes once in task order, plus immediate setter Runs.
    /// Caller retains this order relative to actor animation/publication.
    pub(crate) fn battle_visual_synchronize_run(
        &mut self,
        assets: &mut dyn EventAssets,
        effect: ActorId,
    ) -> io::Result<()> {
        let Some(sync) = self
            .battle
            .visual_effects
            .effects
            .get(&effect)
            .and_then(|effect| effect.synchronizer.clone())
        else {
            return Ok(());
        };
        let Some(actor) = self.actors.get(effect).filter(|actor| actor.data_attached) else {
            return Ok(());
        };
        let mut point = actor.local_position().as_array();
        if let Some(link) = sync.position
            && let Some(matrix) = self.battle_visual_node_matrix(assets, link)?
        {
            let offset = if let Some(frame) = sync.offset_frame {
                self.battle_visual_node_matrix(assets, frame)?
                    .map(|frame| transform_offset(&frame, sync.offset, false))
            } else {
                Some(transform_offset(&matrix, sync.offset, true))
            };
            if let Some(offset) = offset {
                point = offset;
                if sync.offset_frame.is_some() {
                    for axis in 0..3 {
                        point[axis] += matrix[axis][3];
                    }
                }
            }
        }
        if sync.ground_height {
            let map = self.map.data_map();
            let height = assets
                .native_ground_height(map, point)?
                .map(|height| height.height)
                .or(assets.ground_height(map, point)?.map(|hit| hit.height));
            point[1] = height
                .ok_or_else(|| unsupported("visual PRS ground-height source is unprepared"))?;
        } else if let Some(link) = sync.height
            && let Some(matrix) = self.battle_visual_node_matrix(assets, link)?
        {
            point[1] = matrix[1][3] + sync.offset[3];
        }
        let posture = if let Some(link) = sync.rotation {
            self.battle_visual_node_matrix(assets, link)?.map(|matrix| {
                let q = crate::dynamics::normalize(crate::dynamics::quaternion_multiply(
                    sync.turn,
                    quaternion_from_matrix(&matrix),
                ));
                crate::placement::Placement::from_matrix(&crate::dynamics::quaternion_rows(
                    q, [0.0; 3],
                ))
                .posture
            })
        } else {
            None
        };
        let scale = if let Some(link) = sync.scale {
            self.battle_visual_node_matrix(assets, link)?.map(|matrix| {
                std::array::from_fn(|column| {
                    // CBtlEffectPrsSynchronizer::Run 38E5C0..38E614: the
                    // VU0 micro 0xFE column lengths (micro code, its internal
                    // order not read; modelled as the VU0 lane length), mul.s.
                    ee::mul(
                        crate::vu0::length([
                            matrix[0][column],
                            matrix[1][column],
                            matrix[2][column],
                        ]),
                        sync.scale_multiplier[column],
                    )
                })
            })
        } else {
            None
        };
        if let Some(actor) = self.actors.get_mut(effect) {
            actor.set_local_position(Vector3::new(point[0], point[1], point[2]));
            if let Some(posture) = posture {
                actor.set_local_posture(posture);
                actor.rotate.set_chara_posture(posture);
            }
            actor.run_display_matrix();
        }
        if let Some(scale) = scale {
            self.battle_set_visual_node_transform(
                assets,
                effect,
                &[0; 16],
                None,
                None,
                Some(scale),
            )?;
        }
        if let Some(rate) = self
            .battle
            .visual_effects
            .effects
            .get(&effect)
            .and_then(|state| state.surround_smoke_scale)
        {
            self.battle_surround_smoke_run(effect, rate);
        }
        if let Some(other) = self
            .battle
            .visual_effects
            .effects
            .get(&effect)
            .and_then(|state| state.formation_line_other)
        {
            self.battle_formation_line_run(assets, effect, other)?;
        }
        if self
            .battle
            .visual_effects
            .effects
            .get(&effect)
            .is_some_and(|state| state.surround_area.is_some())
        {
            self.battle_surround_area_run(assets, effect)?;
        }
        Ok(())
    }

    /// USA38F8F0: the line follows its owner's root, but its height comes from
    /// the other character's ground effect and its yaw/length face that root.
    fn battle_formation_line_run(
        &mut self,
        assets: &mut dyn EventAssets,
        effect: ActorId,
        other: ActorId,
    ) -> io::Result<()> {
        let Some(actor) = self.actors.get(effect) else {
            return Ok(());
        };
        let mut position = actor.local_position();
        if self.actors.get(other).is_some_and(|actor| {
            actor.data_attached
                && actor.clone_of.is_none()
                && actor.attributes.is_some_and(|facts| facts.ground_effect)
        }) {
            position.y = self.battle_ground_effect_surface_height(assets, other, position)?;
        }
        let point = self
            .actors
            .get(other)
            .filter(|actor| actor.data_attached)
            .map_or([0.0; 3], |actor| actor.local_position().as_array());
        // 38F9D0..38F9E8: atan2f of the `sub.s` deltas point - root.
        let dx = ee::sub(point[0], position.x);
        let dz = ee::sub(point[2], position.z);
        let posture = Posture {
            pitch: 0.0,
            yaw: super::fall_ground::atan2f(dx, dz),
            roll: 0.0,
        };
        let actor = self
            .actors
            .get_mut(effect)
            .ok_or_else(|| io::Error::other("required battle visual actor disappeared"))?;
        actor.set_local_position(position);
        actor.set_local_posture(posture);
        actor.rotate.set_chara_posture(posture);
        actor.run_display_matrix();
        self.battle_set_visual_node_transform(
            assets,
            effect,
            &[0; 16],
            None,
            None,
            // 38FA30..38FA44: `sub.s` root - point, `mul.s`, `add.s`
            // x*x + z*z, `sqrt.s`.
            Some([
                1.0,
                1.0,
                formation_line_length(position.x, position.z, point),
            ]),
        )?;
        Ok(())
    }

    fn battle_visual_class_store(
        &mut self,
        kind: VisualClassKind,
        owner: ActorId,
        visual: ActorId,
    ) -> io::Result<u32> {
        let handle = self
            .battle
            .visual_effects
            .next_class
            .checked_add(1)
            .ok_or_else(|| unsupported("battle visual class handle exhausted"))?;
        self.battle.visual_effects.next_class = handle;
        self.battle.visual_effects.classes.insert(
            handle,
            VisualClass {
                kind,
                owner,
                visual: Some(visual),
                countdown: 0.0,
            },
        );
        Ok(handle)
    }

    fn battle_visual_alpha(
        &mut self,
        assets: &mut dyn EventAssets,
        visual: ActorId,
        alpha: f32,
        duration: f32,
    ) -> io::Result<()> {
        self.battle_visual_alpha_mode(assets, visual, alpha, duration, 1)
    }

    fn battle_visual_alpha_mode(
        &mut self,
        assets: &mut dyn EventAssets,
        visual: ActorId,
        alpha: f32,
        duration: f32,
        mode: u8,
    ) -> io::Result<()> {
        use crate::commands::{
            actor_requests::{AutoRateAction, AutoRateChannel, AutoRatePlay, AutoRateValue},
            actor_semantics::{ActorRef, NodeName},
        };
        let Some(actor) = self.actors.get(visual).filter(|actor| actor.data_attached) else {
            return Ok(());
        };
        let reference = ActorRef {
            index: visual.index,
            number: actor.number,
            variant: actor.packed,
        };
        self.apply_auto_rate(
            assets,
            reference,
            &[AutoRateAction::Play(AutoRatePlay {
                channel: AutoRateChannel::Transparent,
                with_child: true,
                flags: 14,
                mode: Some(mode),
                duration,
                from: Some(AutoRateValue::Scalar(-1.0)),
                to: AutoRateValue::Scalar(alpha),
                palette: None,
                name: NodeName::None,
            })],
            None,
        )?;
        Ok(())
    }

    /// Surround AddMemberEffect3C3F60 calls this only for the leader after
    /// cut-in. All four manager slots are already assigned at that boundary.
    pub(crate) fn battle_surround_area_create_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
        leader: ActorId,
        members: [Option<ActorId>; 4],
    ) -> io::Result<Option<u32>> {
        // These native strings and ordering rows are already retained from
        // the qualified USA overlay. Run never loads a research constant/file.
        let native = self
            .battle
            .tables
            .as_ref()
            .ok_or_else(|| unsupported("SurroundArea native source table is unprepared"))?
            .battle_window_native
            .clone();
        let span = |address: usize, count: usize| -> io::Result<&[u8]> {
            let offset = address.checked_sub(0x3f2cc0).ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "SurroundArea native address")
            })?;
            native.get(offset..offset + count).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "SurroundArea native table truncated",
                )
            })
        };
        let mut names = [[0; 16]; 4];
        for (index, name) in names.iter_mut().enumerate() {
            name.copy_from_slice(span(0x3f3338 + index * 16, 16)?);
        }
        let [a, b, c, d, e, f, g, h]: [u8; 8] = span(0x3f3378, 8)?.try_into().map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "SurroundArea pairing row is not eight bytes",
            )
        })?;
        let pairs = [[a, b], [c, d], [e, f], [g, h]];
        let same: [u8; 4] = span(0x3f3380, 4)?.try_into().map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "SurroundArea same-side row is not four bytes",
            )
        })?;
        let other: [u8; 4] = span(0x3f3388, 4)?.try_into().map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "SurroundArea other-side row is not four bytes",
            )
        })?;
        if pairs
            .into_iter()
            .flatten()
            .chain(same)
            .chain(other)
            .any(|index| index >= 4)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "SurroundArea ordering index exceeds four members",
            ));
        }
        let Some(visual) = self.battle_make_visual_effect_with_scripts(
            assets,
            interpreter.as_deref_mut(),
            leader,
            4293,
            1,
            0,
        )?
        else {
            return Ok(None);
        };
        let result = (|| {
            let mut nodes = [None; 4];
            for (index, name) in names.into_iter().enumerate() {
                if self.actor_node_index(assets, visual, &name)?.is_some() {
                    nodes[index] = Some(name);
                }
            }
            if nodes[0].is_none() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "SurroundArea first authored link node is absent (native dereferences it)",
                ));
            }
            self.battle_visual_alpha_mode(assets, visual, 0.0, 0.0, 0)?;
            self.battle
                .visual_effects
                .effects
                .get_mut(&visual)
                .ok_or_else(|| io::Error::other("required battle visual state disappeared"))?
                .surround_area = Some(SurroundAreaSynchronizer {
                members,
                nodes,
                missing_pairs: pairs,
                same_side_order: same,
                other_side_order: other,
                alpha: 0.0,
                alpha_duration: 0.0,
            });
            if self.battle_visual_synchronize(assets, visual, [0, 0, 1, 0])? < 0 {
                return Ok(None);
            }
            let team = self
                .battle
                .character(leader)
                .map_or(0, |character| character.team);
            self.battle_visual_colour(
                assets,
                visual,
                if team == 0 {
                    [f32::from_bits(0x3f19999a), 0.0, 0.0]
                } else {
                    [0.0, f32::from_bits(0x3e99999a), 1.0]
                },
            )?;
            self.battle_visual_class_store(VisualClassKind::SurroundArea, leader, visual)
                .map(Some)
        })();
        if !matches!(result, Ok(Some(_))) {
            self.battle_visual_release_with_scripts(assets, interpreter, visual, false)?;
        }
        result
    }

    /// Manager destructor3C4198 invokes DeleteThis(true), which fades alpha
    /// over six source sync units, then leaves the model to its real Life owner.
    pub(crate) fn battle_surround_area_delete_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut crate::interpreter::Interpreter>,
        handle: u32,
    ) -> io::Result<()> {
        self.battle_visual_class_delete(assets, interpreter, handle, true)
    }

    fn battle_surround_area_run(
        &mut self,
        assets: &mut dyn EventAssets,
        visual: ActorId,
    ) -> io::Result<()> {
        let Some(state) = self
            .battle
            .visual_effects
            .effects
            .get(&visual)
            .and_then(|state| state.surround_area.clone())
        else {
            return Ok(());
        };
        // CharacterRelease destroys this entire PRS task; DettachData does
        // not, because SetSynchronizer(0,0,1,0) sets root-links-only byte+71.
        let owner = self
            .battle
            .visual_effects
            .effects
            .get(&visual)
            .ok_or_else(|| io::Error::other("required battle visual state disappeared"))?
            .owner;
        if self.actors.get(owner).is_none()
            || state
                .members
                .into_iter()
                .flatten()
                .any(|id| self.actors.get(id).is_none())
        {
            let effect = self
                .battle
                .visual_effects
                .effects
                .get_mut(&visual)
                .ok_or_else(|| io::Error::other("required battle visual state disappeared"))?;
            effect.synchronizer = None;
            effect.surround_area = None;
            return Ok(());
        }
        let mut water = f32::MAX;
        let mut member_points = [None; 4];
        for (index, member) in state.members.into_iter().enumerate() {
            let Some(member) = member else {
                continue;
            };
            let actor = self
                .actors
                .get(member)
                .ok_or_else(|| io::Error::other("required battle visual actor disappeared"))?;
            let mut point = if actor.data_attached {
                actor.local_position().as_array()
            } else {
                [0.0; 3]
            };
            if water == f32::MAX
                && actor.data_attached
                && actor.clone_of.is_none()
                && actor.attributes.is_some_and(|facts| facts.ground_effect)
            {
                water = self.battle_ground_effect_surface_height(
                    assets,
                    member,
                    Vector3::new(point[0], point[1], point[2]),
                )?;
            }
            point[1] = water;
            member_points[index] = Some(point);
        }
        let Some((centre, points)) = surround_member_points(member_points, state.missing_pairs)
        else {
            return Ok(());
        };
        self.actors
            .get_mut(visual)
            .ok_or_else(|| io::Error::other("required battle visual actor disappeared"))?
            .set_local_position(Vector3::new(centre[0], centre[1], centre[2]));
        self.actors
            .get_mut(visual)
            .ok_or_else(|| io::Error::other("required battle visual actor disappeared"))?
            .run_display_matrix();
        let count = state.members.iter().flatten().count();
        let crossed = count == 4
            && (surround_lines_cross(points[0], points[1], points[2], points[3])
                || surround_lines_cross(points[0], points[2], points[1], points[3]));
        let (alpha, duration) = if crossed { (0.0, 0.0) } else { (1.0, 6.0) };
        if state.alpha != alpha || state.alpha_duration != duration {
            self.battle_visual_alpha_mode(assets, visual, alpha, duration, 0)?;
            let state = self
                .battle
                .visual_effects
                .effects
                .get_mut(&visual)
                .ok_or_else(|| io::Error::other("required battle visual state disappeared"))?
                .surround_area
                .as_mut()
                .ok_or_else(|| {
                    io::Error::other("required SurroundArea synchronizer disappeared")
                })?;
            state.alpha = alpha;
            state.alpha_duration = duration;
        }
        let first = state.nodes[0].ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "SurroundArea first authored link node is absent",
            )
        })?;
        let Some((graph, node, root)) = self.actor_node_index(assets, visual, &first)? else {
            return Ok(());
        };
        self.pose_attach_graph(graph, root)?;
        let parent = {
            let skeleton = self
                .attach_graphs
                .get_mut(graph)
                .and_then(|graph| graph.skeleton.as_mut())
                .ok_or_else(|| unsupported("SurroundArea posed hierarchy is unprepared"))?;
            let Some(parent) = skeleton.parent(node) else {
                return Ok(());
            };
            skeleton.world(parent as usize)
        };
        // VU0 callms5A is CMatrix::InverseMatrix1EB640, retaining full parent
        // scale/shear. Quaternion FromMatrix intentionally keeps that scale.
        let inverse = crate::particles::math::transpose(&crate::particles::math::inverse(
            &crate::particles::math::transpose(&parent),
        ));
        let parent_rotation = quaternion_from_matrix(&inverse);
        let same_side = surround_line_side(points[0], points[3], points[1])
            == surround_line_side(points[0], points[3], points[2]);
        let order = if same_side {
            state.same_side_order
        } else {
            state.other_side_order
        };
        for (index, point) in points.into_iter().enumerate() {
            let Some(name) = state.nodes[usize::from(order[index])] else {
                continue;
            };
            // SurroundArea Run 390454..39046C: atan2f of the `sub.s`
            // deltas centre - point.
            let yaw = super::fall_ground::atan2f(
                ee::sub(centre[0], point[0]),
                ee::sub(centre[2], point[2]),
            );
            let turn = crate::dynamics::root_quaternion([0.0, yaw, 0.0]);
            let rotation =
                normalize_quaternion(crate::dynamics::quaternion_multiply(turn, parent_rotation));
            let local = crate::dynamics::transform_point(&inverse, point);
            self.battle_set_visual_node_transform(
                assets,
                visual,
                &name,
                Some(local),
                Some(rotation),
                None,
            )?;
        }
        Ok(())
    }

    pub(crate) fn battle_navigator_effect_create_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
        kind: crate::combat::formation_navigation::NavigatorEffectKind,
        owner: ActorId,
        other: Option<ActorId>,
    ) -> io::Result<Option<u32>> {
        use crate::combat::formation_navigation::NavigatorEffectKind as K;
        let (number, links, class) = match kind {
            K::RunLine => (4233, [1, 0, 0, 0], VisualClassKind::RunLine),
            K::Sweat => (4232, [3, 5, 1, 1], VisualClassKind::Sweat),
            K::AttackRun => (4259, [1, 1, 1, 1], VisualClassKind::AttackRun),
        };
        if kind == K::RunLine && other.is_none_or(|actor| self.battle.character(actor).is_none()) {
            return Ok(None);
        }
        let Some(visual) = self.battle_make_visual_effect_with_scripts(
            assets,
            interpreter.as_deref_mut(),
            owner,
            number,
            1,
            1,
        )?
        else {
            return Ok(None);
        };
        let result = (|| {
            if kind == K::RunLine {
                self.battle
                    .visual_effects
                    .effects
                    .get_mut(&visual)
                    .ok_or_else(|| io::Error::other("required battle visual state disappeared"))?
                    .formation_line_other = other;
            }
            if self.battle_visual_synchronize(assets, visual, links)? < 0 {
                return Ok(None);
            }
            if kind != K::RunLine {
                self.battle_visual_scale(assets, visual, 1)?;
            }
            match kind {
                K::RunLine => {
                    self.battle_visual_motion(visual, 1, 7, -1, 1.0)?;
                    let team = self
                        .battle
                        .character(owner)
                        .map_or(0, |character| character.team);
                    self.battle_visual_colour(
                        assets,
                        visual,
                        if team == 0 {
                            [f32::from_bits(0x3f19999a), 0.0, 0.0]
                        } else {
                            [0.0, f32::from_bits(0x3e99999a), 1.0]
                        },
                    )?;
                }
                K::Sweat => {}
                K::AttackRun => self.battle_visual_motion(visual, 1, 7, 0, 1.0)?,
            }
            self.battle_visual_class_store(class, owner, visual)
                .map(Some)
        })();
        match result {
            Ok(Some(handle)) => Ok(Some(handle)),
            Ok(None) => {
                self.battle_visual_release_with_scripts(assets, interpreter, visual, false)?;
                Ok(None)
            }
            Err(error) => {
                self.battle_visual_release_with_scripts(assets, interpreter, visual, false)?;
                Err(error)
            }
        }
    }

    pub(crate) fn battle_navigator_effect_delete_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut crate::interpreter::Interpreter>,
        handle: u32,
    ) -> io::Result<()> {
        self.battle_visual_class_delete(assets, interpreter, handle, true)
    }

    fn battle_visual_class_delete(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut crate::interpreter::Interpreter>,
        handle: u32,
        finish: bool,
    ) -> io::Result<()> {
        let Some(class) = self.battle.visual_effects.classes.get(&handle).cloned() else {
            return Ok(());
        };
        if let Some(visual) = class
            .visual
            .filter(|actor| self.actors.get(*actor).is_some())
        {
            if finish {
                match class.kind {
                    VisualClassKind::RunLine => {
                        self.battle_visual_alpha(assets, visual, 0.0, 6.0)?
                    }
                    VisualClassKind::Sweat => self.battle_visual_motion(visual, 1, 7, 0, 1.0)?,
                    VisualClassKind::AttackRun => {
                        self.battle_visual_motion(visual, 2, 7, 0, 1.0)?
                    }
                    VisualClassKind::Summon => self.battle_visual_motion(visual, 3, 7, 0, 1.0)?,
                    VisualClassKind::GuardBarrier => {
                        self.battle_visual_alpha(assets, visual, 0.0, 15.0)?
                    }
                    VisualClassKind::SurroundArea => {
                        self.battle_visual_alpha(assets, visual, 0.0, 6.0)?
                    }
                }
            }
            self.battle_visual_release_with_scripts(assets, interpreter, visual, finish)?;
        }
        self.battle.visual_effects.classes.remove(&handle);
        Ok(())
    }

    pub(crate) fn battle_navigator_sweat_pulse(&mut self, owner: ActorId) -> io::Result<()> {
        self.battle_navigator_ground_pulse(owner)
    }

    fn battle_summon_effect_create(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
        owner: ActorId,
    ) -> io::Result<Option<u32>> {
        let Some(visual) = self.battle_make_visual_effect_with_scripts(
            assets,
            interpreter.as_deref_mut(),
            owner,
            4071,
            1,
            1,
        )?
        else {
            return Ok(None);
        };
        if self.battle_visual_synchronize(assets, visual, [1, 4, 1, 0])? < 0 {
            self.battle_visual_release_with_scripts(assets, interpreter, visual, false)?;
            return Ok(None);
        }
        self.battle_visual_scale(assets, visual, 1)?;
        self.battle_set_visual_node_transform(
            assets,
            visual,
            &[0; 16],
            None,
            None,
            Some([f32::from_bits(0x3f19999a), 1.5, f32::from_bits(0x3f19999a)]),
        )?;
        self.battle_visual_motion(visual, 2, 7, 0, 1.0)?;
        self.battle_visual_class_store(VisualClassKind::Summon, owner, visual)
            .map(Some)
    }

    fn battle_summon_effect_process(&mut self, handle: u32) -> io::Result<()> {
        let sync = self.battle.presentation.sync();
        let Some(class) = self.battle.visual_effects.classes.get_mut(&handle) else {
            return Ok(());
        };
        if class.kind != VisualClassKind::Summon {
            return Err(unsupported("summon effect handle has another class"));
        }
        class.countdown -= sync;
        let play = class.countdown <= 0.0;
        let owner = class.owner;
        if play {
            class.countdown += 8.0;
        }
        if play && self.actors.get(owner).is_some() {
            self.battle_play_se(
                owner,
                0,
                0x3a,
                0x80000000,
                audio::SeParams {
                    p5: 0,
                    p6: 0x40,
                    p7: 0x40,
                    p8: 0,
                },
            )?;
        }
        Ok(())
    }

    pub(crate) fn battle_formation_action_presentation_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
        command: &crate::combat::formation_actions::FormationActionCommand,
    ) -> io::Result<Option<crate::combat::formation_actions::FormationActionReply>> {
        use crate::combat::formation_actions::{
            FormationActionCommand as C, FormationActionReply as R, FormationTacticsEnd,
        };
        let reply = match *command {
            C::SummonEffect { actor } => {
                R::Controller(self.battle_summon_effect_create(assets, interpreter, actor)?)
            }
            C::DeleteSummonEffect { effect, finish } => {
                self.battle_visual_class_delete(assets, interpreter, effect, finish)?;
                R::None
            }
            C::ProcessSummonEffect { effect } => {
                self.battle_summon_effect_process(effect)?;
                R::None
            }
            C::TacticsEffect {
                owner,
                attack_type,
                character,
                sub_type,
            } => R::Actor(self.battle_make_tactics_effect_with_scripts(
                assets,
                interpreter,
                owner,
                attack_type,
                character,
                sub_type,
            )?),
            C::EndTactics { effect, mode } => {
                let Some(actor) = self.actors.get(effect) else {
                    return Ok(Some(R::None));
                };
                let character = actor.number as u16;
                let variant = (actor.packed & 255) as u16;
                let live = interpreter.as_deref_mut().ok_or_else(|| {
                    unsupported("formation effect script retirement requires global interpreter")
                })?;
                match mode {
                    FormationTacticsEnd::ArrowScript2 => {
                        let result = self.start_field_script(
                            assets,
                            live,
                            PendingScriptStart {
                                mode: 2,
                                script: 2,
                                character,
                                variant,
                            },
                        )?;
                        if result.slot.is_none() && self.actors.get(effect).is_some() {
                            self.battle_delete_character(assets, Some(live), effect, false)?;
                        }
                    }
                    FormationTacticsEnd::SquareStopScript1 => {
                        let query = crate::interpreter::SlotQuery {
                            character,
                            variant,
                            mode: Some(2),
                            script: Some(1),
                        };
                        if let Some(slot) =
                            crate::interpreter::search_script_slot(live.slots(), query, -1)
                        {
                            live.stop_script_slot(
                                &mut WorldHost {
                                    world: self,
                                    assets,
                                },
                                slot,
                            )?;
                        } else {
                            self.battle_delete_character(assets, Some(live), effect, false)?;
                        }
                    }
                }
                R::None
            }
            C::PutHitmark {
                kind,
                position,
                yaw,
                random_rotate,
            } => {
                let descriptor = *self
                    .battle
                    .tables
                    .as_ref()
                    .ok_or_else(|| unsupported("put-effect source table unprepared"))?
                    .put_effect_descriptors
                    .get(kind as usize)
                    .ok_or_else(|| unsupported("put-effect selector outside native seven rows"))?;
                // Arrow3C1E54 keeps this mark looping until StopHitmark.
                let actor = self.battle_play_character_effect_with_scripts(
                    assets,
                    interpreter,
                    descriptor,
                    position,
                    Posture {
                        pitch: 0.0,
                        yaw,
                        roll: 0.0,
                    },
                    None,
                    if kind == 6 { -1 } else { 0 },
                )?;
                if random_rotate && let Some(actor) = actor {
                    self.battle
                        .visual_effects
                        .hitmark_rotation_tasks
                        .try_reserve(1)
                        .map_err(io::Error::other)?;
                    self.battle
                        .visual_effects
                        .hitmark_rotation_tasks
                        .push(actor);
                }
                R::Actor(actor)
            }
            C::StopHitmark { effect } => {
                if let Some(actor) = self
                    .actors
                    .get(effect)
                    .filter(|actor| actor.anim.data_attached())
                {
                    // PlayCharacterEffect supplies direct motion only, so the
                    // saved-lasting word+ C0 is zero for these owned marks.
                    if actor.animation.field_lasting.is_some() {
                        return Err(unsupported(
                            "StopHitmark saved native direct motion is unqualified",
                        ));
                    }
                    let request = actor.anim.running().or_else(|| actor.anim.next_parked());
                    if let Some(request) = request {
                        self.animation.park_direct(
                            &mut self.actors,
                            effect,
                            AnimationRequest {
                                slot: request.slot,
                                index: request.index,
                                behaviour: 1,
                                repeats: 0,
                                play_speed: 1.0,
                                ..Default::default()
                            },
                        );
                    }
                }
                R::None
            }
            C::Shockwave {
                leader,
                owner,
                radius,
                attack_type,
                sub_type,
            } => {
                let position = self
                    .battle
                    .character(owner)
                    .ok_or_else(|| unsupported("shockwave owner absent"))?
                    .position;
                R::Actor(self.battle_make_shockwave_with_scripts(
                    assets,
                    interpreter,
                    leader,
                    owner,
                    position,
                    radius,
                    attack_type,
                    sub_type,
                )?)
            }
            _ => return Ok(None),
        };
        Ok(Some(reply))
    }

    pub(crate) fn battle_formation_presentation_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
        command: &crate::combat::formation::FormationCommand,
    ) -> io::Result<bool> {
        use crate::combat::formation::FormationCommand as C;
        match *command {
            C::StartCutIn {
                leader,
                effect_character,
                motion,
                sub_animation,
                sound,
                voice,
            } => {
                let actor = self.battle_play_character_effect_with_scripts(
                    assets,
                    interpreter.as_deref_mut(),
                    [effect_character, 1, 1, motion],
                    [0.0; 3],
                    Posture {
                        pitch: 0.0,
                        yaw: f32::from_bits(0x40490fdb),
                        roll: 0.0,
                    },
                    None,
                    0,
                )?;
                if let Some(actor) = actor {
                    self.animation.set_sub_animation(
                        &mut self.actors,
                        assets,
                        actor,
                        crate::complement::SubAnimationData {
                            index: sub_animation,
                            slot: 7,
                            behaviour: 7,
                            ..Default::default()
                        },
                    )?;
                }
                self.push_audio_request(audio::AudioRequestKind::SePlay {
                    bank: 0,
                    id: sound,
                    packed: 0x80000000,
                    positional: false,
                    spatial: None,
                    params: audio::SeParams {
                        p5: 0,
                        p6: 0x70,
                        p7: 0x40,
                        p8: 0,
                    },
                });
                if let Some(voice) = voice
                    && self.actors.get(leader.actor).is_some()
                {
                    self.battle_play_se(
                        leader.actor,
                        (-2i32) as u32,
                        voice,
                        0x80000000,
                        audio::SeParams {
                            p5: 0,
                            p6: 0x70,
                            p7: 0x40,
                            p8: 0,
                        },
                    )?;
                }
            }
            C::FinishPresentation { leader, forced, .. } => {
                if !forced {
                    let members = self
                        .battle
                        .formations
                        .manager(leader)
                        .ok_or_else(|| unsupported("formation finish member owner absent"))?
                        .members
                        .map(|member| member.map(|member| member.actor));
                    for member in members.into_iter().flatten() {
                        let (position, posture) = self
                            .actors
                            .get(member)
                            .filter(|actor| actor.data_attached)
                            .map_or(([0.0; 3], Posture::default()), |actor| {
                                (actor.local_position().as_array(), actor.local_posture())
                            });
                        self.battle_play_character_effect_with_scripts(
                            assets,
                            interpreter.as_deref_mut(),
                            [4235, 1, 1, 1],
                            position,
                            posture,
                            None,
                            0,
                        )?;
                    }
                    self.battle_play_character_effect_with_scripts(
                        assets,
                        interpreter.as_deref_mut(),
                        [4175, 1, 1, 6],
                        [0.0; 3],
                        Posture {
                            pitch: 0.0,
                            yaw: f32::from_bits(0x40490fdb),
                            roll: 0.0,
                        },
                        None,
                        0,
                    )?;
                    self.push_audio_request(audio::AudioRequestKind::SePlay {
                        bank: 0,
                        id: 0x7f,
                        packed: 0x80000000,
                        positional: false,
                        spatial: None,
                        params: audio::SeParams {
                            p5: 0,
                            p6: 0x70,
                            p7: 0x40,
                            p8: 0,
                        },
                    });
                }
            }
            C::CurePresentation { actor } => {
                self.battle_cure_effect_with_scripts(assets, interpreter, actor, 0)?
            }
            C::GuardBarrier { actor, active } => {
                if active {
                    let Some(visual) = self.battle_make_visual_effect_with_scripts(
                        assets,
                        interpreter.as_deref_mut(),
                        actor,
                        4236,
                        1,
                        1,
                    )?
                    else {
                        return Ok(true);
                    };
                    if self.battle_visual_synchronize(assets, visual, [1, 1, 1, 1])? < 0 {
                        self.battle_visual_release_with_scripts(
                            assets,
                            interpreter,
                            visual,
                            false,
                        )?;
                    } else {
                        self.battle_visual_motion(visual, 1, 7, -1, 1.0)?;
                        self.battle_visual_class_store(
                            VisualClassKind::GuardBarrier,
                            actor,
                            visual,
                        )?;
                    }
                } else {
                    let handles = self
                        .battle
                        .visual_effects
                        .classes
                        .iter()
                        .filter(|(_, class)| {
                            class.kind == VisualClassKind::GuardBarrier && class.owner == actor
                        })
                        .map(|(handle, _)| *handle)
                        .collect::<Vec<_>>();
                    for handle in handles {
                        self.battle_visual_class_delete(
                            assets,
                            interpreter.as_deref_mut(),
                            handle,
                            true,
                        )?;
                    }
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub(crate) fn battle_visual_scale(
        &mut self,
        assets: &mut dyn EventAssets,
        effect: ActorId,
        mode: u8,
    ) -> io::Result<f32> {
        let Some(owner) = self
            .battle
            .visual_effects
            .effects
            .get(&effect)
            .map(|effect| effect.owner)
        else {
            return Ok(1.0);
        };
        if mode == 0 || self.actors.get(effect).is_none() {
            return Ok(1.0);
        }
        let adjust = VisualNode::named(owner, b"AutoScaleAdjust");
        let name = adjust
            .name
            .ok_or_else(|| io::Error::other("AutoScaleAdjust node name is absent"))?;
        let average = if let Some((index, node, _)) = self.actor_node_index(assets, owner, &name)? {
            let node = node as u32;
            super::auto_rate_scale::prepare(&mut self.actors, assets, owner, self.tick, &[node])?;
            let values = super::auto_rate_scale::current(
                self.actors
                    .get(owner)
                    .ok_or_else(|| io::Error::other("required battle visual actor disappeared"))?,
                node,
                self.tick,
            )?;
            let _ = index;
            Some(((values[0] + values[1]) + values[2]) / 3.0)
        } else {
            None
        };
        let walk = self.actors.get(owner).and_then(|actor| {
            actor
                .collision_present
                .then_some(actor.camera_walk)
                .flatten()
        });
        let height = walk.map_or(10.0, |walk| walk.height);
        let radius = walk.map_or(10.0, |walk| {
            walk.radius * if walk.kind == 1 { 1.2 } else { 0.8 }
        });
        let rate = average.unwrap_or_else(|| match mode {
            2 => height / 170.0,
            3 => radius / 30.0,
            _ => (height / 170.0 + radius / 30.0) * 0.5,
        });
        if let Some(sync) = self.battle_visual_synchronizer_mut(effect) {
            sync.scale_multiplier = [rate, rate, rate, 1.0];
            self.battle_visual_synchronize_run(assets, effect)?;
        } else {
            self.battle_set_visual_node_transform(
                assets,
                effect,
                &[0; 16],
                None,
                None,
                Some([rate; 3]),
            )?;
        }
        Ok(rate)
    }

    pub(crate) fn battle_visual_motion(
        &mut self,
        effect: ActorId,
        number: u32,
        kind: u32,
        repeats: i32,
        speed: f32,
    ) -> io::Result<()> {
        if self.actors.get(effect).is_none() {
            return Ok(());
        }
        self.animation.park_direct(
            &mut self.actors,
            effect,
            AnimationRequest {
                index: number,
                behaviour: kind as u16,
                repeats,
                play_speed: speed,
                ..AnimationRequest::default()
            },
        );
        Ok(())
    }

    pub(crate) fn battle_visual_release_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut crate::interpreter::Interpreter>,
        effect: ActorId,
        finish_animation: bool,
    ) -> io::Result<()> {
        let Some(actor) = self.actors.get(effect) else {
            self.battle.visual_effects.effects.remove(&effect);
            return Ok(());
        };
        if !finish_animation || !self.battle.managers_present {
            return self.battle_remove_visual_actor_with_scripts(assets, interpreter, effect);
        }
        let identity = actor.number | ((actor.packed & 255) << 16);
        let life = self.equipment_fades.life.ensure(effect)?;
        life.flags |= 1;
        life.conditions.try_reserve(3).map_err(io::Error::other)?;
        life.conditions.extend([1, 0x80, 0x10].map(|flags| {
            crate::life_controller::LifeCondition {
                kind: 6,
                subkind: 0,
                flags,
                value: identity,
            }
        }));
        // The synchronizer keeps its task after the base releases its field
        // pointer. CharacterRelease later retires its tracked links.
        Ok(())
    }

    pub(crate) fn battle_ailment_visual_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
        owner: ActorId,
        control: &mut AilmentControl,
        op: AilmentOp,
    ) -> io::Result<bool> {
        match op {
            AilmentOp::MakeEffect { number, animation } => {
                if let Some(existing) = control.effect.filter(|id| self.actors.get(*id).is_some()) {
                    if self
                        .actors
                        .get(existing)
                        .is_some_and(|actor| actor.number == u32::from(number))
                    {
                        return Ok(true);
                    }
                    self.battle_visual_release_with_scripts(
                        assets,
                        interpreter.as_deref_mut(),
                        existing,
                        true,
                    )?;
                }
                control.effect = self.battle_make_visual_effect_with_scripts(
                    assets,
                    interpreter.as_deref_mut(),
                    owner,
                    u32::from(number),
                    1,
                    animation,
                )?;
            }
            AilmentOp::Synchronize(selectors) => {
                if let Some(effect) = control.effect {
                    self.battle_visual_synchronize(assets, effect, selectors)?;
                }
            }
            AilmentOp::Scale(mode) => {
                if let Some(effect) = control.effect {
                    self.battle_visual_scale(assets, effect, mode)?;
                }
            }
            AilmentOp::Motion {
                number,
                kind,
                repeats,
                speed,
            } => {
                if let Some(effect) = control.effect {
                    self.battle_visual_motion(effect, number, kind, repeats, speed)?;
                }
            }
            AilmentOp::ReleaseEffect { finish_animation } => {
                if let Some(effect) = control.effect.take() {
                    self.battle_visual_release_with_scripts(
                        assets,
                        interpreter,
                        effect,
                        finish_animation,
                    )?;
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub(crate) fn battle_run_visual_synchronizers(
        &mut self,
        assets: &mut dyn EventAssets,
    ) -> io::Result<()> {
        let actors: Vec<_> = self.battle.visual_effects.effects.keys().copied().collect();
        for effect in actors {
            let Some(state) = self.battle.visual_effects.effects.get(&effect) else {
                continue;
            };
            if self.actors.get(effect).is_none() || self.actors.get(state.owner).is_none() {
                self.battle.visual_effects.effects.remove(&effect);
                continue;
            }
            if state
                .synchronizer
                .as_ref()
                .is_some_and(|sync| !sync.root_links_only)
                && self
                    .actors
                    .get(state.owner)
                    .is_some_and(|actor| !actor.data_attached)
            {
                self.battle
                    .visual_effects
                    .effects
                    .get_mut(&effect)
                    .ok_or_else(|| io::Error::other("required battle visual state disappeared"))?
                    .synchronizer = None;
            }
            self.battle_visual_synchronize_run(assets, effect)?;
        }
        Ok(())
    }

    /// USA38FB10: model detach retires a PRS task only when it has bone links.
    /// The tracked list includes the effect, owner, Line's other actor, and
    /// Surround's snapshotted members. Root-only tasks survive this event.
    pub(super) fn battle_visual_character_detached(&mut self, actor: ActorId, flags: u32) {
        if flags & 1 == 0 {
            return;
        }
        for (visual, state) in &mut self.battle.visual_effects.effects {
            if state
                .synchronizer
                .as_ref()
                .is_some_and(|sync| !sync.root_links_only)
                && state.tracks_actor(*visual, actor)
            {
                state.retire_synchronizer();
            }
        }
    }

    /// USA38FB90 retires the entire PRS on any tracked CharacterRelease.
    /// Base38CE90 separately clears the heap class's effect-character pointer.
    /// Neither callback deletes the surviving model or fabricates Life.
    pub(super) fn battle_visual_character_released(&mut self, actor: ActorId) {
        self.battle.visual_effects.effects.retain(|visual, state| {
            if *visual == actor {
                return false;
            }
            if state.tracks_actor(*visual, actor) {
                state.retire_synchronizer();
            }
            true
        });
        for class in self.battle.visual_effects.classes.values_mut() {
            if class.visual == Some(actor) {
                class.visual = None;
            }
        }
        for control in self.battle.ailments.values_mut() {
            if control.effect == Some(actor) {
                control.effect = None;
            }
        }
    }
}

fn transform_offset(matrix: &Matrix, offset: [f32; 4], position: bool) -> [f32; 3] {
    std::array::from_fn(|row| {
        ((matrix[row][0] * offset[0] + matrix[row][1] * offset[1]) + matrix[row][2] * offset[2])
            + if position { matrix[row][3] } else { 0.0 }
    })
}

pub(super) fn normalize_quaternion(value: [f32; 4]) -> [f32; 4] {
    crate::dynamics::normalize(value)
}

/// Shared USA1E8720 owner; camera capture and PRS use the same matrix convention.
pub(super) fn quaternion_from_matrix(matrix: &Matrix) -> [f32; 4] {
    crate::dynamics::quaternion_from_matrix(matrix)
}

#[cfg(test)]
#[path = "../../tests/unit/world/battle_visual_effects.rs"]
mod tests;
