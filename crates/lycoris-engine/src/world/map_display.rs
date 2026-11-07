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
    /// background CAutoRateManager's by-name overloads walk (Command_4d).
    pub auto_rate: AutoRateModelLayout,
    /// The scene's SPF palette animations (kind 2), which
    /// `CPolygonObject2::Get/SetPaletteMorphValue` (307D10/307D50) read and
    /// write by id. Meshes are keyed by the first FSS segment's offset.
    pub palette: crate::animation_texture_modifier::TextureModifierLayout,
    pub palette_tree_offset: usize,
    /// The scene's wave modifiers (FSS 0x46/0x47).
    pub waves: crate::wave_modifier::WaveLayout,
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
/// visibility (+0x200) and scale written by the background CAutoRateManager.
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
    /// gpBackGround+0x1502 bit0: camera Command_50/51/52 set it on a cut
    /// (USA 2D77FC, 2D772C, 2D7470); the next capture fades in 0 frames.
    pub instant: bool,
    pub rates: Vec<CharaAutoRate>,
    /// Live +0x5C of each `Pack::palette` owner that a background palette
    /// morph has written, in owner order; `None` keeps the authored record.
    pub palette: Vec<Option<f32>>,
    /// One live grid per `Pack::waves` owner.
    pub waves: Vec<crate::wave_modifier::WaveState>,
    /// The tree's CLensFlare elements, built once per attached map.
    #[serde_as(as = "Option<crate::snapshot::Shared>")]
    pub lens_flares: Option<Arc<[crate::lens_flare::LensFlarePresentation]>>,
}
impl State {
    pub fn retained_bytes(&self) -> usize {
        self.rates.capacity() * std::mem::size_of::<CharaAutoRate>()
            + self.palette.capacity() * std::mem::size_of::<Option<f32>>()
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
        // ResetMapObjectDisp 271820 zeroes the whole 0x1502 halfword.
        self.force_visible = false;
        self.instant = false;
    }
    /// GetPaletteMorphValue 307D10: the first kind-2 animation of the object
    /// with this id, or -1 when it has none.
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
    /// SetPaletteMorphValue 307D50: every kind-2 animation with this id.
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
    /// Each wave modifier's Prepare, then Apply's state change.
    pub fn run_waves(&mut self, dt: f32, random: &mut crate::rng::EngineRandom) {
        let Some(pack) = &self.pack else {
            return;
        };
        for (owner, state) in pack.waves.owners.iter().zip(&mut self.waves) {
            state.run(owner, dt, random);
        }
    }
    /// CreateTree's lens flare elements for the attached map. MakeFlare
    /// draws each CFlare's streaks the first time the map is seen here.
    pub fn create_lens_flares(&mut self, random: &mut crate::rng::EngineRandom) {
        if self.lens_flares.is_some() {
            return;
        }
        if let Some(pack) = &self.pack {
            self.lens_flares = Some(crate::lens_flare::create(&pack.waves.lens_flares, random));
        }
    }
    pub fn lens_flare_rows(&self) -> Arc<[crate::lens_flare::LensFlarePresentation]> {
        self.lens_flares.clone().unwrap_or_else(|| Arc::from([]))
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
            // MapObjectDispCollisionProc 271314..27133C: a set instant bit
            // forces this capture's fade duration to 0 and clears itself.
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
    // 1C8C08 supplies the object's inverse; 1C9100 squares the query
    // radius BEFORE 1C9120 multiplies it by sqrt(max inverse row norm²).
    // Preserve that native scaling, including nonuniformly scaled objects.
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

#[cfg(test)]
#[path = "../../tests/unit/world/map_display/tests.rs"]
mod tests;
