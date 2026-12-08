use crate::pose::ScenePose;
use lycoris_engine::message::obi::{
    OBI_BOTTOM_NODE, OBI_ENTITY, OBI_RAMP_FULL, OBI_TOP_NODE, OBI_TRAVEL,
};
use lycoris_formats::{chain, ssf};
use std::io;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

pub const OBI_MODEL_SELECTOR: u8 = 4;

/// `2140#0.4/1~0` — [`package_address`] for the shipped entity, as a constant
/// for the documents and tests that quote it.
pub const OBI_PACKAGE_ADDRESS: &str = "2140#0.4/1~0";

/// How many `FSS\0` nodes one obi package may carry before the walk refuses.
const NODE_LIMIT: usize = 65536;
/// Bound on the package chain's segment count.
const SEGMENT_LIMIT: usize = 65536;

const NAME_BYTES: usize = 16;

#[must_use]
pub fn package_address(entity: u32, selector: u8) -> Option<String> {
    let location = lycoris_formats::datacenter::entity_lookup(entity)?;
    Some(format!("{}#0.{selector}/1~0", location.disk.0))
}

#[must_use]
pub fn obi_package_address() -> Option<String> {
    package_address(OBI_ENTITY, OBI_MODEL_SELECTOR)
}

#[must_use]
pub fn name_matches(stored: &[u8], query: &str) -> bool {
    let query = query.as_bytes();
    if query.len() > NAME_BYTES {
        return false;
    }
    for index in 0..NAME_BYTES {
        let left = stored.get(index).copied().unwrap_or(0);
        let right = query.get(index).copied().unwrap_or(0);
        if left != right {
            return false;
        }
    }
    true
}

#[must_use]
pub fn search_name(tree: &ssf::Tree<'_>, query: &str) -> Option<usize> {
    tree.nodes
        .iter()
        .position(|node| node.name.is_some_and(|name| name_matches(name, query)))
}

/// Where the two bars are in one loaded obi package, and what the obi
/// window's update stage 2 cached out of them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ObiNodes {
    /// Index of the `FSS\0` segment in the package's chain — the tree
    /// `build_tree_posed` is asked for.
    pub tree_segment: usize,
    /// That segment's package offset, which is what [`ScenePose::applies_to`]
    /// scopes the pose to.
    pub tree_offset: usize,

    pub top: usize,

    pub bottom: usize,

    pub rest: [f32; 2],
}

impl ObiNodes {
    pub fn resolve(package: &[u8]) -> io::Result<Self> {
        let segments = chain::segments(package, SEGMENT_LIMIT)?;
        let (tree_segment, segment) = segments
            .iter()
            .enumerate()
            .find(|(_, segment)| segment.magic == *b"FSS\0")
            .ok_or_else(|| invalid("the obi package carries no FSS hierarchy"))?;
        let tree = ssf::parse(segment, NODE_LIMIT, NODE_LIMIT)?;
        let top = search_name(&tree, OBI_TOP_NODE)
            .ok_or_else(|| invalid(format!("the obi package has no {OBI_TOP_NODE} node")))?;
        let bottom = search_name(&tree, OBI_BOTTOM_NODE)
            .ok_or_else(|| invalid(format!("the obi package has no {OBI_BOTTOM_NODE} node")))?;
        let rest_of = |index: usize| -> io::Result<f32> {
            let node = tree
                .nodes
                .get(index)
                .ok_or_else(|| invalid("obi node index out of range"))?;
            Ok(node.local_transform()?.position[1])
        };
        Ok(Self {
            tree_segment,
            tree_offset: segment.offset,
            top,
            bottom,
            rest: [rest_of(top)?, rest_of(bottom)?],
        })
    }

    #[must_use]
    pub fn positions(&self, ramp: f32) -> [[f32; 3]; 2] {
        let progress = (ramp / OBI_RAMP_FULL).clamp(0.0, 1.0);
        let travel = OBI_TRAVEL * progress;
        [
            [0.0, travel + (self.rest[0] - OBI_TRAVEL), 0.0],
            [0.0, (OBI_TRAVEL + self.rest[1]) - travel, 0.0],
        ]
    }

    pub fn pose(&self, ramp: f32) -> io::Result<ScenePose> {
        let [top, bottom] = self.positions(ramp);
        ScenePose::from_set_positions(self.tree_offset, &[(self.top, top), (self.bottom, bottom)])
    }
}

