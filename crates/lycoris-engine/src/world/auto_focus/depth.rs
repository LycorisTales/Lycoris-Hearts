//! The geometry CAutoFocus::Run's Z readback sees, on the engine side.
//!
//! Retail (USA): Run 1B3270 requests its 8 x 8 blocks through
//! CStoreImageObject::SetDefStoreImage 269620. The store object is a
//! class-7 painting object (+0x94 = 7 at 1B3920, copied to +0x60 by its
//! IsTransparent 2698E0, which ViewFrustumCulling 1F40EC calls), so
//! MakePaintingListSub 1F1830 paints it after buckets 0..6 (1F2660..1F27A8),
//! inside list 7 (1F28A0) and before lists 8 and 9 (1F2AB8, 1F2C80). The
//! frame's draw environment packet (SwapDoubleBuffer 1271A0, GS task type 4
//! at 127594) carries the clear sprite GsSetDefClear 1252A0 lays down with
//! Z = 0, and the draw environment tests GEQUAL (SetDrawEnviroment's ztest
//! argument 2, 2B5CB0). So a pixel no mesh covers holds 0, the far plane, and
//! a covered pixel holds the nearest Z-writing surface.
//!
//! This module holds those meshes as the provider decodes them from a
//! package (map scene tree or character model): every mesh node CreateTree
//! draws (category 0/2, type 1/8, no shadow bits 0x4080), its SPF source's
//! FPS records with the VU1 state each record uploads, the record textures'
//! alpha, the wave modifiers' cell lists and the physique skin that places a
//! character's vertices in the posed frame.
//!
//! What a record writes (read this pass):
//!
//! - TEST_1 is the camera's +0x3C0 (CCamera ctor 1B54F4/1B5548: 0x0005000D,
//!   ATE 1, ATST GREATER, AREF 0, AFAIL KEEP, ZTE 1, ZTST GEQUAL), copied into
//!   the polygon packet +0x130 by CPolygonObject::ChangeParameter 20E89C..
//!   20E938 and into the particle packet by CParticleEngine::
//!   PrepareForRendering 201E74..201ED0. A pixel whose alpha is 0 fails and
//!   writes neither colour nor Z.
//! - ZBUF_1: `_$Vu1Next` (DEBUG 39A8C8..39A998, vu1_stdpolygonizer) sends
//!   the record's quads q7, q8, ZBUF, q9, qA; the ZBUF pair is VU 0x42 (ZMSK
//!   1) when VU 0x0F.y | q8.w is non-zero (39A940..39A980), else VU 0x41.
//!   q8 is record +0x60 (q7 the block GIFtag at +0x50), so q8.w is record
//!   +0x6C. VU 0x0F.y is polygon packet +0x104, which
//!   CPolygonObject::PrepareForRendering 20CE98..20CEF4 sets to
//!   `+0x210 != 0` unless SPF header +0x3D (FPS data +0x4D) or object +0x6C
//!   bit 0x800 is set.
//! - The face test: `ilw.x vi03, 0xE(vi14)` (39AA68), record +0xC0, plus VU
//!   0x29.z; a sum of exactly 3 cancels it (39AAB0); non-zero takes
//!   `_$ncnlnfts_entry` (39ACA0, no face test), zero `_$ncnlnf_loop`
//!   (39AB40), which ADCs the clockwise completions on the y-down screen.
//! - q7..q20 sit in VU memory: a record without its own block (FPS +0x14
//!   bit 0 clear) uploads none and draws with what the last block left there.
#![allow(clippy::neg_cmp_op_on_partial_ord)]

use crate::dynamics::{Matrix, inverse_rotate, transform_point};
use lycoris_formats::{chain, fps, gs, model, physique, ssf, texture};
use std::collections::BTreeMap;
use std::io;
use std::sync::Arc;

const LIMIT: usize = 65_536;
const VERTEX_LIMIT: usize = 1 << 21;
const TRIANGLE_LIMIT: usize = 1 << 22;
const INFLUENCE_LIMIT: usize = 16 * 1024 * 1024;
/// Decoded texels kept for the alpha test of one package (the GS has 4 MiB).
const TEXEL_LIMIT: usize = 4 * 1024 * 1024;
const IMAGE_BYTES: usize = 16 * 1024 * 1024;
const VRAM_BYTES: usize = 4 * 1024 * 1024;
/// The physique modifier node a skinned source carries as a child.
const PHYSIQUE_NODE: u8 = 0x40;
/// FPS record +0x14 bit 0: the record uploads its own q7..q20 block.
const STATE_BLOCK: u16 = 0x0001;
/// q8.w (ZMSK lane), q0xC (the strip GIFtag, PRE/PRIM) and q0xE.x (the face
/// switch): VU quad `n` of the batch is record `+16 * n - 0x20`.
const RECORD_ZMSK: usize = 0x6c;
const RECORD_GIFTAG: usize = 0xa0;
const RECORD_TWO_SIDED: usize = 0xc0;
/// PRIM.TME inside the GIFtag's PRIM field (bits 47..57).
const PRIM_TME: u64 = 1 << 4;
/// SPF header +0x3D in FPS data space (the header sits at data +0x10, as
/// CPolygonObject::IsTransparent's +0x3C/+0x54 reads land at +0x4C/+0x64).
const SPF_KEEPS_DEPTH: usize = 0x4d;
/// SSF +0x1C bit 0x1000: object +0x6C 0x1000, IsTransparent's bucket 7.
const FORCED_TRANSPARENT: u32 = 0x1000;
/// The GS MODULATE alpha scale: 0x80 is 1.0.
const GS_ONE: f32 = 128.0;

/// Which package a depth model is decoded from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DepthSource {
    /// The map's scene tree package (archive attachment 3).
    Map(u32),
    /// A character's model package (`DiskIndex`, modelling selector).
    Actor { disk: u32, selector: Option<u8> },
}

