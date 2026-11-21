use crate::{
    auto_rate::CharaAutoRate,
    auto_rate_named::AutoRateModelLayout,
    dynamics::{Matrix, transform_point},
};
use lycoris_formats::{chain, rta, ssf};
use std::{io, sync::Arc};
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Node {
    pub data: rta::Node,
    pub name: [u8; 16],
    pub object: Option<usize>,
    pub children: Vec<usize>,
}
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Pack {
    pub map: u32,
    pub nodes: Vec<Node>,
    pub volumes: Vec<rta::Volume>,
    pub descendants: Vec<Vec<usize>>,
    /// The same FSS tree as the background handler's entries, which the
    /// background auto-rate manager's by-name forms walk (command 0x4D).
    pub auto_rate: AutoRateModelLayout,
    /// The scene's SPF palette animations (kind 2), which the palette-morph
    /// value get and set read and write by id. Meshes are keyed by the first
    /// FSS segment's offset.
    pub palette: crate::animation_texture_modifier::TextureModifierLayout,
    pub palette_tree_offset: usize,
    /// The scene's wave modifiers (FSS 0x46/0x47).
    pub waves: crate::wave_modifier::WaveLayout,
    /// The tree's projector nodes (type 0x14).
    #[serde(default)]
    pub projectors: Vec<crate::projector::ProjectorNode>,
    /// The tree's projector box nodes (type 0x15), the targets.
    #[serde(default)]
    pub project_boxes: Vec<crate::projector::ProjectBoxNode>,
    /// FSS opcode 6 contexts as (one-based index, log2 size), square
    /// (`1 << (exponent + 6)`).
    #[serde(default)]
    pub multipass_sizes_log2: Vec<(u8, [u8; 2])>,
}
impl Pack {
    pub fn decode(map: u32, scene: &[u8], collision: &[u8]) -> io::Result<Option<Self>> {
        let tree = rta::from_collision_chain(collision, 65536, 65536, 65536)?;
        let segments = chain::segments(scene, 65536)?;
        let Some(segment) = segments.iter().find(|s| s.magic == *b"FSS\0") else {
            return Ok(None);
        };
        let auto_rate = AutoRateModelLayout::from_segment(segment)?;
        let waves = crate::wave_modifier::WaveLayout::from_package(scene)?;
        let palette_tree_offset = segment.offset;
        let mut palette =
            crate::animation_texture_modifier::TextureModifierLayout::from_package(scene)?;
        palette.owners.retain(|owner| {
            owner.mesh.tree_offset == palette_tree_offset
                && matches!(
                    owner.value,
                    crate::animation_texture_modifier::TextureModifierValue::Palette { .. }
                )
        });
        let (projectors, project_boxes, multipass_sizes_log2) = {
            let tree = ssf::parse(segment, 65536, 65536)?;
            let projectors = crate::projector::projector_nodes(scene, &segments, &tree);
            let project_boxes = crate::projector::project_box_nodes(&segments, &tree);
            // Only a tree with projectors needs the sizes; a malformed table
            // leaves them out rather than refusing the map.
            let multipass = if projectors.is_empty() {
                Vec::new()
            } else {
                tree.multipass_contexts()
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|context| {
                        let log2 = u8::try_from(context.dimension.trailing_zeros()).ok()?;
                        Some((context.one_based_index, [log2, log2]))
                    })
                    .collect()
            };
            (projectors, project_boxes, multipass)
        };
        let scene = ssf::parse(segment, 65536, 65536)?;
        let hierarchy = scene.hierarchy()?;
        let names: Vec<[u8; 16]> = scene
            .nodes
            .iter()
            .map(|n| {
                let mut out = [0; 16];
                for (a, b) in out.iter_mut().zip(n.name.unwrap_or_default()) {
                    *a = *b;
                }
                out
            })
            .collect();
        let mut descendants = vec![Vec::new(); names.len()];
        for i in 0..names.len() {
            let mut current = Some(i);
            while let Some(parent) = current {
                descendants[parent].push(i);
                current = hierarchy.parents[parent];
            }
        }
        let nodes = tree
            .nodes
            .iter()
            .enumerate()
            .map(|(i, data)| {
                let mut name = [0; 16];
                if let Ok(n) = tree.name_of(i) {
                    for (a, b) in name.iter_mut().zip(n.bytes) {
                        *a = *b;
                    }
                }
                Ok(Node {
                    data: *data,
                    name,
                    object: names.iter().position(|n| *n == name),
                    children: tree.children(i)?,
                })
            })
            .collect::<io::Result<Vec<_>>>()?;
        Ok(Some(Self {
            map,
            nodes,
            volumes: tree.volumes,
            descendants,
            auto_rate,
            palette,
            palette_tree_offset,
            waves,
            projectors,
            project_boxes,
            multipass_sizes_log2,
        }))
    }
}
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Target {
    Camera,
    Character(u32, u32),
}
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Config {
    pub target: Target,
    pub index: u32,
    pub offset: [f32; 3],
    pub duration: f32,
    pub radius: f32,
    pub flags: u32,
}
/// One renderer object's retained colour-rate RGB (indices 0..=2 multiplied),
/// visibility and scale written by the background auto-rate manager.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ObjectRate {
    pub node: usize,
    pub colour: [f32; 3],
    pub visibility: Option<f32>,
    pub scale: Option<[f32; 3]>,
}
#[serde_with::serde_as]
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct State {
    #[serde_as(as = "Option<crate::snapshot::Shared>")]
    pub pack: Option<Arc<Pack>>,
    pub config: Option<Config>,
    pub force_visible: bool,
    /// Camera commands 0x50, 0x51 and 0x52 set this on a cut; the next
    /// capture fades in 0 frames.
    pub instant: bool,
    pub rates: Vec<CharaAutoRate>,
    /// The live morph parameter of each `Pack::palette` owner that a
    /// background palette morph has written, in owner order; `None` keeps the
    /// authored record.
    pub palette: Vec<Option<f32>>,
    /// One live grid per `Pack::waves` owner.
    pub waves: Vec<crate::wave_modifier::WaveState>,
    /// Each `Pack::waves` owner mesh's culled bit (0x10) as the last culling
    /// walk left it.
    pub wave_culled: Vec<bool>,
    /// The tree's lens-flare elements, built once per attached map.
    #[serde_as(as = "Option<crate::snapshot::Shared>")]
    pub lens_flares: Option<Arc<[crate::lens_flare::LensFlarePresentation]>>,
    /// Each map flare's coverage state (window and coverage value) at the
    /// boundary a saved state was taken at, as the renderer reported
    /// it. It holds for that boundary only: the next Run's
    /// [`Self::create_lens_flares`] drops it. Not part of any digest.
    pub lens_flare_coverage: Vec<crate::lens_flare::FlareCoverage>,
    /// The attached map tree's projector-manager entries. Building the tree
    /// adds them when the map attaches; a new map's reset drops them.
    #[serde(default)]
    pub projectors: crate::projector::ProjectorManager,
    /// This Run's projector box targets, for the renderer's projector lookup.
    #[serde(default)]
    pub projector_targets: Vec<(usize, crate::projector::ProjectorTarget)>,
    /// The attached map tree's place in the level-11 modifier task list and
    /// in the force-emitter list (see `WaveRuntime::task_serial`); 0 sorts first.
    #[serde(default)]
    pub modifier_task: u64,
}
impl State {
    pub fn retained_bytes(&self) -> usize {
        self.rates.capacity() * std::mem::size_of::<CharaAutoRate>()
            + self.palette.capacity() * std::mem::size_of::<Option<f32>>()
            + self.wave_culled.capacity()
            + self
                .waves
                .iter()
                .map(crate::wave_modifier::WaveState::retained_bytes)
                .sum::<usize>()
            + self
                .rates
                .iter()
                .map(CharaAutoRate::retained_bytes)
                .sum::<usize>()
    }
    pub fn attach(&mut self, pack: Arc<Pack>) {
        if self.pack.as_ref().is_none_or(|p| p.map != pack.map) {
            *self = Self::default();
            self.rates
                .resize_with(pack.descendants.len(), Default::default);
            self.palette = vec![None; pack.palette.owners.len()];
            self.waves = pack
                .waves
                .owners
                .iter()
                .map(crate::wave_modifier::WaveState::new)
                .collect();
            // Tree creation leaves a mesh's culled bit clear.
            self.wave_culled = vec![false; pack.waves.owners.len()];
            self.projectors.create_tree(&pack.projectors);
        }
        self.pack = Some(pack);
    }
    pub fn reset(&mut self) {
        if let (Some(pack), Some(c)) = (&self.pack, self.config) {
            for n in &pack.nodes {
                if n.data.broad_channel & 0x80 != 0 {
                    if let Some(i) = n.object {
                        for &j in &pack.descendants[i] {
                            self.rates[j].play_transparency(
                                c.flags,
                                c.index,
                                c.duration,
                                Some(-1.0),
                                1.0,
                            );
                        }
                    }
                }
            }
        }
        self.config = None;
        // The map object display reset clears the whole flag halfword.
        self.force_visible = false;
        self.instant = false;
    }
    /// The first kind-2 animation value of the object with this id, or -1
    /// when it has none.
    pub fn palette_value(&self, node: usize, index: u32) -> f32 {
        let Some(pack) = &self.pack else {
            return -1.0;
        };
        pack.palette
            .owners
            .iter()
            .zip(&self.palette)
            .find(|(owner, _)| owner.mesh.node == node && owner.id == index)
            .map_or(-1.0, |(owner, live)| {
                live.unwrap_or_else(|| match owner.value {
                    crate::animation_texture_modifier::TextureModifierValue::Palette {
                        parameter_bits,
                        ..
                    } => f32::from_bits(parameter_bits),
                    _ => -1.0,
                })
            })
    }
    /// Sets every kind-2 animation with this id.
    pub fn set_palette_value(&mut self, node: usize, index: u32, value: f32) {
        let Some(pack) = &self.pack else {
            return;
        };
        for (owner, live) in pack.palette.owners.iter().zip(&mut self.palette) {
            if owner.mesh.node == node && owner.id == index {
                *live = Some(value);
            }
        }
    }
    /// Each wave modifier's Prepare, then Apply's state change; an owner
    /// marked in `skip` does not run.
    pub fn run_waves(&mut self, dt: f32, random: &mut crate::rng::EngineRandom, skip: &[bool]) {
        let Some(pack) = &self.pack else {
            return;
        };
        for (index, (owner, state)) in pack.waves.owners.iter().zip(&mut self.waves).enumerate() {
            // A hidden mesh's modifier manager skips its Run.
            if skip.get(index) == Some(&true) {
                continue;
            }
            state.run(owner, dt, random);
        }
    }
    /// The attached map's lens flare elements. Each flare's streaks are drawn
    /// the first time the map is seen here. Runs once per Run while the map
    /// has flares, so it also retires any restored coverage: from this Run on
    /// the renderer carries the coverage itself.
    pub fn create_lens_flares(&mut self, random: &mut crate::rng::EngineRandom) {
        self.lens_flare_coverage.clear();
        if self.lens_flares.is_some() {
            return;
        }
        if let Some(pack) = &self.pack {
            self.lens_flares = Some(crate::lens_flare::create(&pack.waves.lens_flares, random));
        }
    }
    /// Record the renderer's flare coverage rows for a saved state. Only rows
    /// for flares of the attached map's tree are kept.
    pub fn set_lens_flare_coverage(&mut self, rows: Vec<crate::lens_flare::FlareCoverage>) {
        let flares = self.lens_flares.clone().unwrap_or_else(|| Arc::from([]));
        self.lens_flare_coverage = rows
            .into_iter()
            .filter(|row| row.actor_slot.is_none() && flares.iter().any(|flare| flare.id == row.id))
            .collect();
    }
    /// The projector manager after this Run, for the renderer.
    pub fn projector_presentation(&self) -> Arc<crate::projector::ProjectorPresentation> {
        Arc::new(crate::projector::ProjectorPresentation {
            manager: self.projectors.clone(),
            targets: self.projector_targets.clone(),
            multipass_sizes_log2: self
                .pack
                .as_ref()
                .map(|pack| pack.multipass_sizes_log2.clone())
                .unwrap_or_default(),
        })
    }
    pub fn lens_flare_rows(&self) -> Arc<[crate::lens_flare::LensFlarePresentation]> {
        let rows = self.lens_flares.clone().unwrap_or_else(|| Arc::from([]));
        if self.lens_flare_coverage.is_empty() {
            return rows;
        }
        rows.iter()
            .map(|flare| crate::lens_flare::LensFlarePresentation {
                coverage: self
                    .lens_flare_coverage
                    .iter()
                    .find(|row| row.id == flare.id)
                    .copied(),
                ..flare.clone()
            })
            .collect()
    }
    pub fn wave_rows(&self) -> Vec<crate::wave_modifier::WavePresentation> {
        let Some(pack) = &self.pack else {
            return Vec::new();
        };
        pack.waves
            .owners
            .iter()
            .zip(&self.waves)
            .filter_map(|(owner, state)| {
                crate::wave_modifier::WavePresentation::publish(owner, state)
            })
            .collect()
    }
    /// The written palette fields, as the renderer's per-record live rows.
    pub fn palette_rows(&self) -> Vec<crate::session::NodePaletteMorphPresentation> {
        let Some(pack) = &self.pack else {
            return Vec::new();
        };
        pack.palette
            .owners
            .iter()
            .zip(&self.palette)
            .filter_map(|(owner, live)| {
                let value = (*live)?;
                let crate::animation_texture_modifier::TextureModifierValue::Palette {
                    variant,
                    ..
                } = owner.value
                else {
                    return None;
                };
                Some(crate::session::NodePaletteMorphPresentation {
                    mesh: owner.mesh,
                    segment_offset: owner.segment_offset,
                    record_offset: owner.record_offset,
                    slot: owner.slot,
                    id: owner.id,
                    variant,
                    value,
                })
            })
            .collect()
    }
    pub fn alphas(&self) -> Vec<(usize, f32)> {
        self.rates
            .iter()
            .enumerate()
            .filter_map(|(i, r)| {
                let a = r.transparency_product();
                (a != 1.0).then_some((i, a))
            })
            .collect()
    }
    /// The colour, visibility and scale the background manager's per-object
    /// records left on each renderer object; alpha stays in [`Self::alphas`].
    pub fn object_rates(&self) -> Vec<ObjectRate> {
        self.rates
            .iter()
            .enumerate()
            .filter_map(|(i, r)| {
                let [red, green, blue, _] = r.colour_rate_product();
                let node = i as u32;
                let row = ObjectRate {
                    node: i,
                    colour: [red, green, blue],
                    visibility: r
                        .node_visibilities()
                        .iter()
                        .find(|c| c.node == node)
                        .map(|c| c.value),
                    scale: r
                        .node_scales()
                        .iter()
                        .find(|c| c.node == node)
                        .map(|c| c.value),
                };
                (row.colour != [1.0; 3] || row.visibility.is_some() || row.scale.is_some())
                    .then_some(row)
            })
            .collect()
    }
    pub fn run(&mut self, source: Option<Matrix>, worlds: &[Option<Matrix>], sync: f32) {
        if let (Some(pack), Some(mut c), Some(source)) = (&self.pack, self.config, source) {
            // A set instant bit forces this capture's fade duration to 0 and
            // clears itself.
            if self.instant {
                self.instant = false;
                c.duration = 0.0;
            }
            let centre = transform_point(&source, c.offset);
            let sphere = [centre[0], centre[1], centre[2], c.radius];
            for (i, n) in pack.nodes.iter().enumerate() {
                if n.data.broad_channel & 0x80 == 0 {
                    continue;
                }
                let Some(object) = n.object else { continue };
                let objects = &pack.descendants[object];
                if c.duration != 0.0
                    && objects
                        .iter()
                        .any(|&j| self.rates[j].transparency_is_working(c.index))
                {
                    continue;
                }
                let alpha = if !self.force_visible && intersects(pack, i, sphere, worlds, 0, 0x80) {
                    0.0
                } else {
                    1.0
                };
                for &j in objects {
                    if c.duration == 0.0 {
                        self.rates[j].stop_transparency(Some(c.index));
                    }
                    self.rates[j].play_transparency(
                        c.flags,
                        c.index,
                        c.duration,
                        Some(-1.0),
                        alpha,
                    );
                }
            }
        }
        for rate in &mut self.rates {
            rate.run(sync);
        }
        // The palette element writes its object's field every Run it works.
        for node in 0..self.rates.len() {
            for channel in 0..self.rates[node].palette_morphs().len() {
                let row = self.rates[node].palette_morphs()[channel];
                self.set_palette_value(node, row.index, row.value);
            }
        }
    }
}
fn scale(m: &Matrix) -> f32 {
    (0..3)
        .map(|i| (m[0][i] * m[0][i] + m[1][i] * m[1][i] + m[2][i] * m[2][i]).sqrt())
        .fold(0.0, f32::max)
}
fn sphere_world(m: &Matrix, s: [f32; 4]) -> [f32; 4] {
    let p = transform_point(m, [s[0], s[1], s[2]]);
    [p[0], p[1], p[2], s[3] * scale(m)]
}
fn overlap(a: [f32; 4], b: [f32; 4]) -> bool {
    let d = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    d[0] * d[0] + d[1] * d[1] + d[2] * d[2] <= (a[3] + b[3]) * (a[3] + b[3])
}
fn box_hit(m: &Matrix, v: &rta::Volume, s: [f32; 4]) -> bool {
    // The query radius is squared BEFORE it is multiplied by sqrt(max
    // inverse row norm²). Keep that scaling, including nonuniformly scaled
    // objects.
    let a = m[0][0];
    let b = m[0][1];
    let c = m[0][2];
    let d = m[1][0];
    let e = m[1][1];
    let f = m[1][2];
    let g = m[2][0];
    let h = m[2][1];
    let i = m[2][2];
    let determinant = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g);
    if determinant == 0.0 {
        return false;
    }
    let inv = [
        [e * i - f * h, c * h - b * i, b * f - c * e],
        [f * g - d * i, a * i - c * g, c * d - a * f],
        [d * h - e * g, b * g - a * h, a * e - b * d],
    ];
    let delta = [s[0] - m[0][3], s[1] - m[1][3], s[2] - m[2][3]];
    let mut distance = 0.0;
    let mut inverse_scale = 0.0f32;
    for axis in 0..3 {
        let row = inv[axis].map(|x| x / determinant);
        inverse_scale = inverse_scale.max(row.iter().map(|x| x * x).sum::<f32>());
        let local = row[0] * delta[0] + row[1] * delta[1] + row[2] * delta[2];
        let extent = v.extent[axis] * scale(m);
        let outside = (local - v.centre[axis]).abs() - extent;
        distance += outside.max(0.0) * outside.max(0.0);
    }
    distance <= s[3] * s[3] * inverse_scale.sqrt()
}