/// One bar, as the paint list and the prepared geometry describe it. For
/// inspection, not a draw input: the draw input is the ordinary posed scene build.
#[derive(Debug, Clone)]
pub struct ObiBarFacts {
    /// `obi_Top` or `obi_Under`.
    pub name: String,
    pub node_index: u32,

    pub rest_y: f32,
    pub vertices: usize,
    pub triangles: usize,

    pub bucket: u8,
    pub blend: crate::blend::BlendMode,
    /// FPS header `+0x4E`: whether the mesh opts into lighting.
    pub lit: bool,
    pub textured: bool,
    pub two_sided: bool,
    pub zmsk: Option<bool>,
    /// The draw record's stored texture reference, when it has one.
    pub texture: Option<[u32; 2]>,
    /// Every distinct vertex colour of the bar, on the GS's 0..255 scale where
    /// 128 is 1.0.
    pub colours: Vec<[u8; 4]>,
    /// The size of the decoded material image the record samples, so a report
    /// can say what the "black" bar really is.
    pub texture_size: Option<[u32; 2]>,
    /// Every vertex of the bar at the full-raise pose, with its GS colour and
    /// its texture coordinate.
    pub points: Vec<([f32; 3], [u8; 4], [f32; 2])>,
    /// The bar's own extent in the package's units, `[min, max]` per axis, at
    /// the rest pose.
    pub local_x: [f32; 2],
    pub local_y: [f32; 2],
    pub local_z: [f32; 2],
}

// ------------------------------------------------------------ the camera --

pub mod camera {
    use crate::overlay::{AA_SIZE, DISPLAY_BUFFER, PLANE_HEIGHT, PLANE_WIDTH};

    pub const FOV: f64 = std::f64::consts::FRAC_PI_2;

    pub const POSITION_Z: f64 = -320.0;

    pub const NEAR: f64 = 100.0;

    pub const FAR: f64 = 1800.0;

    pub const GS_Z: u32 = 0x00F0_0000;

    pub const WORLD_GS_Z_NEAR: u32 = 0x00EF_FFFF;

    #[must_use]
    pub fn aspect() -> f64 {
        (4.0 / 3.0)
            * (f64::from(PLANE_HEIGHT) / f64::from(DISPLAY_BUFFER[1]))
            * f64::from(AA_SIZE[1])
            / f64::from(AA_SIZE[0])
    }

    #[must_use]
    pub fn screen_distance() -> f64 {
        f64::from(AA_SIZE[0]) / 2.0 / (FOV / 2.0).tan()
    }

    /// Draw-target columns and rows one authored unit covers at `z = 0`.
    #[must_use]
    pub fn draw_scale() -> [f64; 2] {
        let sx = screen_distance();
        let distance = -POSITION_Z;
        [sx / distance, sx * aspect() / distance]
    }

    /// The same, in [`crate::overlay::Space::Plane`] units — which is what an
    /// [`crate::overlay::OverlayItem`] rectangle is measured in.
    #[must_use]
    pub fn plane_scale() -> [f64; 2] {
        let [x, y] = draw_scale();
        [
            x * f64::from(PLANE_WIDTH) / f64::from(AA_SIZE[0]),
            y * f64::from(PLANE_HEIGHT) / f64::from(AA_SIZE[1]),
        ]
    }

    /// The camera window's half-extent in authored units: `+/-320` across and
    /// **`+/-224`** down.
    #[must_use]
    pub fn half_extent() -> [f64; 2] {
        let [x, y] = draw_scale();
        [
            f64::from(AA_SIZE[0]) / 2.0 / x,
            f64::from(AA_SIZE[1]) / 2.0 / y,
        ]
    }
}

// ------------------------------------------------------------- the quads --

/// One quad of one bar, ready to be composited: the engine's own rectangle,
/// vertex colours and texture window, already through [`camera::plane_scale`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ObiQuad {
    /// Which bar node this quad belongs to.
    pub node: usize,
    /// `"obi_Top"` or `"obi_Under"`.
    pub name: &'static str,
    /// `[x, y, width, height]` in primitive-plane units about the plane centre.
    pub rect: [f64; 4],

    pub corners: [u32; 4],

    pub uv: [f32; 4],
    /// The record's decoded blend, from the paint list.
    pub blend: crate::blend::BlendMode,
    /// Whether the record samples the material image.
    pub textured: bool,
}