/// The drawn meshes of one package and its record textures' alpha.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DepthModel {
    pub meshes: Vec<DepthMesh>,
    /// Decoded alpha of every record texture the package resolves itself.
    pub textures: Vec<Arc<AlphaPlane>>,
}

/// One texture's alpha lane as the GS stores it (0x80 = 1.0).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AlphaPlane {
    pub width: u32,
    pub height: u32,
    pub alpha: Vec<u8>,
}

impl AlphaPlane {
    #[must_use]
    pub fn from_image(image: &lycoris_formats::fis::RgbaImage) -> Option<Self> {
        let [width, height] = image.dimensions;
        let count = usize::try_from(width)
            .ok()?
            .checked_mul(usize::try_from(height).ok()?)?;
        if count == 0 || image.pixels.len() != count {
            return None;
        }
        Some(Self {
            width,
            height,
            alpha: image.pixels.iter().map(|pixel| pixel[3]).collect(),
        })
    }

    /// The texture alpha at `uv` the way the camera's TEX1_1 0x61 filters it
    /// (bilinear, MXL 0) with the renderer's repeat addressing. `None` for a
    /// coordinate that is not finite.
    #[must_use]
    pub fn sample(&self, uv: [f32; 2]) -> Option<f32> {
        let (width, height) = (i64::from(self.width), i64::from(self.height));
        if width == 0 || height == 0 {
            return None;
        }
        let x = uv[0] * self.width as f32 - 0.5;
        let y = uv[1] * self.height as f32 - 0.5;
        if !x.is_finite() || !y.is_finite() {
            return None;
        }
        let (x0, y0) = (x.floor(), y.floor());
        let (fx, fy) = (x - x0, y - y0);
        let texel = |dx: i64, dy: i64| -> f32 {
            let column = (x0 as i64 + dx).rem_euclid(width);
            let row = (y0 as i64 + dy).rem_euclid(height);
            let index = (row * width + column) as usize;
            f32::from(self.alpha.get(index).copied().unwrap_or(0))
        };
        let top = texel(0, 0) * (1.0 - fx) + texel(1, 0) * fx;
        let bottom = texel(0, 1) * (1.0 - fx) + texel(1, 1) * fx;
        Some((top * (1.0 - fy) + bottom * fy).floor())
    }
}

/// The state one record's own q7..q20 block programs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RecordState {
    /// q8.w (record +0x6C) bit 0.
    pub zmsk_lane: bool,
    /// q0xE.x (record +0xC0): non-zero draws both faces.
    pub two_sided: u16,
    /// PRIM.TME of the strip GIFtag (record +0xA0) when its PRE bit is set;
    /// `None` keeps the GS PRIM the last tag programmed.
    pub textured: Option<bool>,
}

/// One FPS record of a mesh.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DepthRecord {
    pub first_triangle: u32,
    pub triangle_count: u32,
    /// The record's own block; `None` draws with the carried one.
    pub state: Option<RecordState>,
    /// The record has a draw binding (its own or the mesh's last).
    pub bound: bool,
    /// The bound texture's alpha, an index into [`DepthModel::textures`].
    pub texture: Option<u32>,
}

/// A CWaveModifier child of the mesh's SPF source: each vertex's grid cell.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DepthWave {
    /// The wave node's index in its own tree.
    pub modifier_node: u32,
    /// Parallel to [`DepthMesh::positions`].
    pub cells: Vec<u16>,
}

/// One drawn mesh node.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DepthMesh {
    /// The FSS tree's index among the package's trees.
    pub tree: u32,
    /// The FSS tree segment's package offset (`ColourObjectId::tree_offset`).
    pub tree_offset: usize,
    /// The node's index in its own tree.
    pub local: u32,
    /// The node, in the concatenated FSS order of the package (the actor
    /// node graph's order).
    pub node: u32,
    /// The SPF source node in the same concatenated order: the skin palette
    /// is evaluated in its frame (`build_palette`'s mesh world).
    pub source: u32,
    /// The SPF source in its own tree (the wave owners' mesh node).
    pub source_local: u32,
    /// MakeMatrix with the authored channels and no Root shift.
    pub static_world: Option<Matrix>,
    /// The node's category-3 Root ancestor, in its own tree.
    pub root: Option<u32>,
    /// Every record's vertices, in record order, in the source's frame.
    pub positions: Vec<[f32; 3]>,
    /// Every record's triangles, in record order.
    pub triangles: Vec<[u32; 3]>,
    pub records: Vec<DepthRecord>,
    /// Parallel to `positions`; empty when no record has a UV stream.
    pub uvs: Vec<[f32; 2]>,
    /// Parallel to `positions`: the stored vertex alpha, `None` for a
    /// vertex whose record has no colour stream.
    pub vertex_alpha: Vec<Option<u8>>,
    pub waves: Vec<DepthWave>,
    pub skin: Option<MeshSkin>,
    /// A sphere around `positions` (unskinned meshes only cull by it).
    pub centre: [f32; 3],
    pub radius: f32,
    /// The authored FPS sphere (+0x1C..+0x28) ViewFrustumCulling tests.
    pub authored_centre: [f32; 3],
    pub authored_radius: f32,
    /// The node's name (GetName, NUL padded), category and type.
    pub name: [u8; 16],
    pub category: u8,
    pub node_type: u8,
    /// The names of the node's ancestors, nearest first.
    pub lineage: Vec<[u8; 16]>,
    /// SSF +0x1C bit 0x1000: IsTransparent's bucket 7.
    pub forced_transparent: bool,
    /// IsTransparent 20B128..20B1BC puts the mesh in bucket 8 or 11, which
    /// MakePaintingListSub paints after list 7 and the store (1F2AB8).
    pub after_store: bool,
    /// SPF header +0x3D: PrepareForRendering keeps VU 0x0F.y clear.
    pub spf_keeps_depth: bool,
    /// FSS +0x8C == 1 (name offset 0x90 or more): drawn through its owner's
    /// specified camera.
    pub screen_locked: bool,
}