fn intersects(
    p: &Pack,
    i: usize,
    s: [f32; 4],
    worlds: &[Option<Matrix>],
    depth: usize,
    channel: u8,
) -> bool {
    if depth >= p.nodes.len() {
        return false;
    }
    let n = &p.nodes[i];
    if n.object.is_none() || n.data.volume_channel & channel == 0 {
        return false;
    }
    let Some(m) = worlds.get(i).and_then(|m| m.as_ref()) else {
        return false;
    };
    if !overlap(s, sphere_world(m, n.data.sphere)) {
        return false;
    }
    if n.data.volume_index >= 0 {
        if n.data.broad_channel & channel == 0 {
            return false;
        }
        for v in p.volumes.iter().skip(n.data.volume_index as usize) {
            if !v.disabled()
                && match v.kind() {
                    0 => box_hit(m, v, s),
                    1 => overlap(s, sphere_world(m, v.centre)),
                    _ => false,
                }
            {
                return true;
            }
            if v.last() {
                break;
            }
        }
    }
    n.children
        .iter()
        .any(|&j| intersects(p, j, s, worlds, depth + 1, channel))
}

#[must_use]
pub fn where_is(pack: &Pack, position: [f32; 3], worlds: &[Option<Matrix>]) -> Option<u32> {
    let sphere = [position[0], position[1], position[2], 50.0];
    pack.nodes
        .iter()
        .enumerate()
        .find(|(i, n)| {
            n.data.broad_channel & 0x40 != 0 && intersects(pack, *i, sphere, worlds, 0, 0x40)
        })
        .map(|(_, n)| atoi(&n.name[6..]) as u32)
}