/// A quad in the package's own authored units, before the ramp and the camera.
#[derive(Debug, Clone, Copy)]
struct AuthoredQuad {
    node: usize,
    name: &'static str,
    /// `[x0, y0, x1, y1]`, `x0 < x1` and `y0 < y1`.
    bounds: [f32; 4],
    corners: [u32; 4],
    uv: [f32; 4],
    blend: crate::blend::BlendMode,
    textured: bool,
}

/// How far apart two authored coordinates may be and still be one edge.
///
/// The package's vertices carry the bar nodes' own rotation round-off — both
/// are authored at about `0.7071067` on two quaternion lanes — so an edge that
/// should be exact reads to about `3e-5`. This bound is well above that and
/// well below one authored unit.
const EDGE_EPSILON: f32 = 1.0e-3;

fn pack_colour(colour: [u8; 4]) -> u32 {
    u32::from(colour[0])
        | (u32::from(colour[1]) << 8)
        | (u32::from(colour[2]) << 16)
        | (u32::from(colour[3]) << 24)
}

/// One loaded obi package: the two bars' quads, their material image and the
/// facts a report quotes.
#[derive(Debug, Clone)]
pub struct ObiPackage {
    nodes: ObiNodes,
    quads: Vec<AuthoredQuad>,
    image: Option<crate::overlay::OverlayImage>,
    bars: Vec<ObiBarFacts>,
    address: String,
}

impl ObiPackage {
    #[must_use]
    pub fn nodes(&self) -> ObiNodes {
        self.nodes
    }

    #[must_use]
    pub fn bars(&self) -> &[ObiBarFacts] {
        &self.bars
    }

    /// The decoded material both bars sample, published under `key`.
    ///
    /// The pixels keep the GS alpha scale `OverlayImage::new` requires: the
    /// material's own bytes, where `128` is `1.0`, never a host-expanded one.
    #[must_use]
    pub fn image(&self, key: crate::overlay::TextureKey) -> Option<crate::overlay::OverlayImage> {
        self.image
            .as_ref()
            .map(|image| crate::overlay::OverlayImage {
                key,
                dimensions: image.dimensions,
                pixels: image.pixels.clone().into(),
                sdf: None,
            })
    }

    /// The material's size, without copying its pixels.
    #[must_use]
    pub fn image_dimensions(&self) -> Option<[u32; 2]> {
        self.image.as_ref().map(|image| image.dimensions)
    }

    /// The VFS address this package was read from.
    #[must_use]
    pub fn address(&self) -> &str {
        &self.address
    }

    /// How many quads the two bars contribute in total.
    #[must_use]
    pub fn quad_count(&self) -> usize {
        self.quads.len()
    }

    #[must_use]
    pub fn quads(&self, ramp: f32) -> Vec<ObiQuad> {
        let posed = self.nodes.positions(ramp);
        let rest = self.nodes.rest;
        let [scale_x, scale_y] = camera::plane_scale();
        let half_height = f64::from(crate::overlay::PLANE_HEIGHT) / 2.0;
        let mut out = Vec::new();
        for quad in &self.quads {
            let slot = usize::from(quad.node != self.nodes.top);
            let shift = f64::from(
                posed.get(slot).map_or(0.0, |position| position[1])
                    - rest.get(slot).copied().unwrap_or(0.0),
            );
            let y0 = (f64::from(quad.bounds[1]) + shift) * scale_y;
            let y1 = (f64::from(quad.bounds[3]) + shift) * scale_y;
            if y1 <= -half_height || y0 >= half_height {
                continue;
            }
            let x0 = f64::from(quad.bounds[0]) * scale_x;
            let x1 = f64::from(quad.bounds[2]) * scale_x;
            out.push(ObiQuad {
                node: quad.node,
                name: quad.name,
                rect: [x0, y0, x1 - x0, y1 - y0],
                corners: quad.corners,
                uv: quad.uv,
                blend: quad.blend,
                textured: quad.textured,
            });
        }
        out
    }

    /// A one-line record of what was loaded, for the run report.
    #[must_use]
    pub fn summary(&self) -> String {
        let bars: Vec<String> = self
            .bars
            .iter()
            .map(|bar| {
                format!(
                    "{} (node {}, rest y {:.1}, {} vertices, {} triangles, bucket {}, {} blend, \
                     lit {})",
                    bar.name,
                    bar.node_index,
                    bar.rest_y,
                    bar.vertices,
                    bar.triangles,
                    bar.bucket,
                    bar.blend.name(),
                    bar.lit
                )
            })
            .collect();
        let image = match self.image.as_ref() {
            Some(image) => format!("{}x{}", image.dimensions[0], image.dimensions[1]),
            None => "none".to_owned(),
        };
        format!(
            "{}: {} quad(s) from {}; material {image}",
            self.address,
            self.quads.len(),
            bars.join(" and ")
        )
    }

