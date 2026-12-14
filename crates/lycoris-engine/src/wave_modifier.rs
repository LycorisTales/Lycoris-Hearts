//! The wave modifier (FSS 0x46) and normal wave modifier (0x47): grid
//! simulations the modifier manager (task level 11) steps once per run while
//! its object is drawn. Prepare advances the grid; apply hands it to the
//! renderer, which writes each vertex from its record's cell list.
use crate::animation_colour::ColourObjectId;
use crate::rng::EngineRandom;
use lycoris_formats::{chain, fps, model, physique, ssf};
use std::{io, sync::Arc};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum WaveKind {
    /// Scalar heights: apply replaces vertex y and the normal.
    Height,
    /// A vector field: apply replaces the normal.
    Normal,
}

/// One attached wave modifier and the immutable half of its data.
#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WaveOwner {
    pub mesh: ColourObjectId,
    pub modifier_node: usize,
    pub kind: WaveKind,
    pub width: u32,
    pub height: u32,
    pub scale: f32,
    pub speed: f32,
    pub drop: f32,
    pub random_drop: bool,
    pub unmasked: bool,
    /// Payload `+0x20`, one raw word per cell.
    #[serde_as(as = "crate::snapshot::Shared")]
    pub mask: Arc<[u32]>,
    /// NormalWave only: the mesh's normals copied into their cells in record
    /// and vertex order (Apply's first pass, last write wins).
    #[serde_as(as = "Option<crate::snapshot::Shared>")]
    pub seed: Option<Arc<[[f32; 4]]>>,
    /// The FSS tree's ordinal in the package.
    #[serde(default)]
    pub tree: u32,
    /// The mesh's name (NUL padded), category and type.
    #[serde(default)]
    pub name: [u8; 16],
    #[serde(default)]
    pub category: u8,
    #[serde(default)]
    pub node_type: u8,
    /// Another mesh instances this one: tree creation sets its modifier mode
    /// 2, so it runs while hidden.
    #[serde(default)]
    pub instanced: bool,
    /// The mesh object's sphere, as the view frustum cull tests it.
    #[serde(default)]
    pub sphere: ([f32; 3], f32),
    #[serde(default)]
    pub facing: crate::clip_out_model::FacingGate,
    /// The mesh's matrix with the authored channels and no Root shift.
    #[serde(default)]
    pub static_world: Option<crate::dynamics::Matrix>,
    /// The mesh's category-3 Root ancestor, in its own tree.
    #[serde(default)]
    pub root: Option<u32>,
}