/// libc `atoi`: optional whitespace and sign, then decimal digits.
fn atoi(bytes: &[u8]) -> i32 {
    let mut rest = bytes
        .iter()
        .copied()
        .take_while(|b| *b != 0)
        .skip_while(|b| matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c))
        .peekable();
    let negative = match rest.peek() {
        Some(b'-') => {
            rest.next();
            true
        }
        Some(b'+') => {
            rest.next();
            false
        }
        _ => false,
    };
    let mut value: i32 = 0;
    for b in rest.take_while(u8::is_ascii_digit) {
        value = value.wrapping_mul(10).wrapping_add(i32::from(b - b'0'));
    }
    if negative {
        value.wrapping_neg()
    } else {
        value
    }
}

impl super::World {
    /// Builds a newly attached map tree (fresh or retained data): every flare
    /// is drawn as the tree is built, and the tree's modifier managers are
    /// appended to the level-11 task list. Called where the map's tree is
    /// created, with the shared Random.
    pub(crate) fn map_tree_created(
        &mut self,
        assets: &mut dyn super::EventAssets,
        resource: super::MapResource,
        random: &mut crate::rng::EngineRandom,
    ) -> io::Result<()> {
        // The tree's own admission serial (register_map_tree, issued at the
        // same tree build) orders it among the other trees.
        let serial = self.object_registration.map(resource);
        // A pack the provider cannot answer yet leaves the build to the
        // Modifiers phase rather than failing the attach.
        let Some(pack) = assets.map_display_pack(resource.map).ok().flatten() else {
            return Ok(());
        };
        // A new tree builds new objects, flares and modifiers.
        self.map.object_display = State::default();
        self.map.object_display.attach(Arc::clone(&pack));
        self.map.object_display.modifier_task = serial;
        if !pack.waves.lens_flares.is_empty() {
            self.map.object_display.lens_flares =
                Some(crate::lens_flare::create(&pack.waves.lens_flares, random));
        }
        Ok(())
    }