/// The physique modifier's palette inputs and each vertex's influences.
#[derive(Debug, Clone, PartialEq)]
pub struct MeshSkin {
    /// Each bone's node (concatenated order) and inverse bind rows.
    pub bones: Vec<(u32, Matrix)>,
    pub vertices: Vec<VertexSkin>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum VertexSkin {
    /// `deform_block`: the first influence starts the sum, a lone one is
    /// taken unweighted.
    Block {
        count: u8,
        slots: [u16; 4],
        weights: [f32; 4],
    },
    /// `deform_record_skin`: two influences, a weight <= 0 is skipped, and a
    /// vertex with none keeps its input.
    Record { slots: [u16; 2], weights: [f32; 2] },
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_owned())
}

fn read_u16(data: &[u8], base: usize, offset: usize) -> Option<u16> {
    let at = base.checked_add(offset)?;
    let bytes = data.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn read_u32(data: &[u8], base: usize, offset: usize) -> Option<u32> {
    let at = base.checked_add(offset)?;
    let bytes = data.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn read_u64(data: &[u8], base: usize, offset: usize) -> Option<u64> {
    let at = base.checked_add(offset)?;
    let bytes = data.get(at..at.checked_add(8)?)?;
    let mut value = [0u8; 8];
    value.copy_from_slice(bytes);
    Some(u64::from_le_bytes(value))
}

/// The q7..q20 block a record uploads, `None` when FPS +0x14 bit 0 is clear.
#[must_use]
pub fn record_state(data: &[u8], record: &fps::Record) -> Option<RecordState> {
    if record.flags & STATE_BLOCK == 0 {
        return None;
    }
    let tag = read_u64(data, record.offset, RECORD_GIFTAG);
    // GIFtag PRE (bit 46): PRIM in bits 47..57.
    let textured = tag
        .filter(|tag| (tag >> 46) & 1 != 0)
        .map(|tag| (tag >> 47) & PRIM_TME != 0);
    Some(RecordState {
        zmsk_lane: read_u32(data, record.offset, RECORD_ZMSK).is_some_and(|value| value & 1 != 0),
        // A block too short for q0xE leaves the field unread: both faces.
        two_sided: read_u16(data, record.offset, RECORD_TWO_SIDED).unwrap_or(1),
        textured,
    })
}

fn bounding_sphere(positions: &[[f32; 3]]) -> ([f32; 3], f32) {
    let Some(first) = positions.first() else {
        return ([0.0; 3], 0.0);
    };
    let (mut low, mut high) = (*first, *first);
    for position in positions {
        for axis in 0..3 {
            low[axis] = low[axis].min(position[axis]);
            high[axis] = high[axis].max(position[axis]);
        }
    }
    let centre: [f32; 3] = std::array::from_fn(|axis| 0.5 * (low[axis] + high[axis]));
    let radius = positions
        .iter()
        .map(|position| distance(*position, centre))
        .fold(0.0f32, f32::max);
    (centre, radius)
}

fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    let d = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
}

fn node_name(node: &ssf::Node<'_>) -> [u8; 16] {
    let mut name = [0u8; 16];
    if let Some(source) = node.name {
        for (out, byte) in name.iter_mut().zip(source.iter()) {
            if *byte == 0 {
                break;
            }
            *out = *byte;
        }
    }
    name
}

/// The textures one package's records bind, decoded once per reference.
struct TextureDecoder<'p> {
    package: &'p [u8],
    remaining: usize,
    planes: Vec<Arc<AlphaPlane>>,
    by_reference: BTreeMap<(usize, [u32; 2]), Option<u32>>,
}

impl TextureDecoder<'_> {
    /// A record texture as the renderer resolves it from the package
    /// (`Prepared::decode_textures_with_texa` with the camera's initial
    /// TEXA). A named database reference or an undecodable image is `None`.
    fn plane(
        &mut self,
        segment: &chain::Segment<'_>,
        entries: &[texture::Entry<'_>],
        reference: [u32; 2],
    ) -> Option<u32> {
        let key = (segment.offset, reference);
        if let Some(index) = self.by_reference.get(&key) {
            return *index;
        }
        let decoded = texture::by_id(entries, reference[0])
            .and_then(|entry| {
                entry.decode_with_options(
                    self.package,
                    reference[1],
                    texture::DecodeOptions {
                        max_image_bytes: IMAGE_BYTES,
                        max_pixels: self.remaining,
                        max_vram_bytes: VRAM_BYTES,
                        texa: Some(gs::Texa::initial_camera_profile()),
                    },
                )
            })
            .ok()
            .and_then(|image| AlphaPlane::from_image(&image));
        let index = decoded.and_then(|plane| {
            self.remaining = self.remaining.checked_sub(plane.alpha.len())?;
            let index = u32::try_from(self.planes.len()).ok()?;
            self.planes.push(Arc::new(plane));
            Some(index)
        });
        self.by_reference.insert(key, index);
        index
    }
}

