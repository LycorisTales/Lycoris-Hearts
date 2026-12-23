//! Mod feature `kh2-combo`'s attack effects while Jack's KH2 attacks play.
//!
//! A caster starts on its motion's tick and runs until its effect finishes;
//! a landed hit starts its spark where it struck.
//! Each Run its bone is read from the pose the display shows (once, for rows
//! that place the effect only at its start), the effect runs one field (it
//! steps every second Run) and its draws become world-space strips like the
//! weapon trail's.
//!
//! The running effects are purely visual: clones keep them, snapshots and
//! digests leave them out, so a restored state starts without them.
use super::super::{EventAssets, World};
use crate::{
    actors::ActorId,
    animation_driver::TRACK_NAME_BYTES,
    combat::kh2_casters::{Attach, CasterEffects, SCALE, Table, attach, caster},
    combat::kh2_magic::SpellEffect,
    combat::kh2_trail::kh2_effects::{
        self, DrawRequest, Instance, PaxElement, Scene, Tex0,
        hit::{self, HitRandom},
        math::{self as fx_math, Mat4},
        screen::{FrameSource, ScreenDraw},
        shape::ShapeDraw,
    },
    tail_effects::{TailDraw, TailTexture, TailVertex},
};
use std::collections::BTreeMap;
use std::io;
use std::sync::Arc;

/// Registration of the first effect draw: just under the trail's.
const DRAW_SERIAL: u64 = 0x7fff_f000;
/// Draw registrations the effects may take.
const DRAW_SLOTS: u64 = 0xeff;
/// Fields (1/60 s) one Run lasts; an effect steps every second one.
pub(super) const FIELDS_PER_RUN: f32 = 1.0;

#[derive(Debug, Clone)]
struct Running {
    instance: Instance,
    table: Table,
    dpd: usize,
    row: PaxElement,
    attach: Attach,
    /// The character whose bone it follows; `None` for Jack.
    owner: Option<ActorId>,
    /// The effect's world once placed, for rows that place it only at start.
    placed: Option<Mat4>,
    /// The bone as last read, which the next update places a following
    /// row from.
    bone: Option<Mat4>,
    /// The picture of spell effect `handle` (its state is the battle's);
    /// `None` for the attacks' own effects.
    spell: Option<u32>,
}

/// The attack effects running for Jack and their draws.
#[derive(Debug, Clone, Default)]
pub struct Kh2Casters {
    running: Vec<Running>,
    /// The owner and the displayed map the running effects belong to.
    owner: Option<(ActorId, Option<u32>)>,
    /// The motion and tick whose casters were last started.
    last: Option<(usize, u16)>,
    /// Images by table, DPD and TEX0, `None` when nothing loaded matches.
    textures: BTreeMap<(Table, usize, u64, bool), Option<Arc<TailTexture>>>,
    draws: Vec<TailDraw>,
    /// The word the sparks' random spread steps.
    random: HitRandom,
    /// A cast is under way or a running effect samples the frame on display,
    /// so each finished frame is kept for the next one to sample.
    frame_history: bool,
}

/// Visual only: never part of the game state's equality.
impl PartialEq for Kh2Casters {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Kh2Casters {
    pub fn draws(&self) -> &[TailDraw] {
        &self.draws
    }

    pub fn frame_history(&self) -> bool {
        self.frame_history
    }

    pub fn retained_bytes(&self) -> usize {
        self.draws
            .iter()
            .map(|draw| std::mem::size_of::<TailDraw>() + draw.retained_bytes())
            .sum::<usize>()
            + self
                .textures
                .values()
                .flatten()
                .map(|texture| texture.retained_bytes())
                .sum::<usize>()
    }