    /// Builds a character model's tree when the model attaches: its flares are
    /// drawn and its modifier managers join the level-11 task list. Called
    /// where the port attaches the model handler, with the shared Random. The
    /// new handler's meshes take tree creation's modifier modes, and its
    /// engines start with no visibility write; a clone's copy the source's.
    pub(crate) fn actor_tree_created(
        &mut self,
        assets: &mut dyn super::EventAssets,
        id: crate::actors::ActorId,
        random: &mut crate::rng::EngineRandom,
    ) -> io::Result<()> {
        if let Some(actor) = self.actors.get_mut(id)
            && actor.clone_of.is_none()
        {
            actor.modifier_status = None;
            actor.engine_visibility.clear();
        }
        self.build_actor_tree(assets, id, random)
    }

    /// The tree-building draws and task registration of a character model's
    /// tree.
    pub(super) fn build_actor_tree(
        &mut self,
        assets: &mut dyn super::EventAssets,
        id: crate::actors::ActorId,
        random: &mut crate::rng::EngineRandom,
    ) -> io::Result<()> {
        let Some(actor) = self.actors.get(id) else {
            return Ok(());
        };
        let Some(file) = actor.file else {
            return Ok(());
        };
        let selector = actor.modelling_selector;
        let layout = assets
            .actor_wave_layout(file.disk, selector)?
            .unwrap_or_default();
        // The model's admission serial (register_actor, issued at the same
        // attach); kept, since a later shadow sort re-issues admissions but
        // never re-orders the task list.
        let serial = self.object_registration.actor(id);
        let mut waves = crate::wave_modifier::WaveRuntime::new(file.disk, selector, layout, random);
        waves.task_serial = serial;
        if let Some(actor) = self.actors.get_mut(id) {
            actor.waves = Some(Box::new(waves));
        }
        Ok(())
    }