    pub fn load(address: &str, package: &[u8]) -> io::Result<Self> {
        let nodes = ObiNodes::resolve(package)?;
        let segments = chain::segments(package, SEGMENT_LIMIT)?;
        let pose = nodes.pose(OBI_RAMP_FULL)?;
        let options = crate::scene::BuildOptions {
            specified_camera: Some(true),
            ..crate::scene::BuildOptions::default()
        };
        let prepared = crate::scene::build_tree_posed(
            package,
            &segments,
            nodes.tree_segment,
            &options,
            &pose,
        )?;
        let root = lycoris_assets::transform::translated_root([0.0; 3])?;
        let instances = crate::pose::prepare_posed(
            &segments,
            root,
            lycoris_assets::transform::ScaleFlagMode::ForceInherit,
            lycoris_formats::model::Limits {
                records: 65536,
                vertices: 1024 * 1024,
                triangles: 1024 * 1024,
            },
            &pose,
        )?;
        let mut bars = Vec::new();
        let mut quads: Vec<AuthoredQuad> = Vec::new();
        let mut image = None;
        for (slot, (node_index, name)) in
            [(nodes.top, OBI_TOP_NODE), (nodes.bottom, OBI_BOTTOM_NODE)]
                .into_iter()
                .enumerate()
        {
            let item = prepared
                .list
                .items
                .iter()
                .find(|item| item.node_index as usize == node_index && !item.second_pass)
                .ok_or_else(|| invalid(format!("{name} contributed no draw item")))?;
            let instance = instances
                .iter()
                .find(|instance| {
                    instance.attachment.is_some_and(|attachment| {
                        attachment.node == node_index
                            && attachment.tree_segment == nodes.tree_segment
                    })
                })
                .ok_or_else(|| invalid(format!("{name} prepared no mesh")))?;
            let mut vertices = 0usize;
            let mut triangles = 0usize;
            let mut colours: Vec<[u8; 4]> = Vec::new();
            let mut points: Vec<([f32; 3], [u8; 4], [f32; 2])> = Vec::new();
            let mut span = [[f32::MAX, f32::MIN]; 3];
            for mesh in &instance.prepared.meshes {
                vertices += mesh.geometry.positions.len();
                triangles += mesh.geometry.triangles.len();
                let mut vertex: Vec<([f32; 3], [u8; 4], [f32; 2])> = Vec::new();
                for (index, position) in mesh.geometry.positions.iter().enumerate() {
                    for (axis, value) in position.iter().enumerate() {
                        if let Some(pair) = span.get_mut(axis) {
                            pair[0] = pair[0].min(*value);
                            pair[1] = pair[1].max(*value);
                        }
                    }
                    let colour = mesh
                        .geometry
                        .colours
                        .as_ref()
                        .and_then(|stored| stored.get(index).copied())
                        .unwrap_or([128; 4]);
                    let uv = mesh
                        .geometry
                        .uvs
                        .as_ref()
                        .and_then(|stored| stored.get(index).copied())
                        .unwrap_or([0.0; 2]);
                    vertex.push((*position, colour, uv));
                    if !colours.contains(&colour) {
                        colours.push(colour);
                    }
                }
                for group in vertex.chunks(4) {
                    quads.push(authored_quad(
                        node_index,
                        name,
                        group,
                        item.blend,
                        item.textured,
                    )?);
                }
                points.extend(vertex);
            }
            if image.is_none()
                && let Some(segment) = segments.get(instance.segment_index)
            {
                let entries = lycoris_formats::texture::entries(package, segment, 65536)?;
                let decoded = instance.prepared.decode_textures(
                    package,
                    &entries,
                    lycoris_formats::model::TextureLimits {
                        image_bytes: 8 * 1024 * 1024,
                        total_pixels: 4 * 1024 * 1024,
                        vram_bytes: 4 * 1024 * 1024,
                    },
                )?;
                if let Some(asset) = decoded.assets.first()
                    && let Ok(decoded) = &asset.decoded
                {
                    image = Some(crate::overlay::OverlayImage::new(
                        crate::overlay::TextureKey { id: 0, revision: 1 },
                        decoded,
                    )?);
                }
            }
            let texture_size = image.as_ref().map(|image| image.dimensions);
            bars.push(ObiBarFacts {
                name: name.to_owned(),
                node_index: u32::try_from(node_index).unwrap_or(u32::MAX),
                rest_y: nodes.rest.get(slot).copied().unwrap_or_default(),
                vertices,
                triangles,
                bucket: item.bucket,
                blend: item.blend,
                lit: item.lit,
                textured: item.textured,
                two_sided: item.two_sided,
                zmsk: item.zmsk,
                texture: item.texture.map(|binding| binding.reference),
                colours,
                texture_size,
                points,
                local_x: span[0],
                local_y: span[1],
                local_z: span[2],
            });
        }
        Ok(Self {
            nodes,
            quads,
            image,
            bars,
            address: address.to_owned(),
        })
    }
}

