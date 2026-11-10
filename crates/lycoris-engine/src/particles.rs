pub mod clip_out;
pub mod frame;
pub mod math;
pub mod orbit;
pub mod parameters;
pub mod pool;
pub mod random;
pub mod spawn;
pub mod step;
pub mod tree;

use crate::commands::request::EngineRequest;
use lycoris_formats::fisp::{LoopMode, SpriteRecord};
use parameters::{EmitterParameters, Life};
use pool::{DropReason, Pool};
use random::{DrawCounts, ParticleRandom};
use spawn::{BirthFrame, SpawnOutcome};
use std::{io, sync::Arc};
use step::DeathCause;

pub type Vector = [f32; 4];

pub type Matrix = [[f32; 4]; 4];

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MeshVolumeRecord {
    pub flags: u16,
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct MeshVolume {
    pub records: Vec<MeshVolumeRecord>,
    /// The polygon object the records belong to, when its tree is known.
    pub object: Option<MeshObject>,
}

/// The volume-11 polygon object, `emitter+0x42C`. Its vertices are its own
/// object-space positions, and USA Emit 1FA828..1FA96C births through that
/// object's world matrix (`+0x90`, transposed into `+0x150`), not the
/// emitter's.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MeshObject {
    /// The object's node in the emitter tree's concatenated node order.
    pub node: usize,
    /// CreateTree's world matrix, transposed like `emitter+0x150`.
    pub matrix: Matrix,
}

impl MeshVolume {
    #[must_use]
    pub fn retained_bytes(&self) -> usize {
        self.records.capacity() * std::mem::size_of::<MeshVolumeRecord>()
            + self
                .records
                .iter()
                .map(|record| {
                    record.positions.capacity() * std::mem::size_of::<[f32; 3]>()
                        + record.normals.capacity() * std::mem::size_of::<[f32; 3]>()
                })
                .sum::<usize>()
    }
}

/// Everything this port decodes but does not reproduce, named with enough
/// context to act on. Nothing here is silently defaulted.
#[serde_with::serde_as]
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Diagnostic {
    UnsupportedEmitterVersion {
        version: u8,
    },

    UnknownVolume {
        value: u8,
    },

    UnknownLaunch {
        value: u8,
    },

    UnknownAcceleration {
        value: u8,
    },
    /// `+0x68` is outside 0..=5.
    UnknownLife {
        value: u8,
    },
    /// A `Set…`/`Set…WithRange` mode byte outside its own range.
    UnknownRangeMode {
        #[serde_as(as = "crate::snapshot::StaticStr")]
        field: crate::snapshot::StaticName,
        value: u8,
    },

    /// A volume-11 emitter whose tree entry carries no mesh. The mode itself
    /// is ported (`spawn::mesh_volume_point`, Emit USA 1FA814).
    MeshVolumeUnsupported,
    /// A launch-6 birth with no sampled mesh normal: the console reads an
    /// unwritten stack slot there. With a mesh the mode is ported (Emit USA
    /// 1FBC30..1FBEA0).
    LaunchNormalUnported,
    /// Retained for stored snapshots; the mode is ported (Emit USA
    /// 1FB130..1FB1D0, 1FD310..1FD39C) and nothing pushes this.
    PositionBasedColourUnported,

    InvalidAngleRadius,
    /// Retained for stored snapshots; renderer 5 is drawn
    /// (`vu1_filterspriteparticle_renderer`) and nothing pushes this.
    FilterRendererUnported,
    /// Retained for stored snapshots; plane life is `step::plane_death`
    /// (USA 261CD0..261D10) and nothing pushes this.
    PlaneLifeUnported,
    /// Retained for stored snapshots; callback life never kills on USA (the
    /// procedure's null test at 261D7C..261D84) and nothing pushes this.
    CallbackLifeUnported,
    /// A `mathfunc.cpp` polynomial evaluated with host arithmetic.
    HostApproximation {
        function: math::Approximation,
    },
    /// The bounded frame walk hit its budget. The engine's loop is unbounded.
    FrameWalkBudgetExhausted {
        emitter: usize,
    },

    EffectCommandUnrouted {
        opcode: u8,
    },

    ParticleControlUnported {
        operands: u8,
    },

    UnresolvedInheritTarget {
        node: i32,
        repeat: bool,
    },
}

/// One birth, drop or death, in the order the tick produced it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ParticleEvent {
    Born {
        engine: usize,
        emitter: usize,
        slot: usize,
    },
    /// The spawn ran and produced nothing.
    Dropped {
        engine: usize,
        emitter: usize,
        reason: DropReason,
    },
    /// The alive bit was cleared.
    Died {
        engine: usize,
        slot: usize,
        cause: DeathCause,
    },
}

/// [`Emitter::engine`] of a together emitter whose `+0x3E4` stayed null.
pub const NO_ENGINE: usize = usize::MAX;