impl WaveOwner {
    fn stride(&self) -> usize {
        self.width as usize + 2
    }
    fn rows(&self) -> usize {
        self.height as usize + 2
    }
    fn cells(&self) -> usize {
        self.stride() * self.rows()
    }
    /// The mask is a float equality test: -0.0 and +0.0 both mask the cell.
    fn mask_float(&self, cell: usize) -> f32 {
        f32::from_bits(self.mask[cell])
    }
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct WaveLayout {
    pub owners: Vec<WaveOwner>,
    /// The package's lens flare nodes (FSS 0x16), built with the tree.
    pub lens_flares: Vec<crate::lens_flare::LensFlareOwner>,
    /// The package's circle and omni wind nodes (FSS 0x1B/0x1C).
    pub force_emitters: Vec<crate::world::world_wind::ForceEmitterNode>,
}

impl WaveLayout {
    pub fn from_package(package: &[u8]) -> io::Result<Self> {
        let segments = chain::segments(package, 65_536)?;
        let limits = physique::ModifierLimits::default();
        let mut owners = Vec::new();
        for (ordinal, tree_segment) in segments
            .iter()
            .filter(|segment| segment.magic == *b"FSS\0")
            .enumerate()
        {
            let tree = ssf::parse(tree_segment, 65_536, 65_536)?;
            let mut hierarchy = None;
            for (index, node) in tree.nodes.iter().enumerate() {
                let kind = match node.node_type() {
                    physique::NODE_WAVE => WaveKind::Height,
                    physique::NODE_NORMAL_WAVE => WaveKind::Normal,
                    _ => continue,
                };
                let Ok(parent) = usize::try_from(node.parent()?) else {
                    continue;
                };
                if parent == index || parent >= tree.nodes.len() {
                    continue;
                }
                let Some(target) = node.referenced_segment(&segments)? else {
                    continue;
                };
                let segment = segments
                    .get(target)
                    .ok_or_else(|| invalid("wave segment outside package"))?;
                let wave = physique::parse_wave(segment, limits)?;
                let mask = (0..wave.cells())
                    .map(|cell| wave.mask_word(cell))
                    .collect::<io::Result<Vec<_>>>()?;
                let seed = if kind == WaveKind::Normal {
                    Some(seed_normals(&tree, &segments, parent, &wave)?)
                } else {
                    None
                };
                if hierarchy.is_none() {
                    hierarchy = Some(tree.hierarchy().ok().map(|hierarchy| hierarchy.parents));
                }
                let parents = hierarchy.as_ref().and_then(Option::as_deref);
                let place = MeshPlace::new(&tree, &segments, parents, parent);
                owners.push(WaveOwner {
                    mesh: ColourObjectId {
                        tree_offset: tree_segment.offset,
                        node: parent,
                    },
                    modifier_node: index,
                    kind,
                    width: wave.width,
                    height: wave.height,
                    scale: wave.scale,
                    speed: wave.speed,
                    drop: wave.drop,
                    random_drop: wave.random_drop,
                    unmasked: wave.unmasked,
                    mask: mask.into(),
                    seed: seed.map(Into::into),
                    tree: u32::try_from(ordinal).map_err(io::Error::other)?,
                    name: place.name,
                    category: place.category,
                    node_type: place.node_type,
                    instanced: place.instanced,
                    sphere: place.sphere,
                    facing: crate::clip_out_model::FacingGate::new(
                        &tree,
                        parents.unwrap_or_default(),
                        parent,
                        !tree
                            .commands
                            .iter()
                            .any(|cmd| cmd.opcode == 4 && cmd.payload.get(0x1d) == Some(&1)),
                    ),
                    static_world: place.static_world,
                    root: place.root,
                });
            }
        }
        Ok(Self {
            owners,
            lens_flares: crate::lens_flare::owners_from_package(package)?,
            force_emitters: crate::world::world_wind::force_emitters_from_package(package)?,
        })
    }
}

/// What the gate and the culling read of a wave's mesh object.
struct MeshPlace {
    name: [u8; 16],
    category: u8,
    node_type: u8,
    instanced: bool,
    sphere: ([f32; 3], f32),
    static_world: Option<crate::dynamics::Matrix>,
    root: Option<u32>,
}

impl MeshPlace {
    fn new(
        tree: &ssf::Tree<'_>,
        segments: &[chain::Segment<'_>],
        parents: Option<&[Option<usize>]>,
        mesh: usize,
    ) -> Self {
        let node = &tree.nodes[mesh];
        let mut name = [0; 16];
        for (slot, byte) in name.iter_mut().zip(node.name.unwrap_or_default()) {
            *slot = *byte;
        }
        // Tree creation marks only the immediate source of a type-1/8 instance.
        let instanced = tree.nodes.iter().any(|candidate| {
            matches!(candidate.node_type(), 1 | 8)
                && candidate.spf_source_reference().ok().flatten() == Some(mesh)
        });
        // A tree without the authored scale-flag word forces the inherit bits.
        let inherit = !tree
            .commands
            .iter()
            .any(|command| command.opcode == 4 && command.payload.get(0x1d) == Some(&1));
        let static_world = parents.and_then(|parents| {
            crate::world::occlusion::node_world(tree, parents, mesh, None, inherit)
        });
        let mut root = None;
        if let Some(parents) = parents {
            let mut current = Some(mesh);
            for _ in 0..=tree.nodes.len() {
                let Some(at) = current else { break };
                if tree.nodes.get(at).is_some_and(|node| node.category() == 3) {
                    root = u32::try_from(at).ok();
                    break;
                }
                current = parents.get(at).copied().flatten();
            }
        }
        Self {
            name,
            category: node.category(),
            node_type: node.node_type(),
            instanced,
            sphere: crate::clip_out_model::mesh_sphere(tree, mesh, segments),
            static_world,
            root,
        }
    }
}

/// The mesh's records in SPF order, as the modifier transform hands them to the apply step.
fn seed_normals(
    tree: &ssf::Tree<'_>,
    segments: &[chain::Segment<'_>],
    mesh_node: usize,
    wave: &physique::WaveModifier<'_>,
) -> io::Result<Vec<[f32; 4]>> {
    let mut seed = vec![[0.0; 4]; wave.cells()];
    let source = tree.spf_attachment_source(mesh_node)?;
    let Some(fps_index) = tree.nodes[source].referenced_segment(segments)? else {
        return Ok(seed);
    };
    let segment = segments
        .get(fps_index)
        .ok_or_else(|| invalid("wave mesh outside package"))?;
    if segment.magic != *b"FPS\0" {
        return Ok(seed);
    }
    let prepared = model::prepare(
        segment,
        fps::POSITION_DIVISOR,
        fps::Record::polygon_vif_profile(),
        model::Limits {
            records: 65_536,
            vertices: 4 * 1024 * 1024,
            triangles: 4 * 1024 * 1024,
        },
    )?;
    let counts: Vec<usize> = prepared
        .meshes
        .iter()
        .map(|mesh| mesh.geometry.positions.len())
        .collect();
    for (mesh, cells) in prepared.meshes.iter().zip(wave.record_cells(&counts)?) {
        let Some(normals) = &mesh.geometry.normals else {
            continue;
        };
        for (normal, cell) in normals.iter().zip(cells) {
            seed[usize::from(cell)] = [normal[0], normal[1], normal[2], 0.0];
        }
    }
    Ok(seed)
}

/// The live grids of one owner.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WaveState {
    /// Heights (x lane) or the normal field.
    pub field: Vec<[f32; 4]>,
    /// Velocities.
    pub velocity: Vec<[f32; 4]>,
    /// The height wave's per-cell normals, interior cells only.
    pub normals: Vec<[f32; 4]>,
    /// The normal wave is simulating; `armed` is set by apply.
    pub active: bool,
    pub armed: bool,
}

impl WaveState {
    pub(crate) fn impact(&mut self, owner: &WaveOwner, point: [f32; 2], force: [f32; 3]) {
        use crate::camera_runtime::r5900::{add, div, mul, sub};
        let [x, z] = point;
        let s = owner.scale;
        if !(s > 0.
            && x >= 0.
            && z >= 0.
            && x <= mul(s, owner.width.saturating_sub(1) as f32)
            && z <= mul(s, owner.height.saturating_sub(1) as f32))
        {
            return;
        }
        let i = div(x, s) as usize;
        let j = div(z, s) as usize;
        let dx = div(sub(x, mul(i as f32, s)), s);
        let dz = div(sub(z, mul(j as f32, s)), s);
        let stride = owner.stride();
        let base = (j + 1) * stride + i + 1;
        for (index, weight) in [
            (base, mul(sub(1., dx), sub(1., dz))),
            (base + 1, mul(dx, sub(1., dz))),
            (base + stride, mul(sub(1., dx), dz)),
            (base + stride + 1, mul(dx, dz)),
        ] {
            if let Some(cell) = self.velocity.get_mut(index) {
                for lane in 0..3 {
                    cell[lane] = add(cell[lane], mul(force[lane], weight));
                }
            }
        }
    }