fn authored_quad(
    node: usize,
    name: &'static str,
    points: &[([f32; 3], [u8; 4], [f32; 2])],
    blend: crate::blend::BlendMode,
    textured: bool,
) -> io::Result<AuthoredQuad> {
    if points.len() != 4 {
        return Err(invalid(format!(
            "{name} carries a {}-vertex primitive; the obi window's bars are quads",
            points.len()
        )));
    }
    let mut xs: Vec<f32> = Vec::new();
    let mut ys: Vec<f32> = Vec::new();
    for (position, _, _) in points {
        if !xs
            .iter()
            .any(|held| (held - position[0]).abs() <= EDGE_EPSILON)
        {
            xs.push(position[0]);
        }
        if !ys
            .iter()
            .any(|held| (held - position[1]).abs() <= EDGE_EPSILON)
        {
            ys.push(position[1]);
        }
    }
    if xs.len() != 2 || ys.len() != 2 {
        return Err(invalid(format!(
            "{name} is not screen-aligned: its four vertices span {} x and {} y value(s)",
            xs.len(),
            ys.len()
        )));
    }
    xs.sort_by(f32::total_cmp);
    ys.sort_by(f32::total_cmp);
    let bounds = [xs[0], ys[0], xs[1], ys[1]];
    let mut corners = [0u32; 4];
    let mut uv = [0.0f32; 4];

    for (slot, (x, y)) in [
        (bounds[0], bounds[1]),
        (bounds[2], bounds[1]),
        (bounds[0], bounds[3]),
        (bounds[2], bounds[3]),
    ]
    .into_iter()
    .enumerate()
    {
        let found = points
            .iter()
            .find(|(position, _, _)| {
                (position[0] - x).abs() <= EDGE_EPSILON && (position[1] - y).abs() <= EDGE_EPSILON
            })
            .ok_or_else(|| invalid(format!("{name} has no vertex at one of its own corners")))?;
        if let Some(slot) = corners.get_mut(slot) {
            *slot = pack_colour(found.1);
        }
        if slot == 0 {
            uv[0] = found.2[0];
            uv[1] = found.2[1];
        } else if slot == 3 {
            uv[2] = found.2[0];
            uv[3] = found.2[1];
        }
    }
    Ok(AuthoredQuad {
        node,
        name,
        bounds,
        corners,
        uv,
        blend,
        textured,
    })
}

// -------------------------------------------------------- the composition --

impl ObiPackage {
    #[must_use]
    pub fn overlay_items(
        &self,
        ramp: f32,
        texture: Option<crate::overlay::TextureKey>,
        first_sequence: u32,
    ) -> Vec<crate::overlay::OverlayItem> {
        self.quads(ramp)
            .into_iter()
            .enumerate()
            .map(|(index, quad)| crate::overlay::OverlayItem {
                reach: crate::overlay::Reach::Band {
                    at_frame_edge: true,
                },
                helper_priority: None,
                kind: crate::overlay::OverlayKind::ObiBand,
                priority: crate::overlay::priority::OBI_BAND,
                sequence: first_sequence + u32::try_from(index).unwrap_or(u32::MAX),
                space: crate::overlay::Space::Plane,
                rect: quad.rect,
                corners: quad.corners,
                texture: texture
                    .filter(|_| quad.textured)
                    .map(|key| crate::overlay::TextureRef { key, uv: quad.uv }),

                alpha: crate::blend::GsAlpha::from_raw(0x0000_0044),
                blend: quad.blend,
                // `PRIM.TME` set: MODULATE, `C = min(255, (Ct * Cf) >> 7)`.
                scale: if quad.textured {
                    crate::overlay::ColourScale::Modulate128
                } else {
                    crate::overlay::ColourScale::Direct255
                },
                note: None,
            })
            .collect()
    }
}