impl DepthModel {
    /// Every mesh node CreateTree draws, in package order. A mesh whose
    /// geometry or skin cannot be read is left out (the rest still count).
    pub fn from_package(package: &[u8]) -> io::Result<Self> {
        let segments = chain::segments(package, LIMIT)?;
        let mut meshes = Vec::new();
        let mut decoder = TextureDecoder {
            package,
            remaining: TEXEL_LIMIT,
            planes: Vec::new(),
            by_reference: BTreeMap::new(),
        };
        let mut base = 0usize;
        let mut tree_index = 0u32;
        for segment in segments.iter().filter(|segment| segment.magic == *b"FSS\0") {
            let tree = ssf::parse(segment, LIMIT, LIMIT)?;
            let hierarchy = tree.hierarchy()?;
            // A tree without the +0x9E word forces the inherit bits, as
            // occlusion's tree_occluders reads it.
            let inherit = !tree
                .commands
                .iter()
                .any(|command| command.opcode == 4 && command.payload.get(0x1d) == Some(&1));
            let place = TreePlace {
                segments: &segments,
                tree: &tree,
                parents: &hierarchy.parents,
                inherit,
                base,
                tree_index,
                tree_offset: segment.offset,
            };
            for (index, node) in tree.nodes.iter().enumerate() {
                // CreateTree's mesh branches (23AB20..23AC98): categories 0
                // and 2, types 1 and 8; SSF+0x1C bits 0x4080 go to the shadow
                // classes instead.
                if !node.is_mesh() || node.shadow_flags().map_or(true, |flags| flags != 0) {
                    continue;
                }
                if let Ok(Some(mesh)) = Self::mesh(&place, index, &mut decoder) {
                    meshes.try_reserve(1).map_err(io::Error::other)?;
                    meshes.push(mesh);
                }
            }
            base = base
                .checked_add(tree.nodes.len())
                .ok_or_else(|| invalid("FSS node count overflow"))?;
            tree_index = tree_index.saturating_add(1);
        }
        Ok(Self {
            meshes,
            textures: decoder.planes,
        })
    }

    fn mesh(
        place: &TreePlace<'_, '_>,
        index: usize,
        decoder: &mut TextureDecoder<'_>,
    ) -> io::Result<Option<DepthMesh>> {
        let TreePlace {
            segments,
            tree,
            parents,
            inherit,
            base,
            tree_index,
            tree_offset,
        } = *place;
        let ordinal = |local: usize| -> io::Result<u32> {
            u32::try_from(base + local).map_err(io::Error::other)
        };
        let source = tree.spf_attachment_source(index)?;
        let Some(source_node) = tree.nodes.get(source) else {
            return Ok(None);
        };
        let Some(segment_index) = source_node.referenced_segment(segments)? else {
            return Ok(None);
        };
        let Some(segment) = segments.get(segment_index) else {
            return Ok(None);
        };
        if segment.magic != *b"FPS\0" {
            return Ok(None);
        }
        let unpacked = model::unpack(
            segment,
            fps::POSITION_DIVISOR,
            fps::Record::polygon_vif_profile(),
            model::Limits {
                records: LIMIT,
                vertices: VERTEX_LIMIT,
                triangles: TRIANGLE_LIMIT,
            },
        )?;
        let records = fps::records(segment, LIMIT)?;
        // The package's own texture list for this FPS; a list that does not
        // read leaves every record's texture unknown.
        let entries = texture::entries(decoder.package, segment, LIMIT).unwrap_or_default();
        let mut positions = Vec::new();
        let mut triangles = Vec::new();
        let mut uvs: Vec<[f32; 2]> = Vec::new();
        let mut vertex_alpha = Vec::new();
        let mut any_uv = false;
        let mut depth_records = Vec::with_capacity(unpacked.meshes.len());
        let mut counts = Vec::with_capacity(unpacked.meshes.len());
        let mut record_of = Vec::with_capacity(unpacked.meshes.len());
        for mesh in &unpacked.meshes {
            let record = records
                .iter()
                .position(|record| record.offset == mesh.geometry.record_offset);
            let state = record
                .and_then(|record| records.get(record))
                .and_then(|record| record_state(segment.data, record));
            let texture = mesh
                .material
                .and_then(|material| unpacked.material_offsets.get(material))
                .and_then(|&offset| fps::DrawRecord::read_at(segment.data, offset).ok())
                .and_then(|draw| decoder.plane(segment, &entries, draw.texture));
            let first = u32::try_from(positions.len()).map_err(io::Error::other)?;
            let first_triangle = u32::try_from(triangles.len()).map_err(io::Error::other)?;
            let count = mesh.geometry.positions.len();
            positions.try_reserve(count).map_err(io::Error::other)?;
            positions.extend_from_slice(&mesh.geometry.positions);
            match mesh.geometry.uvs.as_ref().filter(|uvs| uvs.len() == count) {
                Some(stored) => {
                    any_uv = true;
                    uvs.extend_from_slice(stored);
                }
                None => uvs.extend(std::iter::repeat_n([0.0; 2], count)),
            }
            match mesh
                .geometry
                .colours
                .as_ref()
                .filter(|colours| colours.len() == count)
            {
                Some(colours) => vertex_alpha.extend(colours.iter().map(|colour| Some(colour[3]))),
                None => vertex_alpha.extend(std::iter::repeat_n(None, count)),
            }
            triangles
                .try_reserve(mesh.geometry.triangles.len())
                .map_err(io::Error::other)?;
            for triangle in &mesh.geometry.triangles {
                triangles.push(triangle.map(|vertex| vertex.saturating_add(first)));
            }
            depth_records.push(DepthRecord {
                first_triangle,
                triangle_count: u32::try_from(mesh.geometry.triangles.len())
                    .map_err(io::Error::other)?,
                state,
                bound: mesh.material.is_some(),
                texture,
            });
            counts.push(count);
            record_of.push(record);
        }
        if triangles.is_empty() {
            return Ok(None);
        }
        if !any_uv {
            uvs.clear();
        }
        // The physique modifier and the wave modifiers: the source's children.
        let mut modifier = None;
        let mut waves = Vec::new();
        for (child, candidate) in tree.nodes.iter().enumerate() {
            if parents.get(child).copied().flatten() != Some(source) {
                continue;
            }
            match candidate.node_type() {
                PHYSIQUE_NODE => {
                    if modifier.is_some() {
                        return Err(invalid("multiple physique modifiers"));
                    }
                    modifier = Some(candidate);
                }
                // CWaveModifier::ApplyModifier 26D0C0 stores each vertex's
                // cell height in its y (vertex +4); the normal-wave variant
                // moves no vertex. A wave that does not read is left out.
                physique::NODE_WAVE => {
                    let cells = candidate
                        .referenced_segment(segments)
                        .ok()
                        .flatten()
                        .and_then(|target| segments.get(target))
                        .and_then(|target| {
                            physique::parse_wave(target, physique::ModifierLimits::default()).ok()
                        })
                        .and_then(|wave| wave.record_cells(&counts).ok());
                    if let Some(cells) = cells {
                        waves.push(DepthWave {
                            modifier_node: u32::try_from(child).map_err(io::Error::other)?,
                            cells: cells.into_iter().flatten().collect(),
                        });
                    }
                }
                _ => {}
            }
        }
        let skin = match modifier {
            None => None,
            Some(modifier) => Some(Self::skin(
                segments,
                segment,
                modifier,
                &records,
                &counts,
                &record_of,
                positions.len(),
                &ordinal,
            )?),
        };
        let static_world = crate::world::occlusion::node_world(tree, parents, index, None, inherit);
        let mut root = None;
        let mut lineage = Vec::new();
        let mut current = Some(index);
        for _ in 0..=tree.nodes.len() {
            let Some(at) = current else { break };
            let Some(node) = tree.nodes.get(at) else {
                break;
            };
            if at != index {
                lineage.push(node_name(node));
            }
            if root.is_none() && node.category() == 3 {
                root = u32::try_from(at).ok();
            }
            current = parents.get(at).copied().flatten();
        }
        let node = &tree.nodes[index];
        let render_flags = read_u32(node.data, 0, 0x1c).unwrap_or(0);
        // CPolygonObject::IsTransparent 20B128..20B1BC over the SPF header:
        // +0x54 bit 0 is bucket 8; with +4 set, +0x3C 5 is 8 and 6 is 11.
        let after_store = fps::transparency_header(segment).is_ok_and(|header| {
            header.flags_54 & 1 != 0 || (header.field_04 != 0 && matches!(header.kind_3c, 5 | 6))
        });
        let screen_locked = read_u16(node.data, 0, 2).is_some_and(|offset| offset >= 0x90)
            && read_u32(node.data, 0, 0x8c) == Some(1);
        let (authored_centre, authored_radius) = match (
            fps::bounding_center(segment),
            fps::shadow_probe_y_offset(segment),
        ) {
            (Ok(centre), Ok(radius)) => (centre, radius),
            _ => ([0.0; 3], crate::clip_out_model::DEFAULT_RADIUS),
        };
        let (centre, radius) = bounding_sphere(&positions);
        Ok(Some(DepthMesh {
            tree: tree_index,
            tree_offset,
            local: u32::try_from(index).map_err(io::Error::other)?,
            node: ordinal(index)?,
            source: ordinal(source)?,
            source_local: u32::try_from(source).map_err(io::Error::other)?,
            static_world,
            root,
            positions,
            triangles,
            records: depth_records,
            uvs,
            vertex_alpha,
            waves,
            skin,
            centre,
            radius,
            authored_centre,
            authored_radius,
            name: node_name(node),
            category: node.category(),
            node_type: node.node_type(),
            lineage,
            forced_transparent: render_flags & FORCED_TRANSPARENT != 0,
            after_store,
            spf_keeps_depth: segment
                .data
                .get(SPF_KEEPS_DEPTH)
                .is_some_and(|byte| *byte != 0),
            screen_locked,
        }))
    }