    #[must_use]
    pub fn new(owner: &WaveOwner) -> Self {
        let cells = owner.cells();
        Self {
            field: vec![[0.0; 4]; cells],
            velocity: vec![[0.0; 4]; cells],
            normals: if owner.kind == WaveKind::Height {
                vec![[0.0; 4]; cells]
            } else {
                Vec::new()
            },
            active: false,
            armed: false,
        }
    }

    /// The modifier's prepare step, then its apply step's state change, for one Run.
    pub fn run(&mut self, owner: &WaveOwner, dt: f32, random: &mut EngineRandom) {
        match owner.kind {
            WaveKind::Height => self.prepare_height(owner, dt, random),
            WaveKind::Normal => {
                // An armed modifier starts simulating.
                if self.armed {
                    self.active = true;
                }
                if self.active {
                    self.prepare_normal(owner, dt, random);
                } else if let Some(seed) = &owner.seed {
                    // Apply copies the mesh normals in and arms.
                    self.field.copy_from_slice(seed);
                    self.armed = true;
                }
            }
        }
    }

    /// Advances the height wave.
    fn prepare_height(&mut self, owner: &WaveOwner, dt: f32, random: &mut EngineRandom) {
        let stride = owner.stride();
        let rows = owner.rows();
        if owner.random_drop {
            let x = random.draw_modulo(owner.width) as usize + 1;
            let y = random.draw_modulo(owner.height) as usize + 1;
            self.velocity[y * stride + x][0] += owner.drop;
        }
        let step = owner.speed * dt;
        for row in 1..rows - 1 {
            for column in 1..stride - 1 {
                let k = row * stride + column;
                if !owner.unmasked && owner.mask_float(k) == 0.0 {
                    continue;
                }
                let h = |cell: usize| self.field[cell][0];
                let mut lap = h(k - 1) + h(k + 1);
                lap += h(k - stride);
                let centre = 4.0 * h(k);
                lap += h(k + stride);
                lap -= centre;
                let advanced = self.velocity[k][0] + lap * step;
                self.velocity[k][0] = if owner.unmasked {
                    advanced
                } else {
                    owner.mask_float(k) * advanced
                };
            }
        }
        for k in 0..owner.cells() {
            if owner.mask_float(k) == 0.0 {
                continue;
            }
            self.field[k][0] += dt * self.velocity[k][0];
        }
        // Normals from central differences.
        let lift = -owner.scale;
        for row in 1..rows - 1 {
            for column in 1..stride - 1 {
                let k = row * stride + column;
                let h = |cell: usize| self.field[cell][0];
                let n = [h(k + 1) - h(k - 1), lift, h(k + stride) - h(k - stride)];
                let length = ((n[0] * n[0] + n[1] * n[1]) + n[2] * n[2]).sqrt();
                let q = 1.0 / length;
                self.normals[k] = [n[0] * q, n[1] * q, n[2] * q, 0.0];
            }
        }
    }