#[serde_with::serde_as]
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Emitter {
    /// CParticleEmitter2+4A0 substitutes zero elapsed time while nonzero.
    pub halt_flags_4a0: u8,
    pub parameters: EmitterParameters,
    /// Raw polygon records for volume 11, bound through SSFPARTICLE `+0x10`.
    #[serde_as(as = "Option<crate::snapshot::Shared>")]
    pub mesh: Option<Arc<MeshVolume>>,
    /// Index into [`ParticleWorld::engines`]. A together emitter shares its
    /// partner's, or holds [`NO_ENGINE`] while its `+0x3E4` is null.
    pub engine: usize,

    pub accumulator: f32,
    /// `emitter+0x400`, the emitter clock.
    pub age: f32,
    /// `emitter+0x150` and the engine's `+0x190`, as of this tick.
    pub frame: BirthFrame,

    pub alive: bool,
    /// Draw counts this emitter consumed on the last tick.
    pub last_draws: DrawCounts,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Engine {
    pub pool: Pool,
    /// CParticleEngine2+B28, written through emitter+3E4 by
    /// SetNameParticleHalt (USA 3125E0). Run 306CD0 runs the engine with
    /// gfDt zero while nonzero, so live particles stand still.
    pub halt_flags_b28: u8,

    pub draw_flags: u16,

    pub drawn_count: u32,

    pub matrix: Matrix,

    pub speed_rate: f32,
    /// The life test and parameter, taken from the emitter that built the
    /// engine (`particleObject+0x4C`/`+0x30`).
    pub life: Life,
    pub life_param: f32,
    /// Whether the element class carries the `+0x60`/`+0x70` colour pair.
    pub has_colour: bool,
    /// Emitters attached to this engine, in creation order.
    pub emitters: Vec<usize>,
    /// The sprite sequence the texture pass walks, and its loop mode
    /// (`ANIMHEADER_PSIF+0x03`).
    pub sequence: Vec<SpriteRecord>,
    pub loop_mode: LoopMode,
    /// `SSFPARTICLE+0x6E`, the paint bucket the engine's single draw lands in.
    pub layer: u8,
    /// `SSFPARTICLE+0x6B`: whether the engine has a scene parent
    /// (`engine+0x208`).
    pub follows_node: bool,
    /// The pool's resolved death-inherit binding (`particleObject+0x48`,
    /// `+0x4E`, `+0x4F`), built by [`ParticleWorld::add_tree`]'s second pass.
    pub inherit: Option<InheritBinding>,
    /// The pool's resolved repeat-inherit binding (`+0x50`, `+0x54`, `+0x55`,
    /// `+0x3C`, `+0x40`).
    pub repeat: Option<InheritBinding>,
    /// The culling bit, sphere and freeze gates; see [`clip_out`].
    #[serde(default)]
    pub clip_out: clip_out::EngineClipOut,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct InheritBinding {
    /// Index into [`ParticleWorld::emitters`].
    pub emitter: usize,
    /// `SetEmitNumber` / `SetRepeatEmitNumber`.
    pub count: u8,
    /// `SetInheritFlag` / `SetRepeatInheritFlag`; see [`parameters::Inherit`].
    pub flags: u8,

    pub cycle: f32,

    pub speed_rate: f32,
}

/// What one tick produced.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TickReport {
    /// Births, drops and deaths in engine order. Within an engine: every
    /// emitter's births in creation order, then the deaths in ascending slot
    /// order.
    pub events: Vec<ParticleEvent>,
    /// Draws consumed by the whole tick.
    pub draws: DrawCounts,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SpriteElement {
    pub engine: usize,
    pub slot: usize,
    /// `SSFPARTICLE+0x6E`, the paint bucket the engine's draw lands in.
    pub layer: u8,
    /// The stored `spawn_local @ emitter+0x150 @ engine+0x190` position.
    pub position: Vector,

    pub previous: Vector,
    /// Historical colour before the draw consumer's per-tail alpha loss.
    /// BROADLINE retains birth RGB with the preceding head alpha; SpriteLine
    /// carries the preceding head RGBA. POINT tails publish their already
    /// decremented RGBA as separate rows.
    pub previous_colour: Vector,

    pub quad: [f32; 4],

    pub colour: [f32; 4],
    /// Raw pool colour before a pass's own FISP record modulates it. Each
    /// render pass has separate record RGBA; reusing `colour` would apply the
    /// first pass twice and give later passes the wrong multiplier.
    pub element_colour: [f32; 4],
    /// Sprite sub-block `+0x04`, the record index.
    pub record: i32,
    pub corners: [[f32; 2]; 4],
    pub uvs: [[f32; 2]; 4],
}

#[serde_with::serde_as]
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ParticleTreeEmitter {
    pub node_index: usize,

    pub camera_frame_flags: u16,
    /// FSS node `+0x88`, decoded into its direct pass and clone requests.
    pub multipass: lycoris_formats::ssf::MultipassMembership,
    /// FSS node `+0x8C` bit 0: an actor's engine renders through the actor's
    /// specified camera (SetSpecifiedCamera 311CB8), like its meshes.
    pub specified_camera: bool,

    pub light_mask: u32,
    pub parameters: EmitterParameters,
    pub sequence: Vec<SpriteRecord>,
    pub loop_mode: LoopMode,

    #[serde_as(as = "Option<crate::snapshot::Shared>")]
    pub mesh: Option<Arc<MeshVolume>>,
    pub emitter_matrix: Matrix,
    pub engine_matrix: Matrix,
    pub engine_inverse: Matrix,
}

/// Every emitter and engine of one scene, and the generators they share.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ParticleWorld {
    pub emitters: Vec<Emitter>,
    pub engines: Vec<Engine>,
    random: ParticleRandom<Option<crate::rng::EngineRandom>>,
    diagnostics: Vec<Diagnostic>,
    report: TickReport,
    /// Reusable per-engine scratch: the live slot list one integration walks
    /// and the deaths it collects. Kept on the world so a tick allocates
    /// nothing once an engine has run once.
    live_scratch: Vec<usize>,
    dead_scratch: Vec<(usize, DeathCause)>,
}

impl ParticleWorld {
    /// Standalone simulation with two explicit generator seeds. Sessions use
    /// `with_shared_random` and lend their single Knuth state for each task.
    pub fn new(fast_seed: u32, knuth_seed: u32) -> Self {
        Self::from_random(ParticleRandom::standalone(fast_seed, knuth_seed))
    }

    pub fn with_shared_random(fast_seed: u32) -> Self {
        Self::from_random(ParticleRandom::shared(fast_seed))
    }

    fn from_random(random: ParticleRandom<Option<crate::rng::EngineRandom>>) -> Self {
        Self {
            emitters: Vec::new(),
            engines: Vec::new(),
            random,
            diagnostics: Vec::new(),
            report: TickReport::default(),
            live_scratch: Vec::new(),
            dead_scratch: Vec::new(),
        }
    }

    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }
    pub fn random(&self) -> &ParticleRandom<Option<crate::rng::EngineRandom>> {
        &self.random
    }
    pub fn random_mut(&mut self) -> &mut ParticleRandom<Option<crate::rng::EngineRandom>> {
        &mut self.random
    }

    /// What the last [`ParticleWorld::tick`] produced, without stepping.
    pub fn report(&self) -> &TickReport {
        &self.report
    }

    /// Drain the diagnostics, so a session reports each once and the list does
    /// not grow for the life of the run.
    pub fn take_diagnostics(&mut self) -> Vec<Diagnostic> {
        std::mem::take(&mut self.diagnostics)
    }

    pub fn add_tree(&mut self, tree: &[ParticleTreeEmitter]) -> io::Result<Vec<usize>> {
        let mut nodes = std::collections::BTreeMap::new();
        for (index, entry) in tree.iter().enumerate() {
            if nodes.insert(entry.node_index, index).is_some() {
                return Err(invalid(format!(
                    "CreateTree 0x00250AA0 repeats particle node {}",
                    entry.node_index
                )));
            }
            // A zero-scale node's inverse is not finite here or on the
            // console, whose general inverse divides unguarded; Run
            // recomputes the frame every tick (`set_live_frame`).
        }
        // CreateTree's second pass (USA 23E9E8..23F37C) walks the nodes in
        // order. A together node hands its partner object's +0x3E4 to
        // AttachEngine (23EC48..23EC7C) with no range or type check, and a
        // null engine attaches nothing (1FF458). A non-together partner gives
        // its own engine, a together partner earlier in node order the one it
        // was given. A later or self partner still holds null, and a partner
        // that is no emitter has no +0x3E4 this port can read, so those
        // emitters keep no engine; Run and Emit then return at once (1FED18,
        // 1F927C).
        let mut order: Vec<usize> = (0..tree.len()).collect();
        order.sort_by_key(|index| tree[*index].node_index);
        let mut owners: Vec<Option<usize>> = tree
            .iter()
            .enumerate()
            .map(|(index, entry)| (!entry.parameters.together).then_some(index))
            .collect();
        let mut attached = vec![false; tree.len()];
        for index in order {
            if !tree[index].parameters.together {
                continue;
            }
            owners[index] = usize::try_from(tree[index].parameters.partner_node)
                .ok()
                .and_then(|node| nodes.get(&node).copied())
                .and_then(|partner| {
                    if !tree[partner].parameters.together {
                        Some(partner)
                    } else if attached[partner] {
                        owners[partner]
                    } else {
                        None
                    }
                });
            attached[index] = true;
        }
        let emitter_start = self.emitters.len();
        let engine_start = self.engines.len();
        let diagnostic_start = self.diagnostics.len();
        let mut created = Vec::with_capacity(tree.len());
        for entry in tree {
            match self.add_emitter_with_mesh(
                entry.parameters.clone(),
                entry.sequence.clone(),
                entry.loop_mode,
                entry.mesh.clone(),
            ) {
                Ok(index) => created.push(index),
                Err(error) => {
                    self.emitters.truncate(emitter_start);
                    self.engines.truncate(engine_start);
                    self.diagnostics.truncate(diagnostic_start);
                    return Err(error);
                }
            }
        }
        for (index, entry) in tree.iter().enumerate() {
            let Some(owner) = owners[index] else {
                continue;
            };
            if owner != index {
                self.attach(created[index], created[owner])?;
            }
            let emitter = &mut self.emitters[created[index]];
            emitter.frame = BirthFrame {
                emitter: entry.emitter_matrix,
                engine_inverse: tree[owner].engine_inverse,
                mesh: entry
                    .mesh
                    .as_ref()
                    .and_then(|mesh| mesh.object)
                    .map(|object| object.matrix),
            };
            self.engines[emitter.engine].matrix = tree[owner].engine_matrix;
        }

        for (index, entry) in tree.iter().enumerate() {
            if entry.parameters.together {
                continue;
            }
            let engine = self.emitters[created[index]].engine;
            for (repeat, authored) in [
                (false, entry.parameters.inherit),
                (true, entry.parameters.repeat_inherit),
            ] {
                let Some(node) = authored.node else { continue };

                if node <= 0 {
                    continue;
                }
                let target = usize::try_from(node)
                    .ok()
                    .and_then(|node| nodes.get(&node).copied());
                let Some(target) = target else {
                    self.diagnostics
                        .push(Diagnostic::UnresolvedInheritTarget { node, repeat });
                    continue;
                };
                let binding = InheritBinding {
                    emitter: created[target],
                    count: authored.count,
                    flags: authored.flags,
                    cycle: entry.parameters.repeat_cycle,
                    speed_rate: entry.parameters.repeat_speed_rate,
                };
                if repeat {
                    self.engines[engine].repeat = Some(binding);
                } else {
                    self.engines[engine].inherit = Some(binding);
                }
            }
        }
        Ok(created)
    }

    pub fn world_sprite_elements(&self, limit: usize, out: &mut Vec<SpriteElement>) {
        self.sprite_elements(limit, out);
        for element in out {
            if let Some(engine) = self.engines.get(element.engine) {
                element.position = math::transform(element.position, &engine.matrix);
                element.previous = math::transform(element.previous, &engine.matrix);
            }
        }
    }

    /// Check every reference needed by tree compaction without changing the
    /// pools. Native detach callbacks must not run for an invalid portable owner.
    pub fn validate_remove_tree(&self, emitters: &[usize]) -> io::Result<()> {
        let removed: std::collections::BTreeSet<_> = emitters.iter().copied().collect();
        if removed.len() != emitters.len()
            || removed.iter().any(|index| *index >= self.emitters.len())
        {
            return Err(invalid(
                "CreateTree teardown has duplicate or invalid emitter indices".to_owned(),
            ));
        }
        let engines: std::collections::BTreeSet<_> = removed
            .iter()
            .map(|index| self.emitters[*index].engine)
            .filter(|engine| *engine != NO_ENGINE)
            .collect();
        if engines.iter().any(|index| *index >= self.engines.len()) {
            return Err(invalid(
                "create tree teardown has an invalid engine owner".to_owned(),
            ));
        }
        for (index, emitter) in self.emitters.iter().enumerate() {
            if !removed.contains(&index)
                && emitter.engine != NO_ENGINE
                && (emitter.engine >= self.engines.len() || engines.contains(&emitter.engine))
            {
                return Err(invalid(
                    "create tree teardown refuses a pool shared across tree owners (attach engine)"
                        .to_owned(),
                ));
            }
        }
        for (index, engine) in self.engines.iter().enumerate() {
            if engines.contains(&index) {
                continue;
            }
            if engine
                .emitters
                .iter()
                .any(|emitter| *emitter >= self.emitters.len() || removed.contains(emitter))
            {
                return Err(invalid("retained engine lost emitter".to_owned()));
            }
            for binding in [&engine.inherit, &engine.repeat].into_iter().flatten() {
                if binding.emitter >= self.emitters.len() {
                    return Err(invalid(
                        "retained engine has an invalid inherited emitter".to_owned(),
                    ));
                }
            }
            for slot in engine.pool.live_slots() {
                let owner = usize::from(engine.pool.owner[slot]);
                if owner >= self.emitters.len() || removed.contains(&owner) {
                    return Err(invalid("retained particle lost emitter".to_owned()));
                }
            }
        }
        Ok(())
    }

    pub fn remove_tree(&mut self, emitters: &[usize]) -> io::Result<Vec<Option<usize>>> {
        self.validate_remove_tree(emitters)?;
        let removed: std::collections::BTreeSet<_> = emitters.iter().copied().collect();
        if removed.len() != emitters.len()
            || removed.iter().any(|index| *index >= self.emitters.len())
        {
            return Err(invalid(
                "CreateTree teardown has duplicate or invalid emitter indices".to_owned(),
            ));
        }
        let engines: std::collections::BTreeSet<_> = removed
            .iter()
            .map(|index| self.emitters[*index].engine)
            .filter(|engine| *engine != NO_ENGINE)
            .collect();
        if self
            .emitters
            .iter()
            .enumerate()
            .any(|(index, emitter)| !removed.contains(&index) && engines.contains(&emitter.engine))
        {
            return Err(invalid(
                "create tree teardown refuses a pool shared across tree owners (attach engine)"
                    .to_owned(),
            ));
        }
        let mut next = 0usize;
        let mapping: Vec<_> = (0..self.emitters.len())
            .map(|index| {
                if removed.contains(&index) {
                    None
                } else {
                    let mapped = next;
                    next += 1;
                    Some(mapped)
                }
            })
            .collect();
        next = 0;
        let engine_mapping: Vec<_> = (0..self.engines.len())
            .map(|index| {
                if engines.contains(&index) {
                    None
                } else {
                    let mapped = next;
                    next += 1;
                    Some(mapped)
                }
            })
            .collect();
        let mut index = 0;
        self.emitters.retain(|_| {
            let keep = !removed.contains(&index);
            index += 1;
            keep
        });
        index = 0;
        self.engines.retain(|_| {
            let keep = !engines.contains(&index);
            index += 1;
            keep
        });
        for emitter in self
            .emitters
            .iter_mut()
            .filter(|emitter| emitter.engine != NO_ENGINE)
        {
            emitter.engine = engine_mapping[emitter.engine]
                .ok_or_else(|| invalid("retained emitter lost engine".to_owned()))?;
        }
        for engine in &mut self.engines {
            for emitter in &mut engine.emitters {
                *emitter = mapping[*emitter]
                    .ok_or_else(|| invalid("retained engine lost emitter".to_owned()))?;
            }

            for binding in [&mut engine.inherit, &mut engine.repeat] {
                if let Some(entry) = binding {
                    match mapping[entry.emitter] {
                        Some(mapped) => entry.emitter = mapped,
                        None => *binding = None,
                    }
                }
            }
            for slot in engine.pool.live_slots().collect::<Vec<_>>() {
                let owner = mapping[usize::from(engine.pool.owner[slot])]
                    .ok_or_else(|| invalid("retained particle lost emitter".to_owned()))?;
                engine.pool.owner[slot] = u16::try_from(owner).map_err(io::Error::other)?;
            }
        }
        self.report.events.clear();
        self.report.draws = DrawCounts::default();
        Ok(mapping)
    }

    /// Live elements across every engine, ascending by engine then slot - the
    /// order both the integrator and the draw walk use.
    ///
    /// One head row per element and one per retained POINT tail, written into
    /// the caller's reusable storage: the
    /// stored world position, the `(theta, Sx, Sy)` quad the texture pass
    /// advances, the element colour, and the sprite record the quad's corners
    /// and UVs come from. The 2x2 `M = R(theta) * diag(Sx, Sy)`
    /// (`particles.md` section 4, micromem `0x15F`..`0x164`) is the renderer's,
    /// so it is not applied here and the record is handed over as authored.
    pub fn sprite_elements(&self, limit: usize, out: &mut Vec<SpriteElement>) {
        out.clear();
        for (engine_index, engine) in self.engines.iter().enumerate() {
            if engine.draw_flags & 0x59 != 0 {
                continue;
            }
            let renderer = engine
                .emitters
                .first()
                .and_then(|index| self.emitters.get(*index))
                .map(|emitter| emitter.parameters.renderer);
            for slot in engine.pool.live_slots() {
                if out.len() >= limit {
                    return;
                }
                let record = engine.pool.frame[slot];
                let sprite = usize::try_from(record)
                    .ok()
                    .and_then(|index| engine.sequence.get(index));

                let colour = std::array::from_fn(|lane| {
                    let element = engine.pool.colour[slot][lane];
                    let base = sprite.map_or(1.0, |record| record.rgba[lane]);
                    (element * base).min(255.0)
                });
                let mut previous_colour = engine.pool.previous_colour[slot];
                if renderer == Some(2)
                    && let Some(tail) = engine.pool.trails[slot].first()
                {
                    // Native BROADLINE's first tail retains birth RGB while
                    // Preprocedure takes alpha from the old head. Publication
                    // supplies the alpha before its consumer's one tail loss.
                    previous_colour[..3].copy_from_slice(&tail.colour[..3]);
                }
                out.push(SpriteElement {
                    engine: engine_index,
                    slot,
                    layer: engine.layer,
                    position: engine.pool.position[slot],
                    previous: engine.pool.previous[slot],
                    previous_colour,
                    quad: engine.pool.rotation[slot],
                    colour,
                    element_colour: engine.pool.colour[slot],
                    record,
                    corners: sprite.map(SpriteRecord::corners).unwrap_or_default(),
                    uvs: sprite.map(SpriteRecord::uvs).unwrap_or_default(),
                });
                // Renderer 0 emits POINT for every native stream vertex,
                // not a textured quad for one pool slot; renderer 1 runs a
                // LINESTRIP through the same vertices (`_$prnf_loop`, DEBUG
                // 392730), head first. Tail RGBA is already the preprocedure's
                // historical copy and alpha decrement.
                for tail in engine.pool.trails[slot]
                    .iter()
                    .filter(|_| matches!(renderer, Some(0 | 1)))
                {
                    if out.len() >= limit {
                        return;
                    }
                    out.push(SpriteElement {
                        engine: engine_index,
                        slot,
                        layer: engine.layer,
                        position: tail.position,
                        previous: tail.position,
                        previous_colour: tail.colour,
                        quad: [0.0; 4],
                        colour: tail.colour,
                        element_colour: tail.colour,
                        record: 0,
                        corners: [[0.0; 2]; 4],
                        uvs: [[0.0; 2]; 4],
                    });
                }
            }
        }
    }

    #[must_use]
    pub fn any_drawn_for_emitters(&self, emitters: &[usize]) -> Option<bool> {
        let mut missing = false;
        for index in emitters {
            match self
                .emitters
                .get(*index)
                .and_then(|emitter| self.engines.get(emitter.engine))
            {
                Some(engine) if engine.drawn_count != 0 => return Some(true),
                Some(_) => {}
                None => missing = true,
            }
        }
        if missing { None } else { Some(false) }
    }
    /// Live elements across every engine.
    #[must_use]
    pub fn live_elements(&self) -> usize {
        self.engines.iter().map(|engine| engine.pool.live()).sum()
    }

    /// Every heap buffer this world owns, on top of `size_of::<Self>()`, the
    /// same capacity-based convention `Actor::retained_bytes` uses.
    #[must_use]
    pub fn retained_bytes(&self) -> usize {
        let pools: usize = self
            .engines
            .iter()
            .map(|engine| {
                // Nine `Vector` columns, two quad columns and the six scalar
                // sprite columns, all sized once at `Pool::new`.
                engine.pool.capacity()
                    * (9 * std::mem::size_of::<Vector>()
                        + std::mem::size_of::<Option<orbit::Orbit>>()
                        + 2 * std::mem::size_of::<[f32; 4]>()
                        + std::mem::size_of::<i32>() * 2
                        + std::mem::size_of::<f32>()
                        + std::mem::size_of::<u16>()
                        + 1)
                    + engine.sequence.capacity() * std::mem::size_of::<SpriteRecord>()
                    + engine.emitters.capacity() * std::mem::size_of::<usize>()
                    + engine.pool.trails.capacity() * std::mem::size_of::<Vec<pool::TrailVertex>>()
                    + engine
                        .pool
                        .trails
                        .iter()
                        .map(|trail| trail.capacity() * std::mem::size_of::<pool::TrailVertex>())
                        .sum::<usize>()
            })
            .sum();
        self.emitters.capacity() * std::mem::size_of::<Emitter>()
            + self
                .emitters
                .iter()
                .filter_map(|emitter| emitter.mesh.as_ref())
                .map(|mesh| mesh.retained_bytes())
                .sum::<usize>()
            + self.engines.capacity() * std::mem::size_of::<Engine>()
            + pools
            + self.diagnostics.capacity() * std::mem::size_of::<Diagnostic>()
            + self.report.events.capacity() * std::mem::size_of::<ParticleEvent>()
            + self.live_scratch.capacity() * std::mem::size_of::<usize>()
            + self.dead_scratch.capacity() * std::mem::size_of::<(usize, DeathCause)>()
    }

    /// Build one emitter and, unless it is a together emitter, the engine and
    /// pool that go with it. Returns the emitter's index.
    ///
    /// `sequence` and `loop_mode` come from the `FISP` element the emitter's
    /// texture reference selects (`lycoris_formats::fisp`); an emitter whose
    /// reference does not resolve gets an empty sequence and steps no frames.
    pub fn add_emitter(
        &mut self,
        parameters: EmitterParameters,
        sequence: Vec<SpriteRecord>,
        loop_mode: LoopMode,
    ) -> io::Result<usize> {
        self.add_emitter_with_mesh(parameters, sequence, loop_mode, None)
    }

    fn add_emitter_with_mesh(
        &mut self,
        parameters: EmitterParameters,
        sequence: Vec<SpriteRecord>,
        loop_mode: LoopMode,
        mesh: Option<Arc<MeshVolume>>,
    ) -> io::Result<usize> {
        // Authored life 5 (runtime 6) asks IExtendLife::m_pExtendLife, and the
        // procedure skips the whole arm while that pointer is null (USA
        // 261D7C..261D84). No USA code stores it, so a callback-life element
        // never dies of its life: `step_motion`'s `None` is the console's
        // result and there is nothing to report.
        let index = self.emitters.len();
        let engine = if parameters.together {
            NO_ENGINE
        } else {
            self.engines.len()
        };

        if !parameters.together {
            let capacity = usize::try_from(parameters.pool_size)
                .map_err(io::Error::other)?
                .max(1);
            let mut pool = Pool::new(capacity)?;
            // Renderers 0 and 1 build the same untextured class for every
            // moving kind (CreateParticleObject USA 232DE0's table 371D60 sends
            // both to 232E08), so the line strip's stream carries the same
            // `connection - 1` tails as the dot stream.
            if matches!(parameters.renderer, 0 | 1) {
                pool.configure_trails(usize::from(parameters.connection.saturating_sub(1)))?;
            } else if parameters.renderer == 2 && parameters.connection >= 2 {
                // The owned BROADLINE consumer has one head/tail segment.
                // Longer strip lengths retain their explicit PA07 boundary.
                pool.configure_trails(1)?;
            }
            self.engines.push(Engine {
                pool,
                halt_flags_b28: 0,
                // CreateTree stores +0x6C outright (23C250..23C2C4).
                draw_flags: parameters.clip_out.object_flags,
                drawn_count: 0,
                matrix: math::IDENTITY,
                speed_rate: 1.0,
                life: parameters.life,
                life_param: parameters.life_param,
                // USA CreateParticleObject's kinds 0/1 construct Stay/Move
                // elements without the colour-speed pair. Kinds 2 onward
                // use Color, Rotation, Programmable or Dynamics elements.
                has_colour: parameters.kind >= 2,
                emitters: vec![index],
                sequence,
                loop_mode,
                layer: parameters.layer,
                follows_node: parameters.follow_node,

                inherit: None,
                repeat: None,
                clip_out: clip_out::EngineClipOut::new(&parameters),
            });
        }
        self.emitters.push(Emitter {
            halt_flags_4a0: 0,
            parameters,
            mesh,
            engine,
            accumulator: 0.0,
            age: 0.0,
            frame: BirthFrame::default(),
            alive: true,
            last_draws: DrawCounts::default(),
        });
        Ok(index)
    }

    pub fn attach(&mut self, emitter: usize, owner: usize) -> io::Result<()> {
        let engine = self
            .emitters
            .get(owner)
            .map(|owner| owner.engine)
            .ok_or_else(|| invalid(format!("no emitter {owner} to attach to")))?;
        if engine >= self.engines.len() {
            return Err(invalid(format!(
                "emitter {owner} owns no engine; a together emitter cannot host one"
            )));
        }
        let target = self
            .emitters
            .get_mut(emitter)
            .ok_or_else(|| invalid(format!("no emitter {emitter} to attach")))?;
        target.engine = engine;
        target.accumulator = 0.0;

        if let Some(engine) = self.engines.get_mut(engine)
            && !engine.emitters.contains(&emitter)
        {
            engine.emitters.push(emitter);
        }
        Ok(())
    }

    pub fn apply_request(&mut self, request: &EngineRequest) {
        match request {
            EngineRequest::Effect(effect) => {
                self.diagnostics.push(Diagnostic::EffectCommandUnrouted {
                    opcode: effect.command.opcode,
                });
            }
            EngineRequest::Actor(actor) if actor.command.opcode == 0x38 => {
                self.diagnostics.push(Diagnostic::ParticleControlUnported {
                    operands: actor.command.operand_count,
                });
            }
            _ => {}
        }
    }

    /// CParticleEmitter::Run's rate clock (USA 1FF1E8..1FF2F0): below 100 %
    /// one `Random(10000)` (1FF220) scales `rate * gfDt`; the whole part of
    /// the accumulator is emitted. The age (1FEEE0) is advanced by the caller.
    fn rate_clock(
        emitter: &mut Emitter,
        dt: f32,
        random: &mut ParticleRandom<impl AsMut<crate::rng::EngineRandom>>,
    ) -> u32 {
        let percent = emitter.parameters.rate_percent;
        let scale = if percent < 100.0 {
            let draw = random.knuth_modulo(10_000) as f32;
            let span = math::HUNDREDTH * (100.0 - percent);
            (1.0e-4f32 * (span * draw)) + math::HUNDREDTH * percent
        } else {
            1.0
        };
        emitter.accumulator += emitter.parameters.rate * dt * scale;
        if emitter.accumulator < 1.0 {
            return 0;
        }
        let count = emitter.accumulator as i32;
        emitter.accumulator -= count as f32;
        count.max(0) as u32
    }

    pub fn tick(&mut self, dt: f32) -> &TickReport {
        let mut knuth = self.random.take_standalone();
        self.tick_with_random(dt, &mut knuth);
        self.random.restore_standalone(knuth);
        &self.report
    }

    pub fn tick_with_random(
        &mut self,
        dt: f32,
        knuth: &mut crate::rng::EngineRandom,
    ) -> &TickReport {
        let mut random = self.random.borrowed(knuth);
        self.tick_inner(dt, &mut random);
        self.random.finish_borrow(random);
        &self.report
    }

    fn tick_inner(&mut self, dt: f32, random: &mut ParticleRandom<&mut crate::rng::EngineRandom>) {
        self.report.events.clear();
        self.report.draws = DrawCounts::default();
        let _ = random.take_counts();

        for index in 0..self.emitters.len() {
            // CParticleEmitter::Run 1FED14 returns before its clock with no engine.
            if !self.emitters[index].alive || self.emitters[index].engine == NO_ENGINE {
                continue;
            }

            // 1FF178..1FF1E0: a frozen engine's emitters skip the rate draw,
            // accumulation and emission; the clock (1FEEE0) ran before.
            let held = self
                .engines
                .get(self.emitters[index].engine)
                .is_some_and(|engine| engine.clip_out.holds_emission());
            let count = {
                let emitter = &mut self.emitters[index];
                let elapsed = if emitter.halt_flags_4a0 == 0 { dt } else { 0.0 };
                // 1FEEE0..1FEEF0: the age advances first. 1FEF08..1FEFE8: an
                // emitter whose life has run out returns (or is deleted)
                // before the hold test and the rate clock, so the Run that
                // crosses `+0x404` neither draws Random(10000) nor emits.
                emitter.age += elapsed;
                if emitter.parameters.emitter_life_enabled
                    && emitter.age >= emitter.parameters.emitter_life[0]
                {
                    emitter.alive = false;
                    0
                } else if held {
                    0
                } else {
                    Self::rate_clock(emitter, elapsed, random)
                }
            };
            for _ in 0..count {
                self.spawn_one(index, random);
            }
            let engine = self.emitters[index].engine;
            let _ = engine;
            self.emitters[index].last_draws = random.counts();
        }

        for engine in 0..self.engines.len() {
            let elapsed = if self.engines[engine].halt_flags_b28 == 0 {
                dt
            } else {
                0.0
            };
            self.run_engine(engine, elapsed, random);
        }
        self.report.draws = random.take_counts();
    }

    pub fn emit_now(&mut self, emitter: usize, count: u32, origin: Option<[f32; 3]>) -> usize {
        let mut knuth = self.random.take_standalone();
        let born = self.emit_now_with_random(emitter, count, origin, &mut knuth);
        self.random.restore_standalone(knuth);
        born
    }

    pub fn emit_now_with_random(
        &mut self,
        emitter: usize,
        count: u32,
        origin: Option<[f32; 3]>,
        knuth: &mut crate::rng::EngineRandom,
    ) -> usize {
        let mut random = self.random.borrowed(knuth);
        let born = self.emit_now_inner(emitter, count, origin, &mut random);
        self.random.finish_borrow(random);
        born
    }

    fn emit_now_inner(
        &mut self,
        emitter: usize,
        count: u32,
        origin: Option<[f32; 3]>,
        random: &mut ParticleRandom<&mut crate::rng::EngineRandom>,
    ) -> usize {
        if emitter >= self.emitters.len() {
            return 0;
        }
        let restore = self.emitters[emitter].frame.emitter;
        if let Some(origin) = origin {
            let frame = &mut self.emitters[emitter].frame.emitter;
            frame[3] = [origin[0], origin[1], origin[2], 1.0];
        }
        let before = self
            .report
            .events
            .iter()
            .filter(|event| matches!(event, ParticleEvent::Born { .. }))
            .count();
        for _ in 0..count {
            self.spawn_one(emitter, random);
        }
        let after = self
            .report
            .events
            .iter()
            .filter(|event| matches!(event, ParticleEvent::Born { .. }))
            .count();
        if origin.is_some() {
            self.emitters[emitter].frame.emitter = restore;
        }
        after - before
    }

    pub fn set_emit_rate(
        &mut self,
        emitter: usize,
        rate: Option<f32>,
        percent: Option<f32>,
    ) -> bool {
        let Some(entry) = self.emitters.get_mut(emitter) else {
            return false;
        };
        if let Some(rate) = rate {
            entry.parameters.rate = rate;
        }
        if let Some(percent) = percent {
            entry.parameters.rate_percent = percent;
        }
        rate.is_some() || percent.is_some()
    }

    /// The rate an emitter currently carries in `+0x3EC`, for reports.
    pub fn emit_rate(&self, emitter: usize) -> Option<f32> {
        self.emitters
            .get(emitter)
            .map(|entry| entry.parameters.rate)
    }

    pub fn set_engine_visibility(&mut self, emitter: usize, flags: u16) -> bool {
        let Some(emitter) = self.emitters.get(emitter) else {
            return false;
        };
        if emitter.parameters.together {
            return false;
        }
        let Some(engine) = self.engines.get_mut(emitter.engine) else {
            return false;
        };
        engine.draw_flags = (engine.draw_flags & !0x41) | (flags & 0x41);
        true
    }

    pub fn set_emitter_halt(&mut self, emitter: usize, value: u8, mask: u8) -> bool {
        let Some(emitter) = self.emitters.get_mut(emitter) else {
            return false;
        };
        emitter.halt_flags_4a0 = (emitter.halt_flags_4a0 & !mask) | (value & mask);
        true
    }

    /// SetNameParticleHalt: the emitter's +4A0 and, through its +3E4, the
    /// engine's +B28 take the same masked byte.
    pub fn set_particle_halt(&mut self, emitter: usize, value: u8, mask: u8) -> bool {
        let Some(engine) = self.emitters.get(emitter).map(|emitter| emitter.engine) else {
            return false;
        };
        self.set_emitter_halt(emitter, value, mask);
        if let Some(engine) = self.engines.get_mut(engine) {
            engine.halt_flags_b28 = (engine.halt_flags_b28 & !mask) | (value & mask);
        }
        true
    }

    pub fn fold_emitter_halt_digest(&self, fold: &mut dyn FnMut(u32)) {
        if self
            .emitters
            .iter()
            .any(|emitter| emitter.halt_flags_4a0 != 0)
        {
            fold(0xe117_04a0);
            for emitter in &self.emitters {
                fold(u32::from(emitter.halt_flags_4a0));
            }
        }
        if self.engines.iter().any(|engine| engine.halt_flags_b28 != 0) {
            fold(0xe117_0b28);
            for engine in &self.engines {
                fold(u32::from(engine.halt_flags_b28));
            }
        }
    }

    /// Include retained birth attenuation before any particle exposes it.
    pub fn fold_attenuation_digest(&self, fold: &mut dyn FnMut(u32)) {
        if !self
            .emitters
            .iter()
            .any(|emitter| emitter.parameters.colour_attenuation.source_flags != [0; 4])
        {
            return;
        }
        fold(0xe117_040c);
        fold(self.emitters.len() as u32);
        for emitter in &self.emitters {
            let attenuation = emitter.parameters.colour_attenuation;
            fold(u32::from_le_bytes(attenuation.source_flags));
            fold(attenuation.distance.to_bits());
            for angle in attenuation.angles {
                fold(angle.to_bits());
            }
            fold(attenuation.outer_cos_squared.to_bits());
            fold(attenuation.inverse_cos_squared_span.to_bits());
        }
    }

    pub fn set_live_frame(
        &mut self,
        emitter: usize,
        emitter_matrix: Matrix,
        engine: Option<Matrix>,
    ) {
        let Some(entry) = self.emitters.get_mut(emitter) else {
            return;
        };
        entry.frame.emitter = emitter_matrix;
        let index = entry.engine;
        if let Some(matrix) = engine
            && let Some(engine) = self.engines.get_mut(index)
        {
            engine.matrix = matrix;
        }
        let inverse = self
            .engines
            .get(index)
            .map_or(math::IDENTITY, |engine| math::inverse(&engine.matrix));
        if let Some(entry) = self.emitters.get_mut(emitter) {
            entry.frame.engine_inverse = inverse;
        }
    }

    /// This Run's GetMatrix of the emitter's engine's +0x208 parent, which
    /// the facing gate reads with +0x6C 0x4000 (ViewFrustumCulling 1F4368).
    pub fn set_parent_frame(&mut self, emitter: usize, parent: Matrix) {
        let Some(index) = self.emitters.get(emitter).map(|entry| entry.engine) else {
            return;
        };
        if let Some(engine) = self.engines.get_mut(index) {
            engine.clip_out.parent_world = Some(parent);
        }
    }

    /// This Run's world matrix of the emitter's volume-11 polygon object,
    /// which Emit refreshes before reading it (1FA828..1FA8BC).
    pub fn set_mesh_frame(&mut self, emitter: usize, mesh: Matrix) {
        if let Some(entry) = self.emitters.get_mut(emitter)
            && entry.mesh.is_some()
        {
            entry.frame.mesh = Some(mesh);
        }
    }

    fn spawn_one(
        &mut self,
        index: usize,
        random: &mut ParticleRandom<&mut crate::rng::EngineRandom>,
    ) {
        self.spawn_one_with(index, &spawn::Overrides::default(), random);
    }

    fn spawn_one_with(
        &mut self,
        index: usize,
        overrides: &spawn::Overrides,
        random: &mut ParticleRandom<&mut crate::rng::EngineRandom>,
    ) {
        let Some(emitter) = self.emitters.get(index) else {
            return;
        };
        let engine_index = emitter.engine;
        let Some(engine_len) = (engine_index < self.engines.len()).then_some(engine_index) else {
            return;
        };
        let frame = self.emitters[index].frame;
        let parameters = self.emitters[index].parameters.clone();
        let mesh = self.emitters[index].mesh.clone();
        // Rule 1: the volume is drawn here, before any slot exists.
        let outcome = spawn::begin_with_mesh(
            &parameters,
            &frame,
            overrides,
            mesh.as_deref(),
            random,
            &mut self.diagnostics,
        );
        let (local, world, normal) = match outcome {
            SpawnOutcome::Abandoned(reason) => {
                self.report.events.push(ParticleEvent::Dropped {
                    engine: engine_len,
                    emitter: index,
                    reason,
                });
                return;
            }
            SpawnOutcome::Ready {
                local,
                world,
                normal,
            } => (local, world, normal),
        };
        let Some(slot) = self.engines[engine_len].pool.allocate() else {
            self.report.events.push(ParticleEvent::Dropped {
                engine: engine_len,
                emitter: index,
                reason: DropReason::PoolFull,
            });
            return;
        };
        let spawned = spawn::finish_with_normal(
            &parameters,
            &frame,
            local,
            world,
            normal,
            overrides,
            random,
            &mut self.diagnostics,
        );
        let engine = &mut self.engines[engine_len];
        engine.pool.position[slot] = spawned.position;
        engine.pool.orbit[slot] = spawned.orbit;

        engine.pool.previous[slot] = spawned.position;
        engine.pool.colour[slot] = spawned.colour;

        engine.pool.previous_colour[slot] = spawned.colour;
        engine.pool.initialize_trail(slot);
        engine.pool.velocity[slot] = spawned.velocity;
        engine.pool.acceleration[slot] = spawned.acceleration;
        engine.pool.travel[slot] = [0.0; 4];
        engine.pool.colour_speed[slot] = spawned.colour_speed;
        engine.pool.colour_accel[slot] = spawned.colour_accel;
        // Emit writes lane w only through an installed filter-size setter
        // (USA 1FD990..1FDA60); otherwise the slot's element keeps it. The
        // element storage is the pool's own array, which Alloc (USA 244AF0)
        // builds with a vtable-only constructor (245050) over uncleared
        // MallocHigh memory, so a never-used slot starts here at this pool's
        // zero.
        let lane_w = engine.pool.rotation[slot][3];
        engine.pool.rotation[slot] = spawned.rotation;
        if spawned.keeps_lane_w {
            engine.pool.rotation[slot][3] = lane_w;
        }
        engine.pool.rotation_speed[slot] = spawned.rotation_speed;
        engine.pool.owner[slot] = index as u16;

        engine.pool.frame_reversed[slot] = false;
        let bounded = spawned
            .record
            .clamp(0, engine.sequence.len().saturating_sub(1) as i32);
        engine.pool.frame[slot] = bounded;
        engine.pool.frame_time[slot] = engine
            .sequence
            .get(bounded.max(0) as usize)
            .map(SpriteRecord::duration_seconds)
            .unwrap_or(0.0);
        engine.pool.loop_count[slot] = 0;
        self.report.events.push(ParticleEvent::Born {
            engine: engine_len,
            emitter: index,
            slot,
        });
    }

    fn run_engine(
        &mut self,
        index: usize,
        dt: f32,
        random: &mut ParticleRandom<&mut crate::rng::EngineRandom>,
    ) {
        if dt == 0.0 {
            return;
        }
        // 201028..2010F4: the empty sphere, then the clip-out freeze.
        if !self.engines[index].clip_out.admits_run(dt) {
            return;
        }
        self.engines[index].drawn_count = 0;

        let dt = dt * self.engines[index].speed_rate;

        let (life, life_param, has_colour, loop_mode) = {
            let engine = &self.engines[index];
            (
                engine.life,
                engine.life_param,
                engine.has_colour,
                engine.loop_mode,
            )
        };
        let inherit = self.engines[index].inherit;
        let repeat = self.engines[index].repeat;
        let mut live = std::mem::take(&mut self.live_scratch);
        let mut dead = std::mem::take(&mut self.dead_scratch);
        live.clear();
        dead.clear();
        live.extend(self.engines[index].pool.live_slots());
        let mut bounds = clip_out::Bounds::EMPTY;
        for slot in live.iter().copied() {
            let engine = &mut self.engines[index];
            // Rule 3: the texture pass first, and it owns life mode 4.
            let sequence = std::mem::take(&mut engine.sequence);
            let killed = step::step_texture(
                &mut engine.pool,
                slot,
                dt,
                &sequence,
                loop_mode,
                life,
                life_param,
            );
            engine.sequence = sequence;
            if killed {
                dead.push((slot, DeathCause::TextureLoop));

                continue;
            }
            let source = usize::from(self.engines[index].pool.owner[slot]);
            let connection = self
                .emitters
                .get(source)
                .map_or(0, |emitter| u32::from(emitter.parameters.connection));

            self.engines[index].drawn_count =
                self.engines[index].drawn_count.wrapping_add(connection);
            let alpha_step = self
                .emitters
                .get(source)
                .map_or(0.0, |emitter| emitter.parameters.tail_alpha_step);
            self.engines[index].pool.advance_trail(slot, alpha_step);
            // Rule 4 lives inside this call.
            let cause = step::step_motion(
                &mut self.engines[index].pool,
                slot,
                dt,
                has_colour,
                life,
                life_param,
            );
            {
                // The moved head joins the extent before its death test.
                let pool = &self.engines[index].pool;
                bounds.include_element(pool.position[slot]);
                for tail in pool.trails.get(slot).into_iter().flatten() {
                    bounds.include_vertex(tail.position);
                }
            }
            let cause = cause.or_else(|| {
                let engine = &self.engines[index];
                if life == Life::Plane {
                    step::plane_death(engine.pool.position[slot], &engine.matrix, life_param)
                } else {
                    None
                }
            });
            if let Some(cause) = cause {
                // Procedure clears the alive bit before Inherit. A child
                // attached to this same pool may reuse this slot immediately;
                // deferred retirement would drop or later kill that child.
                self.engines[index].pool.kill(slot);
                dead.push((slot, cause));

                if let Some(binding) = inherit {
                    self.inherit_emit(index, slot, binding, false, random);
                }
            }

            if let Some(binding) = repeat
                && self.engines[index].pool.velocity[slot][3] <= 0.0
            {
                self.inherit_emit(index, slot, binding, true, random);

                self.engines[index].pool.velocity[slot][3] = binding.cycle;
            }
        }
        for (slot, cause) in dead.iter().copied() {
            if cause == DeathCause::TextureLoop {
                self.engines[index].pool.kill(slot);
            }
            self.report.events.push(ParticleEvent::Died {
                engine: index,
                slot,
                cause,
            });
        }
        live.clear();
        dead.clear();
        self.live_scratch = live;
        self.dead_scratch = dead;
        self.engines[index].clip_out.finish_run(&bounds);
    }

    fn inherit_emit(
        &mut self,
        engine: usize,
        slot: usize,
        binding: InheritBinding,
        repeat: bool,
        random: &mut ParticleRandom<&mut crate::rng::EngineRandom>,
    ) {
        let overrides = {
            let Some(source) = self.engines.get(engine) else {
                return;
            };
            let matrix = source.matrix;
            let flags = binding.flags;
            let position = (flags & parameters::Inherit::POSITION != 0).then(|| {
                let stored = source.pool.position[slot];
                math::transform([stored[0], stored[1], stored[2], 1.0], &matrix)
            });
            let velocity = (flags & parameters::Inherit::VELOCITY != 0).then(|| {
                let rotated = math::rotate(source.pool.velocity[slot], &matrix);
                if repeat {
                    let rate = binding.speed_rate;
                    [rotated[0] * rate, rotated[1] * rate, rotated[2] * rate, 0.0]
                } else {
                    rotated
                }
            });
            let acceleration = (flags & parameters::Inherit::ACCELERATION != 0)
                .then(|| math::rotate(source.pool.acceleration[slot], &matrix));
            let colour = (!repeat && flags & parameters::Inherit::COLOUR != 0)
                .then(|| source.pool.colour[slot]);
            spawn::Overrides {
                position,
                velocity,
                acceleration,
                colour,
            }
        };
        for _ in 0..binding.count {
            self.spawn_one_with(binding.emitter, &overrides, random);
        }
    }

    /// Live particles of one engine, ascending by slot: the order both the
    /// integrator and the draw walk use.
    pub fn live(&self, engine: usize) -> impl Iterator<Item = usize> + '_ {
        self.engines
            .get(engine)
            .into_iter()
            .flat_map(|engine| engine.pool.live_slots())
    }
}

fn invalid(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