    #[allow(clippy::too_many_arguments)]
    fn skin(
        segments: &[chain::Segment<'_>],
        segment: &chain::Segment<'_>,
        modifier: &ssf::Node<'_>,
        records: &[fps::Record],
        counts: &[usize],
        record_of: &[Option<usize>],
        vertex_count: usize,
        ordinal: &dyn Fn(usize) -> io::Result<u32>,
    ) -> io::Result<MeshSkin> {
        let target = modifier
            .referenced_segment(segments)?
            .ok_or_else(|| invalid("physique attachment not found"))?;
        let header = physique::parse_header(
            segments
                .get(target)
                .ok_or_else(|| invalid("physique segment out of range"))?,
            LIMIT,
            LIMIT,
        )?;
        let blocks = header.influence_blocks(VERTEX_LIMIT, INFLUENCE_LIMIT)?;
        if blocks.len() != counts.len() {
            return Err(invalid("physique/FPS record count mismatch"));
        }
        let mut bones = Vec::with_capacity(header.bone_nodes.len());
        for (bone, &node) in header.bone_nodes.iter().enumerate() {
            let node = usize::try_from(node).map_err(io::Error::other)?;
            bones.push((ordinal(node)?, header.inverse_bind_rows(bone)?));
        }
        let mut vertices = Vec::with_capacity(vertex_count);
        for ((block, &count), record) in blocks.iter().zip(counts).zip(record_of) {
            let record_skin = match record.and_then(|record| records.get(record)) {
                Some(record) => record.record_skin(segment.data, count)?,
                None => None,
            };
            if let Some(record_skin) = record_skin {
                if record_skin.slots.len() != count || record_skin.weights.len() != count {
                    return Err(invalid("record skinning vertex count mismatch"));
                }
                for (slots, weights) in record_skin.slots.iter().zip(&record_skin.weights) {
                    vertices.push(VertexSkin::Record {
                        slots: slots.map(|slot| u16::try_from(slot).unwrap_or(u16::MAX)),
                        weights: *weights,
                    });
                }
                continue;
            }
            if block.vertices.len() != count {
                return Err(invalid("skinning vertex count mismatch"));
            }
            let slots = block.bone_slots(bones.len())?;
            for (vertex, range) in block.vertices.iter().enumerate() {
                let mut entry = (0u8, [0u16; 4], [0.0f32; 4]);
                for (influence, index) in range.clone().enumerate() {
                    let slot = *slots
                        .get(index)
                        .ok_or_else(|| invalid("skinning palette range mismatch"))?;
                    if influence >= 4 {
                        return Err(invalid("unsupported physique influence"));
                    }
                    entry.1[influence] = u16::try_from(slot).map_err(io::Error::other)?;
                    entry.2[influence] = block.effective_weight(vertex, influence)?;
                    entry.0 += 1;
                }
                vertices.push(VertexSkin::Block {
                    count: entry.0,
                    slots: entry.1,
                    weights: entry.2,
                });
            }
        }
        Ok(MeshSkin { bones, vertices })
    }
}

/// One FSS tree's place in its package, for [`DepthModel::mesh`].
#[derive(Clone, Copy)]
struct TreePlace<'s, 'a> {
    segments: &'s [chain::Segment<'a>],
    tree: &'s ssf::Tree<'a>,
    parents: &'s [Option<usize>],
    inherit: bool,
    base: usize,
    tree_index: u32,
    tree_offset: usize,
}