    /// Advances the normal wave, once active.
    fn prepare_normal(&mut self, owner: &WaveOwner, dt: f32, random: &mut EngineRandom) {
        let stride = owner.stride();
        let rows = owner.rows();
        if owner.random_drop {
            let x = random.draw_modulo(owner.width) as usize + 1;
            let y = random.draw_modulo(owner.height) as usize + 1;
            let k = y * stride + x;
            for lane in 0..3 {
                let jitter = 0.02 * (random.draw_float() - 0.5);
                self.velocity[k][lane] += owner.drop * jitter;
            }
        }
        let step = owner.speed * dt;
        let centre_step = 4.0 * step;
        if stride >= 3 {
            for row in 1..rows - 1 {
                for column in 1..stride - 1 {
                    let k = row * stride + column;
                    let mask = owner.mask[k];
                    if !owner.unmasked && mask == 0 {
                        continue;
                    }
                    let f = &self.field;
                    let lap: [f32; 3] = std::array::from_fn(|lane| {
                        let mut acc = f[k - 1][lane] * step;
                        acc += f[k + 1][lane] * step;
                        acc += f[k - stride][lane] * step;
                        acc += f[k + stride][lane] * step;
                        acc - f[k][lane] * centre_step
                    });
                    let v = &mut self.velocity[k];
                    if owner.unmasked {
                        for lane in 0..3 {
                            v[lane] += lap[lane];
                        }
                    } else {
                        let m = f32::from_bits(mask);
                        for lane in 0..3 {
                            v[lane] = v[lane] * m + lap[lane] * m;
                        }
                    }
                }
            }
        }
        for k in 0..owner.cells() {
            if owner.mask[k] == 0 {
                continue;
            }
            for lane in 0..4 {
                self.field[k][lane] += self.velocity[k][lane] * dt;
            }
        }
    }

    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        for row in self.field.iter().chain(&self.velocity).chain(&self.normals) {
            for lane in row {
                fold(lane.to_bits());
            }
        }
        fold(u32::from(self.active) | (u32::from(self.armed) << 1));
    }

    pub fn retained_bytes(&self) -> usize {
        (self.field.capacity() + self.velocity.capacity() + self.normals.capacity())
            * std::mem::size_of::<[f32; 4]>()
    }
}

/// One model's wave owners and grids, keyed by the model they came from.
#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WaveRuntime {
    pub disk: lycoris_core::DiskIndex,
    pub selector: Option<u8>,
    #[serde_as(as = "crate::snapshot::Shared")]
    pub layout: Arc<WaveLayout>,
    pub states: Vec<WaveState>,
    /// The tree's lens flare elements; their streaks were drawn when the
    /// model was attached.
    #[serde_as(as = "crate::snapshot::Shared")]
    pub lens_flares: Arc<[crate::lens_flare::LensFlarePresentation]>,
    /// The tree's place in the level-11 task list: attaching a modifier
    /// appends the object's modifier manager, and the list is walked oldest
    /// first. Allocated when the tree is created; 0 sorts first.
    #[serde(default)]
    pub task_serial: u64,
    /// The tree's circle/omni winds and their Run state.
    #[serde(default)]
    pub force_emitters: Vec<crate::world::world_wind::ForceEmitterState>,
}