    fn clear(&mut self) {
        self.running.clear();
        self.owner = None;
        self.last = None;
        self.draws.clear();
        self.frame_history = false;
    }
}

/// The bone an update places from: this update's on the first, else the one
/// the update before read. `last` then keeps this update's read.
fn bind_bone(first: bool, last: &mut Option<Mat4>, current: Option<Mat4>) -> Option<Mat4> {
    let previous = *last;
    if current.is_some() {
        *last = current;
    }
    if first { *last } else { previous }
}

/// KH2's axes at the weapon tip from the weapon node's (x, y, z): the
/// tip point sits on the grip bone's −x (the keychain hangs at +x) and
/// Jack's blade runs along −Y, so KH2's x is Jack's +Y; y and z complete a
/// right-handed set.
fn weapon_tip_axes([x, y, z]: [[f32; 3]; 3]) -> [[f32; 3]; 3] {
    [y, x.map(|v| -v), z]
}

/// The node name, NUL padded.
fn node_name(text: &str) -> [u8; TRACK_NAME_BYTES] {
    let mut name = [0u8; TRACK_NAME_BYTES];
    let n = text.len().min(TRACK_NAME_BYTES);
    name[..n].copy_from_slice(&text.as_bytes()[..n]);
    name
}

fn unit(v: [f32; 3]) -> [f32; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if l > 0.0 { v.map(|x| x / l) } else { v }
}

/// KH2's world units to Jack's (the axes agree).
fn to_jack() -> Mat4 {
    [
        [SCALE, 0.0, 0.0, 0.0],
        [0.0, SCALE, 0.0, 0.0],
        [0.0, 0.0, SCALE, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

/// A bone matrix in KH2's units from its axes and position in Jack's world.
fn bone_kh2(axes: [[f32; 3]; 3], position: [f32; 3]) -> Mat4 {
    let row = |v: [f32; 3]| {
        let f = unit(v);
        [f[0], f[1], f[2], 0.0]
    };
    let p = position.map(|x| x / SCALE);
    [
        row(axes[0]),
        row(axes[1]),
        row(axes[2]),
        [p[0], p[1], p[2], 1.0],
    ]
}

/// World to view from the camera's world (axes in columns 0..2: right,
/// down, forward; the eye in column 3).
fn view_of(world: &[[f32; 4]; 4]) -> Mat4 {
    let mut v = fx_math::IDENTITY;
    for i in 0..3 {
        for j in 0..3 {
            v[i][j] = world[i][j];
        }
    }
    for j in 0..3 {
        v[3][j] = -(0..3).map(|i| world[i][3] * world[i][j]).sum::<f32>();
    }
    v
}

/// View to world for the same camera.
fn from_view(world: &[[f32; 4]; 4], p: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|i| {
        world[i][3] + world[i][0] * p[0] + world[i][1] * p[1] + world[i][2] * p[2]
    })
}

/// The GS ALPHA setting's slot in the transparent alpha table.
fn transparent_mode(alpha: u64) -> Option<u8> {
    const TABLE: [u8; 12] = [
        0x00, 0x48, 0x44, 0x42, 0x49, 0x46, 0x09, 0x06, 0x54, 0x58, 0x52, 0x88,
    ];
    let low = (alpha & 0xff) as u8;
    TABLE
        .iter()
        .skip(1)
        .position(|&entry| entry == low)
        .map(|index| index as u8 + 1)
}

/// TEX0 bits a lookup depends on.
fn tex0_key(t: &Tex0) -> u64 {
    // TBP, TBW, PSM, TW, TH; CBP, CSM.
    t.raw & 0x0000_7fff_ffff_ffff | (t.csm as u64) << 55
}

impl World {
    /// The world matrix (column vectors) of node `name` of `id`'s pose this Run.
    fn kh2_caster_node(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        name: &[u8; TRACK_NAME_BYTES],
    ) -> io::Result<Option<crate::dynamics::Matrix>> {
        let Some(actor) = self.actors.get(id).filter(|actor| actor.data_attached) else {
            return Ok(None);
        };
        let root = actor.hierarchy_root();
        let Some(graph) = self.attach_graph(assets, id)? else {
            return Ok(None);
        };
        let Some(node) = self.attach_graphs[graph]
            .names
            .iter()
            .position(|candidate| candidate == name)
        else {
            return Ok(None);
        };
        self.attach_graphs[graph].posed_this_run = false;
        self.pose_attach_graph(graph, root)?;
        let Some(skeleton) = self.attach_graphs[graph].skeleton.as_mut() else {
            return Ok(None);
        };
        if node >= skeleton.nodes() {
            return Ok(None);
        }
        Ok(Some(skeleton.render_world(node)))
    }

    /// Sora's bone `attach` as Jack's pose stands in for it, in KH2's frame.
    pub(crate) fn kh2_caster_bone(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        attach: Attach,
    ) -> io::Result<Option<Mat4>> {
        let column = |m: &crate::dynamics::Matrix, c: usize| [m[0][c], m[1][c], m[2][c]];
        let (name, weapon) = match attach {
            Attach::Root | Attach::Point(_) => (node_name("Root"), None),
            Attach::Node(name) => (node_name(name), None),
            Attach::WeaponTip => {
                let Some((model, number)) = self.kh2_trail_weapon(id) else {
                    return Ok(None);
                };
                let tip = self
                    .kh2_combo
                    .as_deref()
                    .and_then(crate::combat::kh2_trail::of)
                    .and_then(|trail| trail.blades.get(&model).copied())
                    .unwrap_or(0.0);
                (node_name(&format!("Weapon{number:02}")), Some(tip))
            }
        };
        let Some(m) = self.kh2_caster_node(assets, id, &name)? else {
            return Ok(None);
        };
        let (x, y, z) = (column(&m, 0), column(&m, 1), column(&m, 2));
        let p = column(&m, 3);
        let matrix = match (attach, weapon) {
            (Attach::Root, _) => bone_kh2([x, y, z], p),
            (Attach::Point(bone), _) => {
                return Ok(self.kh2_body_point(id, bone, bone_kh2([x, y, z], p)));
            }
            (_, Some(tip)) => {
                let end = std::array::from_fn(|i| p[i] - tip * y[i]);
                bone_kh2(weapon_tip_axes([x, y, z]), end)
            }
            _ => bone_kh2([x, y, z], p),
        };
        Ok(matrix
            .iter()
            .flatten()
            .all(|v| v.is_finite())
            .then_some(matrix))
    }

    /// One Run of the attack effects: start the casters of the tick the
    /// combo processed, place and tick every running effect.
    pub(super) fn run_kh2_casters(&mut self, assets: &mut dyn EventAssets) -> io::Result<()> {
        if self.in_game_pause.last_mask != 0 {
            return Ok(());
        }
        let data = self.kh2_combo.clone();
        let casters = data.as_deref().and_then(crate::combat::kh2_casters::of);
        let owner = self.kh2_caster_owner();
        let (Some(casters), Some(id)) = (casters, owner) else {
            self.tails.kh2_casters.clear();
            return Ok(());
        };
        let Some(effects) = casters.effects.clone() else {
            self.tails.kh2_casters.clear();
            return Ok(());
        };
        self.kh2_casters_own(id);
        let now = self
            .battle
            .plugins
            .get(&id)
            .and_then(|plugin| plugin.kh2_combo.as_ref())
            .and_then(|state| {
                (state.defend == 0 && state.tick > 0)
                    .then(|| state.motion.map(|m| (usize::from(m), state.tick - 1)))
                    .flatten()
            });
        if now != self.tails.kh2_casters.last {
            self.tails.kh2_casters.last = now;
            if let Some((motion, tick)) = now {
                for caster_id in casters.starting(motion, tick).collect::<Vec<_>>() {
                    self.kh2_start_caster(&effects, caster_id);
                }
            }
        }
        // The spell effects follow the battle's own record of them: a
        // picture whose effect is gone goes, and one missing (after a
        // restore) is rebuilt by stepping it as far as the record says.
        let mut logical = self
            .battle
            .plugins
            .get_mut(&id)
            .and_then(|plugin| plugin.kh2_magic.as_mut())
            .map(|spells| std::mem::take(&mut spells.effects))
            .unwrap_or_default();
        self.tails.kh2_casters.running.retain(|run| {
            run.spell
                .is_none_or(|h| logical.iter().any(|e| e.handle == h))
        });
        for effect in &logical {
            let pictured = self
                .tails
                .kh2_casters
                .running
                .iter()
                .any(|run| run.spell == Some(effect.handle));
            if !pictured && let Some(run) = rebuild_spell_effect(&effects, effect) {
                self.tails.kh2_casters.running.push(run);
            }
        }
        // A spell's effects start during its cast, so the frame before a
        // sampling effect's first draw is kept too.
        let casting = self
            .kh2_spells(id)
            .is_some_and(|spells| spells.cast.is_some());
        self.tails.kh2_casters.frame_history = casting
            || self
                .tails
                .kh2_casters
                .running
                .iter()
                .any(|run| kh2_effects::screen::reads_frame(run.instance.pdt()));
        if self.tails.kh2_casters.running.is_empty() {
            self.tails.kh2_casters.draws.clear();
            self.kh2_put_effects(id, logical);
            return Ok(());
        }
        // The effects step without a camera too; only their draws need one.
        let camera = self.camera_system.frame.as_ref().map(|frame| frame.world);
        let view = camera.as_ref().map_or(fx_math::IDENTITY, view_of);
        let halted = self
            .actors
            .get(id)
            .is_some_and(|actor| actor.halt_mask != 0);
        let mut running = std::mem::take(&mut self.tails.kh2_casters.running);
        let mut kept = Vec::with_capacity(running.len());
        let mut sounds = Vec::new();
        let mut gone = Vec::new();
        for mut run in running.drain(..) {
            let follow = run.row.flags & caster::FOLLOW != 0;
            let once = run.row.flags & caster::PLACE_ONCE != 0;
            let mut effect = run
                .spell
                .and_then(|handle| logical.iter_mut().find(|e| e.handle == handle));
            let free = effect.as_ref().and_then(|e| e.free);
            let (mut placed, mut last_bone) = match effect.as_ref() {
                Some(e) => (e.placed, e.bone),
                None => (run.placed, run.bone),
            };
            // The first update reads the bone and places the effect; a
            // following row then places it from the bone read the update
            // before, and reads the bone again for the next. An effect with
            // no owner stands where its own place says.
            let world = match (free, placed) {
                (Some((position, angle, scale)), _) => {
                    caster::placed(position, angle, scale, &run.instance.pdt().header)
                }
                (None, Some(world)) if once || !follow => Some(world),
                (None, before) => {
                    let owner = run.owner.unwrap_or(id);
                    let current = self.kh2_caster_bone(assets, owner, run.attach)?;
                    let bone = bind_bone(before.is_none(), &mut last_bone, current);
                    match bone {
                        Some(bone) => {
                            if let Some(e) = effect.as_mut() {
                                let t = run.row.translation;
                                let p = fx_math::apply(&bone, &[t[0], t[1], t[2], 1.0]);
                                e.bound = Some([p[0], p[1], p[2]]);
                            }
                            caster::effect_world(&bone, &run.row, &run.instance.pdt().header)
                        }
                        None => before,
                    }
                }
            };
            let Some(world) = world else {
                gone.extend(run.spell);
                continue;
            };
            placed = Some(world);
            let stopped = halted;
            if let Some(e) = effect.as_mut() {
                e.placed = placed;
                e.bone = last_bone;
                if let Some((clip, wait)) = e.sound.as_mut() {
                    *wait -= FIELDS_PER_RUN;
                    if *wait <= 0.0 {
                        sounds.push((*clip, e.place()));
                        e.sound = None;
                    }
                }
                if let Some((fade, rate)) = e.fade.as_mut() {
                    *fade += *rate * FIELDS_PER_RUN;
                    run.instance.colour[3] = fade.max(0.0);
                    if *fade <= 0.0 {
                        gone.push(e.handle);
                        continue;
                    }
                }
                if e.ending_by(e.runs) {
                    run.instance.end();
                }
                e.stepped(stopped);
            } else {
                run.placed = placed;
                run.bone = last_bone;
            }
            run.instance.stopped = stopped;
            run.instance.set_scene(&Scene {
                world: fx_math::mul(&to_jack(), &world),
                view,
                proj: fx_math::IDENTITY,
            });
            if run.instance.run_fields(FIELDS_PER_RUN, true) {
                gone.extend(run.spell);
            } else {
                kept.push(run);
            }
        }
        logical.retain(|e| !gone.contains(&e.handle));
        self.kh2_put_effects(id, logical);
        self.tails.kh2_casters.running = kept;
        for (clip, at) in sounds {
            self.kh2_magic_sound(id, clip, at);
        }
        // An effect leaves the picture while its owner is hidden; it keeps
        // running.
        let hidden: Vec<bool> = self
            .tails
            .kh2_casters
            .running
            .iter()
            .map(|run| {
                self.actors
                    .get(run.owner.unwrap_or(id))
                    .is_some_and(|actor| actor.data_attached && actor.render.no_render)
            })
            .collect();
        let casters = &mut self.tails.kh2_casters;
        let mut draws = std::mem::take(&mut casters.draws);
        draws.clear();
        let Some(camera) = camera else {
            casters.draws = draws;
            return Ok(());
        };
        for (run, _) in casters.running.iter().zip(&hidden).filter(|(_, h)| !**h) {
            // An effect's consecutive pieces in one state join one strip, so
            // its own draw order holds; effects never join each other.
            let batch = draws.len();
            for request in run.instance.draws() {
                match request {
                    DrawRequest::Shape(shape) => {
                        shape_draws(
                            &mut draws,
                            batch,
                            &mut casters.textures,
                            &effects,
                            (run.table, run.dpd),
                            shape,
                            &camera,
                            id,
                        );
                    }
                    DrawRequest::Model(model) => {
                        let Some(mode) = transparent_mode(model.alpha.alpha) else {
                            continue;
                        };
                        for group in &model.groups {
                            let Some(texture) = lookup_texture(
                                &mut casters.textures,
                                &effects,
                                (run.table, run.dpd),
                                group.tex0.as_ref(),
                                !model.repeat,
                            ) else {
                                continue;
                            };
                            let corner = |v: &kh2_effects::Vertex| TailVertex {
                                position: if model.view_space {
                                    from_view(&camera, v.position)
                                } else {
                                    v.position
                                },
                                uv: v.uv,
                                rgba: v.rgba,
                            };
                            let mut vertices = Vec::with_capacity(group.vertices.len() * 4 / 3 + 4);
                            match group.topology {
                                kh2_effects::Topology::Quads => {
                                    vertices.extend(group.vertices.iter().map(corner));
                                }
                                kh2_effects::Topology::Triangles => {
                                    for t in group.vertices.as_chunks::<3>().0 {
                                        vertices.extend([
                                            corner(&t[0]),
                                            corner(&t[1]),
                                            corner(&t[2]),
                                            corner(&t[2]),
                                        ]);
                                    }
                                }
                            }
                            let depth = Depth {
                                always: !model.depth_test,
                                write: model.depth_write,
                            };
                            push_draw(&mut draws, batch, id, vertices, texture, mode, false, depth);
                        }
                    }
                    DrawRequest::Screen(screen) => {
                        screen_draws(&mut draws, batch, screen, &camera, id);
                    }
                    DrawRequest::Unported { .. } => {}
                }
            }
        }
        for draw in &mut draws {
            draw.sphere = bounding_sphere(&draw.vertices);
        }
        casters.draws = draws;
        Ok(())
    }

    /// Whose effects run: Jack in battle, else Jack in the field while he
    /// holds a Keyblade.
    fn kh2_caster_owner(&self) -> Option<ActorId> {
        if let Some(id) = self
            .battle
            .plugins
            .keys()
            .copied()
            .find(|&id| self.kh2_combo_owner(id))
        {
            return Some(id);
        }
        if !self.kh2_keyblade_equipped() {
            return None;
        }
        self.actors
            .iter()
            .find(|actor| actor.number == 1 && self.battle.character(actor.id).is_none())
            .map(|actor| actor.id)
    }

    /// The running effects belong to `id` on the displayed map; anything
    /// left from another owner or map goes.
    fn kh2_casters_own(&mut self, id: ActorId) {
        let key = (id, self.map.displayed);
        if self.tails.kh2_casters.owner != Some(key) {
            self.tails.kh2_casters.clear();
            self.tails.kh2_casters.owner = Some(key);
        }
    }

    /// A hit of `attacker`'s open KH2 window landed on `victim` at `point`:
    /// starts the window's spark there, facing from the attacker to the
    /// victim. Whether a spark started.
    pub(crate) fn kh2_hit_spark(
        &mut self,
        attacker: ActorId,
        victim: ActorId,
        point: [f32; 3],
    ) -> bool {
        if !self.kh2_combo_owner(attacker) {
            return false;
        }
        let Some(effects) = self
            .kh2_combo
            .as_deref()
            .and_then(crate::combat::kh2_casters::of)
            .and_then(|casters| casters.effects.clone())
        else {
            return false;
        };
        let Some(hit) = self.kh2_open_window(attacker) else {
            return false;
        };
        let (Some(from), Some(to)) = (
            self.battle.character(attacker).map(|c| c.position),
            self.battle.character(victim).map(|c| c.position),
        ) else {
            return false;
        };
        let Some(mask) = hit::spark_mask(
            hit.spark,
            hit.spread,
            hit::MODE_HIT,
            &mut self.tails.kh2_casters.random,
        ) else {
            return false;
        };
        let table = if hit.area { Table::Body } else { Table::Weapon };
        let Some(row) = hit::spark_row(effects.rows(table), mask).cloned() else {
            return false;
        };
        let Some((instance, dpd)) = effects.start(table, row.effect) else {
            return false;
        };
        let angle = hit::vector_to_angle(hit::hit_direction(from, to));
        let Some(world) = caster::placed(
            point.map(|v| v / SCALE),
            angle,
            row.scale,
            &instance.pdt().header,
        ) else {
            return false;
        };
        self.kh2_casters_own(attacker);
        self.tails.kh2_casters.running.push(Running {
            instance,
            table,
            dpd,
            row,
            attach: Attach::Root,
            owner: None,
            placed: Some(world),
            bone: None,
            spell: None,
        });
        true
    }

    /// A spell hit landed on `victim` at `point`: starts the spark of
    /// category and spread `spark` from spell table `table`, facing from
    /// `from` (the striking volume) to the victim. Whether one started.
    pub(crate) fn kh2_spell_spark(
        &mut self,
        attacker: ActorId,
        table: Table,
        (category, spread): (u8, u8),
        from: [f32; 3],
        victim: ActorId,
        point: [f32; 3],
    ) -> bool {
        let Some(effects) = self
            .kh2_combo
            .as_deref()
            .and_then(crate::combat::kh2_casters::of)
            .and_then(|casters| casters.effects.clone())
        else {
            return false;
        };
        let Some(to) = self.battle.character(victim).map(|c| c.position) else {
            return false;
        };
        let Some(mask) = hit::spark_mask(
            category,
            spread,
            hit::MODE_HIT,
            &mut self.tails.kh2_casters.random,
        ) else {
            return false;
        };
        let Some(row) = hit::spark_row(effects.rows(table), mask).cloned() else {
            return false;
        };
        let Some((instance, dpd)) = effects.start(table, row.effect) else {
            return false;
        };
        let angle = hit::vector_to_angle(hit::hit_direction(from, to));
        let Some(world) = caster::placed(
            point.map(|v| v / SCALE),
            angle,
            row.scale,
            &instance.pdt().header,
        ) else {
            return false;
        };
        let sound = u32::try_from(row.sound).ok().filter(|&clip| clip > 0);
        self.kh2_casters_own(attacker);
        self.tails.kh2_casters.running.push(Running {
            instance,
            table,
            dpd,
            row,
            attach: Attach::Root,
            owner: None,
            placed: Some(world),
            bone: None,
            spell: None,
        });
        if let Some(clip) = sound {
            self.kh2_magic_sound(attacker, clip, point.map(|v| v / SCALE));
        }
        true
    }

    /// A barrier of spell table `table` with spark category `category`
    /// turned a swing away: starts the table's clash spark on the barrier's
    /// edge (centre `centre`, radius `across`) toward the touched volume's
    /// centre `toward`, with the row's own turn and scale. Whether one
    /// started.
    pub(crate) fn kh2_clash_spark(
        &mut self,
        owner: ActorId,
        table: Table,
        category: u8,
        centre: [f32; 3],
        across: f32,
        toward: [f32; 3],
    ) -> bool {
        let Some(effects) = self
            .kh2_combo
            .as_deref()
            .and_then(crate::combat::kh2_casters::of)
            .and_then(|casters| casters.effects.clone())
        else {
            return false;
        };
        let Some(mask) = hit::spark_mask(
            category,
            0,
            hit::MODE_CLASH,
            &mut self.tails.kh2_casters.random,
        ) else {
            return false;
        };
        let Some(row) = hit::spark_row(effects.rows(table), mask).cloned() else {
            return false;
        };
        let Some((instance, dpd)) = effects.start(table, row.effect) else {
            return false;
        };
        let d: [f32; 3] = std::array::from_fn(|i| toward[i] - centre[i]);
        let len = ((d[0] * d[0] + d[1] * d[1]) + d[2] * d[2]).sqrt();
        let point: [f32; 3] = std::array::from_fn(|i| {
            if len == 0.0 {
                centre[i]
            } else {
                centre[i] + d[i] / len * across
            }
        });
        let Some(world) = caster::placed(
            point.map(|v| v / SCALE),
            row.rotation,
            row.scale,
            &instance.pdt().header,
        ) else {
            return false;
        };
        let sound = u32::try_from(row.sound).ok().filter(|&clip| clip > 0);
        self.kh2_casters_own(owner);
        self.tails.kh2_casters.running.push(Running {
            instance,
            table,
            dpd,
            row,
            attach: Attach::Root,
            owner: None,
            placed: Some(world),
            bone: None,
            spell: None,
        });
        if let Some(clip) = sound {
            self.kh2_magic_sound(owner, clip, point.map(|v| v / SCALE));
        }
        true
    }

    /// Starts caster `caster_id` of Jack's own table on `id`, as a motion
    /// would. Answers the sound its row plays as it starts, if it started.
    pub(crate) fn kh2_start_body_caster(&mut self, id: ActorId, caster_id: u16) -> Option<u32> {
        if self.kh2_caster_owner() != Some(id) {
            return None;
        }
        let effects = self
            .kh2_combo
            .as_deref()
            .and_then(crate::combat::kh2_casters::of)
            .and_then(|casters| casters.effects.clone())?;
        let sound = effects.row(caster_id)?.sound;
        self.kh2_casters_own(id);
        let before = self.tails.kh2_casters.running.len();
        self.kh2_start_caster(&effects, caster_id);
        if self.tails.kh2_casters.running.len() == before {
            return None;
        }
        u32::try_from(sound).ok().filter(|clip| clip / 1000 == 999)
    }

    /// Starts caster `caster_id`'s effect, when its row and bone are known.
    fn kh2_start_caster(&mut self, effects: &CasterEffects, caster_id: u16) {
        let Some((table, row)) = effects
            .caster(caster_id)
            .map(|(table, row)| (table, row.clone()))
        else {
            return;
        };
        // Rows that do not follow a bone sit at the world origin: none of
        // the attacks starts one.
        if row.flags & caster::FOLLOW == 0 {
            return;
        }
        let Some(attach) = attach(row.bone) else {
            return;
        };
        let Some((instance, dpd)) = effects.start(table, row.effect) else {
            return;
        };
        self.tails.kh2_casters.running.push(Running {
            instance,
            table,
            dpd,
            row,
            attach,
            owner: None,
            placed: None,
            bone: None,
            spell: None,
        });
    }

    /// Starts the picture of spell effect `handle`, row `row` (by index) of
    /// spell table `table`, on `owner`'s bone or, with no owner, at the
    /// row's own place. Answers the effect's own state, `None` when it
    /// cannot start.
    pub(crate) fn kh2_effect_start(
        &mut self,
        table: Table,
        row: u32,
        owner: Option<ActorId>,
        handle: u32,
    ) -> Option<SpellEffect> {
        let Table::Spell(element, level) = table else {
            return None;
        };
        let effects = self
            .kh2_combo
            .as_deref()
            .and_then(crate::combat::kh2_casters::of)
            .and_then(|casters| casters.effects.clone())?;
        let effect = SpellEffect {
            handle,
            table: (element, level),
            row,
            owner,
            offset: [0.0; 3],
            free: None,
            bound: None,
            bone: None,
            placed: None,
            fade: None,
            sound: None,
            runs: 0,
            held: Vec::new(),
            ending: None,
        };
        let run = start_spell_effect(&effects, &effect)?;
        let element = &run.row;
        let follow = element.flags & caster::FOLLOW != 0;
        let wait = element.start_wait + if follow && owner.is_some() { 0.1 } else { 0.0 };
        let effect = SpellEffect {
            offset: element.translation,
            free: owner
                .is_none()
                .then_some((element.translation, element.rotation, element.scale)),
            sound: u32::try_from(element.sound)
                .ok()
                .filter(|&clip| clip > 0)
                .map(|clip| (clip, wait)),
            ..effect
        };
        self.tails.kh2_casters.running.push(run);
        Some(effect)
    }

    /// Puts the spell effects' state back on `id`'s spells.
    fn kh2_put_effects(&mut self, id: ActorId, effects: Vec<SpellEffect>) {
        if let Some(spells) = self
            .battle
            .plugins
            .get_mut(&id)
            .and_then(|plugin| plugin.kh2_magic.as_mut())
        {
            spells.effects = effects;
        }
    }
}

/// A fresh picture of spell effect `effect`; `None` when its row has no
/// effect or its bone no stand-in.
fn start_spell_effect(effects: &CasterEffects, effect: &SpellEffect) -> Option<Running> {
    let table = Table::Spell(effect.table.0, effect.table.1);
    let row = effects.rows(table).get(effect.row as usize)?.clone();
    let attach = match effect.owner {
        Some(_) => attach(row.bone)?,
        None => Attach::Root,
    };
    let (instance, dpd) = effects.start(table, row.effect)?;
    Some(Running {
        instance,
        table,
        dpd,
        row,
        attach,
        owner: effect.owner,
        placed: None,
        bone: None,
        spell: Some(effect.handle),
    })
}

/// The picture of spell effect `effect` rebuilt: started, then stepped as
/// many times as the effect has, held where it was held and asked to
/// finish where it was. `None` when it cannot start or would be over.
fn rebuild_spell_effect(effects: &CasterEffects, effect: &SpellEffect) -> Option<Running> {
    let mut run = start_spell_effect(effects, effect)?;
    if let Some(world) = effect.placed {
        run.instance.set_scene(&Scene {
            world: fx_math::mul(&to_jack(), &world),
            view: fx_math::IDENTITY,
            proj: fx_math::IDENTITY,
        });
    }
    let mut step = 0;
    for &(held, count) in &effect.held {
        for _ in 0..count {
            if effect.ending_by(step) {
                run.instance.end();
            }
            run.instance.stopped = held;
            if run.instance.run_fields(FIELDS_PER_RUN, false) {
                return None;
            }
            step += 1;
        }
    }
    run.instance.stopped = false;
    if let Some((fade, _)) = effect.fade {
        run.instance.colour[3] = fade.max(0.0);
    }
    Some(run)
}

/// The texture a TEX0 samples, cached; `Some(None)` for untextured draws.
fn lookup_texture(
    cache: &mut BTreeMap<(Table, usize, u64, bool), Option<Arc<TailTexture>>>,
    effects: &CasterEffects,
    (table, dpd): (Table, usize),
    tex0: Option<&Tex0>,
    clamp: bool,
) -> Option<Option<Arc<TailTexture>>> {
    let Some(tex0) = tex0 else {
        return Some(None);
    };
    let entry = cache
        .entry((table, dpd, tex0_key(tex0), clamp))
        .or_insert_with(|| {
            let image = effects.image(table, dpd, tex0)?;
            let content_digest = lycoris_core::digest::Digest::digest_hex(&image.rgba);
            Some(Arc::new(TailTexture {
                bytes: image.rgba.into(),
                content_digest,
                fis_offset: 0,
                csa: 0,
                width: image.width,
                height: image.height,
                raw_rgba: true,
                clamp,
            }))
        });
    entry.clone().map(Some)
}

/// A shape's quads, one draw per run of quads sharing texture and blend.
#[allow(clippy::too_many_arguments)]
fn shape_draws(
    draws: &mut Vec<TailDraw>,
    batch: usize,
    cache: &mut BTreeMap<(Table, usize, u64, bool), Option<Arc<TailTexture>>>,
    effects: &CasterEffects,
    dpd: (Table, usize),
    shape: &ShapeDraw,
    camera: &[[f32; 4]; 4],
    id: ActorId,
) {
    let mut start = 0;
    while start < shape.quads.len() {
        let first = &shape.quads[start];
        let mut end = start + 1;
        while end < shape.quads.len()
            && shape.quads[end].tex0 == first.tex0
            && shape.quads[end].alpha == first.alpha
        {
            end += 1;
        }
        if let (Some(mode), Some(texture)) = (
            transparent_mode(first.alpha.alpha),
            lookup_texture(cache, effects, dpd, Some(&first.tex0), true),
        ) {
            // A bias the depth range cannot hold leaves the corners as they are.
            let bias = shape.bias_factor(SCALE).unwrap_or(1.0);
            let vertices = shape.quads[start..end]
                .iter()
                .flat_map(|q| {
                    q.vertices.map(|v| TailVertex {
                        position: from_view(camera, v.position.map(|x| x * bias)),
                        uv: v.uv,
                        rgba: q.rgba,
                    })
                })
                .collect();
            let depth = Depth {
                always: !shape.depth_test,
                write: shape.depth_write,
            };
            push_draw(draws, batch, id, vertices, texture, mode, shape.fog, depth);
        }
        start = end;
    }
}

/// A draw over a frame (the one on display or the one being drawn): each
/// corner samples it where its sample point lands on screen. Triangles are
/// strips with the last corner repeated.
fn screen_draws(
    draws: &mut Vec<TailDraw>,
    batch: usize,
    screen: &ScreenDraw,
    camera: &[[f32; 4]; 4],
    id: ActorId,
) {
    let Some(mode) = transparent_mode(screen.alpha.alpha) else {
        return;
    };
    // A bias the depth range cannot hold leaves the corners as they are.
    let bias = screen.bias_factor(SCALE).unwrap_or(1.0);
    let mut vertices = Vec::new();
    let mut samples = Vec::new();
    for triangle in screen.drawn(SCALE) {
        for corner in [0, 1, 2, 2] {
            let v = &triangle[corner];
            vertices.push(TailVertex {
                position: from_view(camera, v.position.map(|x| x * bias)),
                uv: [0.0; 2],
                rgba: v.rgba,
            });
            samples.push(from_view(camera, v.sample));
        }
    }
    let depth = Depth {
        always: !screen.depth_test,
        write: false,
    };
    push_sampling_draw(
        draws,
        batch,
        id,
        (vertices, samples),
        (None, screen.source == FrameSource::Drawing),
        mode,
        false,
        depth,
    );
}

/// A draw's depth state: no test, and writes.
#[derive(Clone, Copy)]
struct Depth {
    always: bool,
    write: bool,
}

/// Adds a strip, or joins it to the last one when that one is from the same
/// effect (at or after `batch`) and draws in the same state. Spheres are
/// set once every strip is complete ([`bounding_sphere`]).
#[allow(clippy::too_many_arguments)]
fn push_draw(
    draws: &mut Vec<TailDraw>,
    batch: usize,
    owner: ActorId,
    vertices: Vec<TailVertex>,
    texture: Option<Arc<TailTexture>>,
    transparent_mode: u8,
    fog: bool,
    depth: Depth,
) {
    push_sampling_draw(
        draws,
        batch,
        owner,
        (vertices, Vec::new()),
        (texture, false),
        transparent_mode,
        fog,
        depth,
    );
}

/// [`push_draw`] for a strip that may sample a frame, with its vertices'
/// sample points (empty for any other strip) and whether the frame is the
/// one being drawn rather than the one on display.
#[allow(clippy::too_many_arguments)]
fn push_sampling_draw(
    draws: &mut Vec<TailDraw>,
    batch: usize,
    owner: ActorId,
    (vertices, samples): (Vec<TailVertex>, Vec<[f32; 3]>),
    (texture, drawing_frame): (Option<Arc<TailTexture>>, bool),
    transparent_mode: u8,
    fog: bool,
    depth: Depth,
) {
    if vertices.is_empty()
        || vertices
            .iter()
            .any(|v| v.position.iter().chain(&v.uv).any(|x| !x.is_finite()))
        || samples.iter().flatten().any(|x| !x.is_finite())
    {
        return;
    }
    if draws.len() > batch
        && let Some(last) = draws.last_mut()
        && last.transparent_mode == transparent_mode
        && last.fog == fog
        && last.depth_always == depth.always
        && last.depth_write == depth.write
        && last.samples.is_empty() == samples.is_empty()
        && last.drawing_frame == drawing_frame
        && match (&last.texture, &texture) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        }
    {
        last.vertices.extend(vertices);
        last.samples.extend(samples);
        return;
    }
    let index = draws.len() as u64;
    draws.push(TailDraw {
        owner,
        serial: DRAW_SERIAL + index.min(DRAW_SLOTS),
        id: u16::MAX,
        vertices,
        texture,
        transparent_mode,
        fog,
        forced_transparent: false,
        alpha: 1.0,
        sphere: [0.0; 4],
        depth_always: depth.always,
        depth_write: depth.write,
        // Effect draws mask the frame's alpha byte.
        alpha_masked: true,
        samples,
        drawing_frame,
    });
}

/// The centre of a strip's corners and the farthest corner's distance (at
/// least 1).
fn bounding_sphere(vertices: &[TailVertex]) -> [f32; 4] {
    let count = vertices.len().max(1) as f32;
    let centre = vertices.iter().fold([0.0f32; 3], |sum, vertex| {
        [0, 1, 2].map(|axis| sum[axis] + vertex.position[axis] / count)
    });
    let radius = vertices
        .iter()
        .map(|vertex| {
            (0..3)
                .map(|axis| (vertex.position[axis] - centre[axis]).powi(2))
                .sum::<f32>()
                .sqrt()
        })
        .fold(1.0f32, f32::max);
    [centre[0], centre[1], centre[2], radius]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_and_views() {
        // KH2's world runs along Jack's axes, scaled.
        let k = to_jack();
        assert_eq!(fx_math::apply(&k, &[0.0, 1.0, 0.0, 1.0])[1], SCALE);
        // A bone in Jack's world reads in KH2 units, its axes made unit.
        let b = bone_kh2(
            [[2.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            [SCALE, 0.0, 2.0 * SCALE],
        );
        assert_eq!(b[0], [1.0, 0.0, 0.0, 0.0]);
        assert_eq!(b[3], [1.0, 0.0, 2.0, 1.0]);
        // The view and its inverse undo each other.
        let mut camera = [[0.0f32; 4]; 4];
        camera[0] = [0.0, 0.0, 1.0, 5.0];
        camera[1] = [0.0, 1.0, 0.0, 6.0];
        camera[2] = [-1.0, 0.0, 0.0, 7.0];
        camera[3] = [0.0, 0.0, 0.0, 1.0];
        let v = view_of(&camera);
        let p = [1.0, 2.0, 3.0];
        let q = fx_math::apply(&v, &[p[0], p[1], p[2], 1.0]);
        let back = from_view(&camera, [q[0], q[1], q[2]]);
        for i in 0..3 {
            assert!((back[i] - p[i]).abs() < 1e-5, "{back:?}");
        }
        assert_eq!(transparent_mode(0x48), Some(1));
        // Effect strips keep the frame's alpha byte.
        let mut draws = Vec::new();
        let corner = TailVertex {
            position: [0.0; 3],
            uv: [0.0; 2],
            rgba: [128; 4],
        };
        push_draw(
            &mut draws,
            0,
            ActorId {
                index: 0,
                generation: 0,
            },
            vec![corner; 4],
            None,
            1,
            false,
            Depth {
                always: false,
                write: false,
            },
        );
        assert!(draws[0].alpha_masked);
    }

    #[test]
    fn weapon_tip_x_points_back_down_the_blade() {
        let x = [1.0, 0.0, 0.0];
        let y = [0.0, 1.0, 0.0];
        let z = [0.0, 0.0, 1.0];
        let [kx, ky, kz] = weapon_tip_axes([x, y, z]);
        // KH2's −x (toward the tip) is Jack's −Y, the blade's direction.
        assert_eq!(kx.map(|v| -v), [0.0, -1.0, 0.0]);
        // Right-handed: x × y = z.
        let cross = [
            kx[1] * ky[2] - kx[2] * ky[1],
            kx[2] * ky[0] - kx[0] * ky[2],
            kx[0] * ky[1] - kx[1] * ky[0],
        ];
        assert_eq!(cross, kz);
    }

    #[test]
    fn following_rows_bind_the_bone_read_the_update_before() {
        let at = |x: f32| {
            let mut m = fx_math::IDENTITY;
            m[3][0] = x;
            m
        };
        let mut last = None;
        assert_eq!(bind_bone(true, &mut last, Some(at(1.0))), Some(at(1.0)));
        assert_eq!(bind_bone(false, &mut last, Some(at(2.0))), Some(at(1.0)));
        assert_eq!(bind_bone(false, &mut last, Some(at(3.0))), Some(at(2.0)));
        // A read that fails keeps the last bone.
        assert_eq!(bind_bone(false, &mut last, None), Some(at(3.0)));
        assert_eq!(last, Some(at(3.0)));
    }

    #[test]
    fn strips_join_within_an_effect_and_state() {
        let owner = ActorId {
            index: 0,
            generation: 0,
        };
        let quad = |x: f32| {
            vec![
                TailVertex {
                    position: [x, 0.0, 0.0],
                    uv: [0.0; 2],
                    rgba: [128; 4],
                };
                4
            ]
        };
        let depth = Depth {
            always: false,
            write: false,
        };
        let mut draws = Vec::new();
        // Same effect, same state: one strip.
        push_draw(&mut draws, 0, owner, quad(0.0), None, 1, false, depth);
        push_draw(&mut draws, 0, owner, quad(10.0), None, 1, false, depth);
        assert_eq!((draws.len(), draws[0].vertices.len()), (1, 8));
        // Another blend starts a strip; a later piece in the first blend
        // keeps the order and starts a third.
        push_draw(&mut draws, 0, owner, quad(1.0), None, 2, false, depth);
        push_draw(&mut draws, 0, owner, quad(2.0), None, 1, false, depth);
        assert_eq!(draws.len(), 3);
        // The next effect never joins the last one's strip.
        push_draw(&mut draws, 3, owner, quad(3.0), None, 1, false, depth);
        assert_eq!(draws.len(), 4);
        assert_eq!(bounding_sphere(&draws[0].vertices), [5.0, 0.0, 0.0, 5.0]);
        assert_eq!(transparent_mode(0x88), Some(11));
    }
}