/// One palette entry in column form (`SkinMatrix`).
pub type SkinColumns = [[f32; 4]; 4];

/// `SkinMatrix::from_engine_rows` (lycoris_assets::skin): MakeBoneMatrix's
/// three computed rows at each stage, the fourth kept, then transposed.
#[must_use]
pub fn skin_matrix(inverse_mesh: &Matrix, bone: &Matrix, inverse_bind: &Matrix) -> SkinColumns {
    fn product_rows(left: &Matrix, right: &Matrix, fourth: [f32; 4]) -> Matrix {
        let mut result = [[0.; 4]; 4];
        for (row, output) in result.iter_mut().take(3).enumerate() {
            for (column, value) in output.iter_mut().enumerate() {
                let mut acc = right[0][column] * left[row][0];
                acc += right[1][column] * left[row][1];
                acc += right[2][column] * left[row][2];
                *value = acc + right[3][column] * left[row][3];
            }
        }
        result[3] = fourth;
        result
    }
    let intermediate = product_rows(bone, inverse_bind, bone[3]);
    let rows = product_rows(inverse_mesh, &intermediate, intermediate[3]);
    std::array::from_fn(|column| std::array::from_fn(|row| rows[row][column]))
}

fn skin_point(columns: &SkinColumns, vector: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|lane| {
        let mut acc = columns[0][lane] * vector[0];
        acc += columns[1][lane] * vector[1];
        acc += columns[2][lane] * vector[2];
        acc + columns[3][lane]
    })
}

impl MeshSkin {
    /// `build_palette` against the source's world and each bone's world.
    /// `None` when a bone has no world.
    pub fn palette(
        &self,
        source_world: &Matrix,
        mut world_of: impl FnMut(u32) -> Option<Matrix>,
    ) -> Option<Vec<SkinColumns>> {
        let inverse_mesh = inverse_rotate(source_world);
        self.bones
            .iter()
            .map(|(node, inverse_bind)| {
                Some(skin_matrix(&inverse_mesh, &world_of(*node)?, inverse_bind))
            })
            .collect()
    }

    /// One vertex deformed into the source's frame.
    fn deform(
        &self,
        palette: &[SkinColumns],
        vertex: usize,
        position: [f32; 3],
    ) -> Option<[f32; 3]> {
        match *self.vertices.get(vertex)? {
            VertexSkin::Block {
                count,
                slots,
                weights,
            } => {
                let mut out = [0.0; 3];
                for influence in 0..usize::from(count) {
                    let moved = skin_point(palette.get(usize::from(slots[influence]))?, position);
                    for lane in 0..3 {
                        if influence == 0 {
                            out[lane] = if count == 1 {
                                moved[lane]
                            } else {
                                moved[lane] * weights[0]
                            };
                        } else {
                            out[lane] += moved[lane] * weights[influence];
                        }
                    }
                }
                Some(out)
            }
            VertexSkin::Record { slots, weights } => {
                let mut out = [0.0; 3];
                let mut live = false;
                for influence in 0..2 {
                    let weight = weights[influence];
                    if weight <= 0.0 {
                        continue;
                    }
                    let moved = skin_point(palette.get(usize::from(slots[influence]))?, position);
                    for lane in 0..3 {
                        out[lane] += moved[lane] * weight;
                    }
                    live = true;
                }
                Some(if live { out } else { position })
            }
        }
    }
}

/// A wave grid's heights for one mesh this Run: `(modifier node, field)`,
/// the published `WavePresentation::field` of a `WaveKind::Height` owner.
pub type WaveHeights<'a> = (u32, &'a [[f32; 4]]);