impl WaveRuntime {
    #[must_use]
    pub fn new(
        disk: lycoris_core::DiskIndex,
        selector: Option<u8>,
        layout: Arc<WaveLayout>,
        random: &mut EngineRandom,
    ) -> Self {
        let states = layout.owners.iter().map(WaveState::new).collect();
        let lens_flares = crate::lens_flare::create(&layout.lens_flares, random);
        let force_emitters = layout
            .force_emitters
            .iter()
            .copied()
            .map(crate::world::world_wind::ForceEmitterState::new)
            .collect();
        Self {
            disk,
            selector,
            layout,
            states,
            lens_flares,
            task_serial: 0,
            force_emitters,
        }
    }
    /// Each owner's modifier manager Run; an owner marked in `skip` does not
    /// run.
    pub fn run(&mut self, dt: f32, random: &mut EngineRandom, skip: &[bool]) {
        let owners = self.layout.owners.iter().zip(&mut self.states);
        for (index, (owner, state)) in owners.enumerate() {
            // A hidden mesh's modifier manager skips its Run: no prepare,
            // apply or Random draw.
            if skip.get(index) == Some(&true) {
                continue;
            }
            state.run(owner, dt, random);
        }
    }
    #[must_use]
    pub fn rows(&self) -> Vec<WavePresentation> {
        self.layout
            .owners
            .iter()
            .zip(&self.states)
            .filter_map(|(owner, state)| WavePresentation::publish(owner, state))
            .collect()
    }
    pub fn retained_bytes(&self) -> usize {
        self.states.iter().map(WaveState::retained_bytes).sum()
    }
    /// Put each reported flare coverage row on its flare's
    /// presentation (see `crate::lens_flare::FlareCoverage`); a flare with no
    /// row carries none. The rows are stamped with their boundary tick, so a
    /// later picture never seeds from them.
    pub fn set_lens_flare_coverage<'a>(
        &mut self,
        rows: impl Iterator<Item = &'a crate::lens_flare::FlareCoverage> + Clone,
    ) {
        let flares = self
            .lens_flares
            .iter()
            .map(|flare| crate::lens_flare::LensFlarePresentation {
                coverage: rows.clone().find(|row| row.id == flare.id).copied(),
                ..flare.clone()
            })
            .collect();
        self.lens_flares = flares;
    }
}

/// What the apply step writes this Run, for one owner.
#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WavePresentation {
    pub mesh: ColourObjectId,
    pub modifier_node: usize,
    pub kind: WaveKind,
    /// Heights (x lane) or normal vectors, per cell.
    #[serde_as(as = "crate::snapshot::Shared")]
    pub field: Arc<[[f32; 4]]>,
    /// Wave's per-cell normals; empty for NormalWave.
    #[serde_as(as = "crate::snapshot::Shared")]
    pub normals: Arc<[[f32; 4]]>,
}

impl WavePresentation {
    /// `None` while a NormalWave has not started: the apply step copies the mesh's own
    /// normals into its grid and leaves the vertices unchanged.
    #[must_use]
    pub fn publish(owner: &WaveOwner, state: &WaveState) -> Option<Self> {
        if owner.kind == WaveKind::Normal && !state.active {
            return None;
        }
        Some(Self {
            mesh: owner.mesh,
            modifier_node: owner.modifier_node,
            kind: owner.kind,
            field: state.field.clone().into(),
            normals: state.normals.clone().into(),
        })
    }

    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(self.mesh.tree_offset as u32);
        fold(self.mesh.node as u32);
        fold(self.modifier_node as u32);
        for row in self.field.iter().chain(self.normals.iter()) {
            for lane in row {
                fold(lane.to_bits());
            }
        }
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
#[path = "../tests/unit/wave_modifier/tests.rs"]
mod tests;