    /// A character clone: the cloned tree builds its own flares and force
    /// emitters, appended at the clone. Its meshes hook onto the source's
    /// modifier managers, so its wave owners never run and it draws the
    /// source's grids. A clone copies the source's `WaveRuntime`; it is
    /// rebuilt here with the shared Random, or dropped for the Modifiers phase
    /// to build when no Random is at hand.
    pub(crate) fn clone_tree_created(
        &mut self,
        id: crate::actors::ActorId,
        random: Option<&mut crate::rng::EngineRandom>,
    ) {
        let serial = self.object_registration.actor(id);
        let Some(actor) = self.actors.get_mut(id) else {
            return;
        };
        let Some(source) = actor.waves.take() else {
            return;
        };
        if let Some(random) = random {
            let mut waves = crate::wave_modifier::WaveRuntime::new(
                source.disk,
                source.selector,
                Arc::clone(&source.layout),
                random,
            );
            waves.task_serial = serial;
            actor.waves = Some(Box::new(waves));
        }
    }

    /// A character option's model attach initialises the face expression
    /// control, which draws from the fast random seed at the attach, not at
    /// the first face Run. Called after the attach's sub-manager callbacks.
    pub(crate) fn actor_option_attached(
        &mut self,
        assets: &mut dyn super::EventAssets,
        id: crate::actors::ActorId,
    ) -> io::Result<()> {
        let Some(actor) = self.actors.get(id) else {
            return Ok(());
        };
        if actor.clone_of.is_some() {
            return Ok(());
        }
        let Some(disk) = actor.file.map(|file| file.disk) else {
            return Ok(());
        };
        let selector = actor.modelling_selector;
        if let Some(facts) = assets.face_facts(disk, selector)? {
            self.faces.initialise(id, &facts);
            self.particles
                .random_mut()
                .set_fast_state(self.faces.fast_random_state());
        }
        Ok(())
    }