impl DepthMesh {
    /// The vertices in the source's frame after the wave modifiers'
    /// ApplyModifier (26D0C0: vertex y = the cell's height). A wave without
    /// a published grid leaves its vertices as stored.
    #[must_use]
    pub fn waved_positions(&self, grids: &[WaveHeights<'_>]) -> Option<Vec<[f32; 3]>> {
        let mut positions = self.positions.clone();
        let mut moved = false;
        for wave in &self.waves {
            let Some((_, field)) = grids
                .iter()
                .find(|(modifier, _)| *modifier == wave.modifier_node)
            else {
                continue;
            };
            for (position, cell) in positions.iter_mut().zip(&wave.cells) {
                if let Some(height) = field.get(usize::from(*cell)) {
                    position[1] = height[0];
                    moved = true;
                }
            }
        }
        moved.then_some(positions)
    }

    /// The vertices in the world: skinned in the source's frame when the
    /// mesh has a palette, then placed by the node's world.
    #[must_use]
    pub fn world_positions(
        &self,
        world: &Matrix,
        palette: Option<&[SkinColumns]>,
    ) -> Option<Vec<[f32; 3]>> {
        self.world_positions_from(&self.positions, world, palette)
    }

    /// [`Self::world_positions`] over `local` (the stored or waved vertices).
    #[must_use]
    pub fn world_positions_from(
        &self,
        local: &[[f32; 3]],
        world: &Matrix,
        palette: Option<&[SkinColumns]>,
    ) -> Option<Vec<[f32; 3]>> {
        let mut out = Vec::new();
        out.try_reserve_exact(local.len()).ok()?;
        for (vertex, position) in local.iter().enumerate() {
            let local = match (&self.skin, palette) {
                (Some(skin), Some(palette)) => skin.deform(palette, vertex, *position)?,
                _ => *position,
            };
            out.push(transform_point(world, local));
        }
        Some(out)
    }

    /// The bounding sphere through `world`: the centre placed, the radius
    /// scaled by the largest column.
    #[must_use]
    pub fn world_sphere(&self, world: &Matrix) -> ([f32; 3], f32) {
        let scale = (0..3)
            .map(|column| {
                (world[0][column] * world[0][column]
                    + world[1][column] * world[1][column]
                    + world[2][column] * world[2][column])
                    .sqrt()
            })
            .fold(0.0f32, f32::max);
        (transform_point(world, self.centre), self.radius * scale)
    }

    /// Paint this mesh's records in order: each record's block updates the
    /// carried VU state, and the triangles of the records that write Z (q8.w
    /// carried, OR the object's VU 0x0F.y) go to `out` when some block can
    /// see them. `object_zmsk` is PrepareForRendering's VU 0x0F.y. Without
    /// `positions` (a mesh no block sees) only the state is carried.
    pub fn paint(
        &self,
        textures: &[Arc<AlphaPlane>],
        positions: Option<&[[f32; 3]]>,
        object_zmsk: bool,
        carry: &mut CarryState,
        blocks: &[BlockBounds],
        out: &mut Surface,
    ) {
        for record in &self.records {
            if let Some(state) = record.state {
                carry.zmsk_lane = state.zmsk_lane;
                carry.two_sided = Some(state.two_sided);
                if let Some(textured) = state.textured {
                    carry.textured = Some(textured);
                }
            }
            // The draw binding goes with the block (fps::draw_bindings
            // carries it inside the mesh); with none the GS keeps TEX0.
            if record.bound {
                carry.texture = record
                    .texture
                    .and_then(|index| textures.get(index as usize))
                    .cloned();
            }
            let Some(positions) = positions else {
                continue;
            };
            if carry.zmsk_lane || object_zmsk {
                continue;
            }
            // VU 0x29.z is taken as 0 (fix-autofocus-c.md): zero culls.
            let single_sided = carry.two_sided == Some(0);
            let texture = match carry.textured {
                Some(true) => match &carry.texture {
                    Some(plane) => Some(Some(out.texture_index(plane))),
                    // Textured with no decoded alpha: no test.
                    None => None,
                },
                Some(false) => Some(None),
                None => None,
            };
            let first = record.first_triangle as usize;
            let end = first.saturating_add(record.triangle_count as usize);
            for indices in self.triangles.get(first..end).unwrap_or(&[]) {
                let corners = indices.map(|vertex| positions.get(vertex as usize).copied());
                let [Some(a), Some(b), Some(c)] = corners else {
                    continue;
                };
                let triangle = [a, b, c];
                if blocks.iter().all(|block| block.triangle_outside(&triangle)) {
                    continue;
                }
                let alpha = texture.and_then(|texture| {
                    let vertex = indices.map(|vertex| {
                        self.vertex_alpha
                            .get(vertex as usize)
                            .copied()
                            .flatten()
                            .map(f32::from)
                    });
                    let [Some(a0), Some(a1), Some(a2)] = vertex else {
                        // No colour stream: the vertex alpha is not known.
                        return None;
                    };
                    let uvs = indices
                        .map(|vertex| self.uvs.get(vertex as usize).copied().unwrap_or([0.0; 2]));
                    if texture.is_some() && self.uvs.is_empty() {
                        return None;
                    }
                    Some(FaceAlpha {
                        vertex: [a0, a1, a2],
                        uvs,
                        texture,
                    })
                });
                out.push(
                    triangle,
                    Face {
                        single_sided,
                        alpha,
                    },
                );
            }
        }
    }
}

/// The VU1 and GS state a record without its own block draws with: what the
/// last block painted before it left in VU memory and the GS. The frame
/// starts with the draw environment's ZBUF (no mask, SetDrawEnviroment
/// 1291A0); the face switch, PRIM and TEX0 before any block are not known.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CarryState {
    pub zmsk_lane: bool,
    pub two_sided: Option<u16>,
    pub textured: Option<bool>,
    pub texture: Option<Arc<AlphaPlane>>,
}

/// What the alpha test needs at a hit: the three vertices' alpha bytes,
/// their UVs and the texture (an index into [`Surface::textures`]), `None`
/// for an untextured record.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FaceAlpha {
    pub vertex: [f32; 3],
    pub uvs: [[f32; 2]; 3],
    pub texture: Option<u32>,
}

impl FaceAlpha {
    /// TEST_1 ATST GREATER, AREF 0 at barycentric `(u, v)`: the Gouraud
    /// vertex alpha, MODULATE `(At * Av) >> 7` for a textured record, and the
    /// pixel passes when the result is above 0. A coordinate that is not
    /// finite passes.
    #[must_use]
    pub fn passes(&self, textures: &[Arc<AlphaPlane>], u: f32, v: f32) -> bool {
        let w = 1.0 - u - v;
        let vertex = (w * self.vertex[0] + u * self.vertex[1] + v * self.vertex[2]).floor();
        let alpha = match self.texture {
            None => vertex,
            Some(index) => {
                let Some(plane) = textures.get(index as usize) else {
                    return true;
                };
                let uv = [
                    w * self.uvs[0][0] + u * self.uvs[1][0] + v * self.uvs[2][0],
                    w * self.uvs[0][1] + u * self.uvs[1][1] + v * self.uvs[2][1],
                ];
                let Some(texel) = plane.sample(uv) else {
                    return true;
                };
                (texel * vertex / GS_ONE).floor().min(255.0)
            }
        };
        alpha >= 1.0
    }
}