    /// Every flare coverage row the renderer reported for the
    /// boundary a saved state is taken at: the map's go to
    /// [`State::set_lens_flare_coverage`], each character's to its model's
    /// [`crate::wave_modifier::WaveRuntime::set_lens_flare_coverage`]. A
    /// character with no row has its previous rows replaced by none.
    pub fn set_lens_flare_coverage(&mut self, rows: Vec<crate::lens_flare::FlareCoverage>) {
        for actor in self.actors.iter_mut() {
            if let Some(waves) = actor.waves.as_mut() {
                let slot = actor.id.index;
                waves.set_lens_flare_coverage(
                    rows.iter().filter(|row| row.actor_slot == Some(slot)),
                );
            }
        }
        self.map.object_display.set_lens_flare_coverage(rows);
    }
}

impl super::World {
    /// The projector manager (a level-9 task) for the displayed map tree's
    /// projectors, then the projector box targets' matrices. The node worlds
    /// are the background tree's at this frame, the same the auto-focus query
    /// reads; a tree camera's lens has no provider, so the camera sync keeps
    /// its previous lens.
    pub(crate) fn run_map_projectors(
        &mut self,
        assets: &mut dyn super::EventAssets,
        map: u32,
        pack: &Pack,
        sync: f32,
    ) {
        // A copy of the pose state: this query must not move the map's own
        // retained channels.
        let mut scratch = self.map.background_pose.clone();
        let frame = self.map.animation.evaluated_frame();
        let worlds: Vec<Option<Matrix>> = match self.map.background_phase() {
            Ok(day) => assets
                .background_node_worlds(
                    map,
                    frame,
                    day,
                    &self.map.object_animation.frames,
                    &mut scratch,
                )
                .ok()
                .flatten()
                .unwrap_or_default(),
            Err(_) => Vec::new(),
        };
        let node_world = |node: usize| worlds.get(node).copied().flatten();
        let camera = |node: usize| {
            worlds
                .get(node)
                .copied()
                .flatten()
                .map(|world| (world, None::<crate::camera_runtime::CameraLens>))
        };
        let make_matrix = |projector: &crate::projector::Projector| {
            crate::projector::projector_world(projector, &worlds)
        };
        let sizes = &pack.multipass_sizes_log2;
        let multipass = |index: u8| {
            sizes
                .iter()
                .find(|(i, _)| *i == index)
                .map(|(_, size)| *size)
        };
        let state = &mut self.map.object_display;
        state.projectors.run(&crate::projector::ProjectorRunInputs {
            sync_count: sync,
            node_world: &node_world,
            camera: &camera,
            make_matrix: &make_matrix,
            multipass_size_log2: &multipass,
        });
        state.projector_targets =
            crate::projector::project_box_targets(&pack.project_boxes, &worlds);
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/map_display/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "../../tests/unit/world/map_display/modifier_order_tests.rs"]
mod modifier_order_tests;

#[cfg(test)]
#[path = "../../tests/unit/world/map_display/modifier_gate_tests.rs"]
mod modifier_gate_tests;