/// How retail draws one triangle of a surface.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Face {
    /// `_$ncnlnf_loop` culls it unless it turns counter-clockwise on screen.
    pub single_sided: bool,
    /// `None`: no alpha test is applied (the inputs are not known).
    pub alpha: Option<FaceAlpha>,
}

/// World-space Z-writing triangles of one drawn object near the focus points.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Surface {
    pub triangles: Vec<[[f32; 3]; 3]>,
    /// Parallel to `triangles`; empty: every triangle draws both faces with
    /// no alpha test.
    pub faces: Vec<Face>,
    pub textures: Vec<Arc<AlphaPlane>>,
}

impl Surface {
    /// Triangles drawn from both sides with no alpha test.
    #[must_use]
    pub fn from_triangles(triangles: Vec<[[f32; 3]; 3]>) -> Self {
        Self {
            triangles,
            ..Self::default()
        }
    }

    #[must_use]
    pub fn face(&self, index: usize) -> Face {
        self.faces.get(index).copied().unwrap_or_default()
    }

    pub fn push(&mut self, triangle: [[f32; 3]; 3], face: Face) {
        // Keep `faces` parallel once a face is stated.
        if self.faces.len() < self.triangles.len() {
            self.faces.resize(self.triangles.len(), Face::default());
        }
        self.triangles.push(triangle);
        self.faces.push(face);
    }

    /// The index of `plane` in `textures`, added once.
    pub fn texture_index(&mut self, plane: &Arc<AlphaPlane>) -> u32 {
        if let Some(index) = self
            .textures
            .iter()
            .position(|held| Arc::ptr_eq(held, plane))
        {
            return index as u32;
        }
        self.textures.push(Arc::clone(plane));
        (self.textures.len() - 1) as u32
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.triangles.is_empty()
    }
}

/// One readback block's sample rays bounded by planes through the eye: the
/// four sides through its corner pixels' rays, and the near plane.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BlockBounds {
    /// `(normal, offset)`: a point `p` is inside when `normal . p + offset`
    /// is not negative.
    pub planes: [([f32; 3], f32); 5],
}

pub(crate) fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

pub(crate) fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub(crate) fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

impl BlockBounds {
    /// `corners` are the world directions of the block's four corner sample
    /// pixels in the order (x0, y0), (x1, y0), (x1, y1), (x0, y1); `forward`
    /// is the camera's view axis.
    #[must_use]
    pub fn new(eye: [f32; 3], corners: [[f32; 3]; 4], forward: [f32; 3], near: f32) -> Self {
        let centre: [f32; 3] = std::array::from_fn(|axis| {
            0.25 * (corners[0][axis] + corners[1][axis] + corners[2][axis] + corners[3][axis])
        });
        let side = |a: [f32; 3], b: [f32; 3]| {
            let mut normal = cross(a, b);
            if dot(normal, centre) < 0.0 {
                normal = normal.map(|value| -value);
            }
            (normal, -dot(normal, eye))
        };
        Self {
            planes: [
                side(corners[0], corners[1]),
                side(corners[1], corners[2]),
                side(corners[2], corners[3]),
                side(corners[3], corners[0]),
                (forward, -(dot(forward, eye) + near)),
            ],
        }
    }

    #[must_use]
    pub fn sphere_outside(&self, centre: [f32; 3], radius: f32) -> bool {
        self.planes.iter().any(|(normal, offset)| {
            let length = dot(*normal, *normal).sqrt();
            dot(*normal, centre) + offset < -radius * length
        })
    }

    #[must_use]
    pub fn triangle_outside(&self, triangle: &[[f32; 3]; 3]) -> bool {
        self.planes.iter().any(|(normal, offset)| {
            triangle
                .iter()
                .all(|vertex| dot(*normal, *vertex) + offset < 0.0)
        })
    }
}

/// The ray parameter at which `origin + t * direction` crosses the
/// triangle, from either side.
#[must_use]
pub fn ray_triangle(
    origin: [f32; 3],
    direction: [f32; 3],
    triangle: &[[f32; 3]; 3],
) -> Option<f32> {
    ray_hit(origin, direction, triangle).map(|(t, _, _)| t)
}

/// [`ray_triangle`] with the hit's barycentric `(u, v)` (weights of the
/// second and third corner). The ray parameter is linear in the view depth,
/// so the weights are the perspective-correct ones the GS interpolates.
#[must_use]
pub fn ray_hit(
    origin: [f32; 3],
    direction: [f32; 3],
    triangle: &[[f32; 3]; 3],
) -> Option<(f32, f32, f32)> {
    let edge1 = sub(triangle[1], triangle[0]);
    let edge2 = sub(triangle[2], triangle[0]);
    let p = cross(direction, edge2);
    let determinant = dot(edge1, p);
    if determinant == 0.0 || !determinant.is_finite() {
        return None;
    }
    let inverse = 1.0 / determinant;
    let s = sub(origin, triangle[0]);
    let u = dot(s, p) * inverse;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = cross(s, edge1);
    let v = dot(direction, q) * inverse;
    if !(v >= 0.0 && u + v <= 1.0) {
        return None;
    }
    let t = dot(edge2, q) * inverse;
    t.is_finite().then_some((t, u, v))
}

/// The triangles of `positions` (by `indices`) that some block can see.
#[must_use]
pub fn surface(positions: &[[f32; 3]], indices: &[[u32; 3]], blocks: &[BlockBounds]) -> Surface {
    let mut triangles = Vec::new();
    for triangle in indices {
        let corners = triangle.map(|vertex| positions.get(vertex as usize).copied());
        let [Some(a), Some(b), Some(c)] = corners else {
            continue;
        };
        let triangle = [a, b, c];
        if blocks.iter().all(|block| block.triangle_outside(&triangle)) {
            continue;
        }
        triangles.push(triangle);
    }
    Surface::from_triangles(triangles)
}
