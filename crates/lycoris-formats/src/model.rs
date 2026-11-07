//! Stored FPS meshes and their inherited headers, before runtime deformation.
use crate::{chain::Segment, fps, physique, ssf, vif};
use std::{collections::BTreeMap, io};

#[derive(Debug)]
pub struct Mesh {
    pub geometry: fps::Geometry,
    /// Index in Prepared::materials; absent means incoming draw state is unknown.
    pub material: Option<usize>,
}
#[derive(Debug)]
pub struct Prepared<'a> {
    pub meshes: Vec<Mesh>,
    pub materials: Vec<fps::DrawRecord<'a>>,
    pub outgoing: vif::Registers,
}
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct Limits {
    pub records: usize,
    pub vertices: usize,
    pub triangles: usize,
}
#[derive(Debug)]
pub struct TextureAsset {
    pub reference: [u32; 2],
    /// A failed reference is retained for inspection, never replaced by pixels.
    pub decoded: Result<crate::fis::RgbaImage, String>,
}
#[derive(Debug)]
pub struct Textures {
    pub assets: Vec<TextureAsset>,
    /// Parallel to Prepared::materials: first slot and optional second slot.
    pub materials: Vec<[Option<usize>; 2]>,
}
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct TextureLimits {
    pub image_bytes: usize,
    pub total_pixels: usize,
    pub vram_bytes: usize,
}
impl Prepared<'_> {
    /// Resolve stored references for inspection and subsequent GPU preparation.
    /// Slot presence does not establish that the final runtime PRIM samples it.
    pub fn decode_textures(
        &self,
        package: &[u8],
        entries: &[crate::texture::Entry<'_>],
        limits: TextureLimits,
    ) -> io::Result<Textures> {
        self.decode_textures_with_texa(package, entries, limits, None)
    }
    /// TEXA is shared for this preparation; later environment changes require
    /// re-expansion of PSMCT24 assets before sampling.
    pub fn decode_textures_with_texa(
        &self,
        package: &[u8],
        entries: &[crate::texture::Entry<'_>],
        limits: TextureLimits,
        texa: Option<crate::gs::Texa>,
    ) -> io::Result<Textures> {
        let mut assets = Vec::new();
        let capacity = self
            .materials
            .len()
            .checked_mul(2)
            .ok_or_else(|| io::Error::other("material slot count overflow"))?;
        assets
            .try_reserve_exact(capacity)
            .map_err(io::Error::other)?;
        let mut materials = Vec::new();
        materials
            .try_reserve_exact(self.materials.len())
            .map_err(io::Error::other)?;
        let mut cache = BTreeMap::new();
        let mut remaining = limits.total_pixels;
        for material in &self.materials {
            let mut slots = [None; 2];
            for (slot, reference) in [Some(material.texture), material.second_texture]
                .into_iter()
                .enumerate()
            {
                let Some(reference) = reference else { continue };
                let index = match cache.get(&reference) {
                    Some(&index) => index,
                    None => {
                        let decoded =
                            crate::texture::by_id(entries, reference[0]).and_then(|entry| {
                                entry.decode_with_options(
                                    package,
                                    reference[1],
                                    crate::texture::DecodeOptions {
                                        max_image_bytes: limits.image_bytes,
                                        max_pixels: remaining,
                                        max_vram_bytes: limits.vram_bytes,
                                        texa,
                                    },
                                )
                            });
                        if let Ok(image) = &decoded {
                            remaining =
                                remaining.checked_sub(image.pixels.len()).ok_or_else(|| {
                                    io::Error::other("decoded texture budget exceeded")
                                })?;
                        }
                        let index = assets.len();
                        assets.push(TextureAsset {
                            reference,
                            decoded: decoded.map_err(|error| error.to_string()),
                        });
                        cache.insert(reference, index);
                        index
                    }
                };
                slots[slot] = Some(index);
            }
            materials.push(slots);
        }
        Ok(Textures { assets, materials })
    }
}
/// Retain decoded geometry and deduplicated material headers for one FPS.
/// Limits for vertices/triangles apply to the entire result, not each record.
/// Incoming state and position scale are explicit evidence-dependent inputs.
///
/// This is [`unpack`] followed by [`Unpacked::into_prepared`]; there is one VIF
/// unpack in this crate and both entry points run it.
pub fn prepare<'a>(
    segment: &Segment<'a>,
    position_divisor: f32,
    incoming: vif::Registers,
    limits: Limits,
) -> io::Result<Prepared<'a>> {
    unpack(segment, position_divisor, incoming, limits)?.into_prepared(segment)
}

/// One record's decoded geometry and the index of the draw header it binds,
/// before any draw header has been read. [`Mesh`] without a borrow.
#[derive(Debug)]
pub struct UnpackedMesh {
    pub geometry: fps::Geometry,
    /// Index into [`Unpacked::material_offsets`]; absent means incoming draw
    /// state is unknown, exactly as [`Mesh::material`] means it.
    pub material: Option<usize>,
}

/// The **pose-independent** half of [`prepare`]: the VIF unpack, the record and
/// draw-binding tables, and the deduplicated draw-header offsets.
///
/// Nothing here is a function of a pose, a placement matrix or a scale-flag
/// mode — those reach `lycoris_render::pose::prepare_posed`'s skinning and
/// world-transform stage, which consumes this and never re-runs it. It borrows
/// nothing, so a caller may retain one beside the package bytes it was unpacked
/// from and rebuild a [`Prepared`] from it per tick with
/// [`Unpacked::to_prepared`].
///
/// **The retained value is not the package's identity.** A caller that keeps
/// one must key it by the package bytes it came from, because a `Segment` of a
/// different package would produce different draw headers over the same
/// geometry.
#[derive(Debug)]
pub struct Unpacked {
    pub meshes: Vec<UnpackedMesh>,
    /// Package offsets of the deduplicated draw headers, in the order
    /// [`Prepared::materials`] holds them.
    pub material_offsets: Vec<usize>,
    pub outgoing: vif::Registers,
    vertices: usize,
    triangles: usize,
}

impl Unpacked {
    /// Vertices over every record, which is what [`prepare`]'s running budget
    /// subtracts in total.
    #[must_use]
    pub fn vertices(&self) -> usize {
        self.vertices
    }
    /// Triangles over every record.
    #[must_use]
    pub fn triangles(&self) -> usize {
        self.triangles
    }

    /// A **lower bound** on the heap this retained unpack holds, for a caller
    /// bounding a cache by bytes: the geometry vectors and the offset table.
    /// It is the sum of the allocations this type owns, not an allocator's
    /// accounting of them.
    #[must_use]
    pub fn retained_bytes(&self) -> usize {
        let mut total = self.material_offsets.len() * std::mem::size_of::<usize>();
        for mesh in &self.meshes {
            let geometry = &mesh.geometry;
            total += geometry.positions.len() * std::mem::size_of::<[f32; 3]>();
            total += geometry.triangles.len() * std::mem::size_of::<[u32; 3]>();
            total += geometry
                .colours
                .as_ref()
                .map_or(0, |values| values.len() * std::mem::size_of::<[u8; 4]>());
            total += geometry
                .normals
                .as_ref()
                .map_or(0, |values| values.len() * std::mem::size_of::<[f32; 3]>());
            total += geometry
                .uvs
                .as_ref()
                .map_or(0, |values| values.len() * std::mem::size_of::<[f32; 2]>());
            total += std::mem::size_of::<UnpackedMesh>();
        }
        total
    }

    /// The budget test [`prepare`] performs while it unpacks, for a caller
    /// re-using a retained unpack under a fresh set of limits.
    ///
    /// `prepare` subtracts each record's counts from the running budget and
    /// fails on the first underflow; the running total is monotone, so it fails
    /// exactly when the *sum* exceeds the limit, which is what is checked here.
    /// **A refusal here and a refusal there are the same refusal, not the same
    /// message**: `prepare` never reaches its own `checked_sub` for a vertex
    /// overflow, because `fps::Record::geometry_with_initial` refuses the
    /// record's own packet against the remaining budget first ("position shape
    /// or budget invalid") and `topology::triangles` does the same for strips.
    /// What is guaranteed is the decision — a retained unpack is never served
    /// under a ceiling that would have refused the decode — and these two
    /// messages name which ceiling it was.
    pub fn fits(&self, limits: Limits) -> io::Result<()> {
        if self.vertices > limits.vertices {
            return Err(io::Error::other("model vertex budget exceeded"));
        }
        if self.triangles > limits.triangles {
            return Err(io::Error::other("model triangle budget exceeded"));
        }
        Ok(())
    }

    /// Rebuild the borrowed half — the draw headers — over a **copy** of this
    /// unpack's geometry, leaving the retained one intact.
    ///
    /// `segment` must be the segment this was unpacked from; a different one
    /// would read different bytes at the retained offsets. The caller owns that
    /// pairing, which is why the retained value carries no identity of its own.
    pub fn to_prepared<'a>(&self, segment: &Segment<'a>) -> io::Result<Prepared<'a>> {
        let mut meshes = Vec::new();
        meshes
            .try_reserve_exact(self.meshes.len())
            .map_err(io::Error::other)?;
        for mesh in &self.meshes {
            meshes.push(Mesh {
                geometry: clone_geometry(&mesh.geometry)?,
                material: mesh.material,
            });
        }
        Ok(Prepared {
            meshes,
            materials: self.read_materials(segment)?,
            outgoing: self.outgoing.clone(),
        })
    }

    /// [`Self::to_prepared`] over the buffers this unpack's own records were
    /// handed out in last time, so a per-tick rebuild reuses them instead of
    /// asking the allocator for fresh pages every picture.
    ///
    /// `pool` is indexed by record, and a slot holds the geometry that record
    /// was last handed out in. A slot whose **shape** still matches the record
    /// — the same vertex and triangle counts and the same present streams —
    /// keeps its triangles, UVs and stored colours, because the pose stage
    /// rewrites only positions and normals and those two are copied back over.
    /// A slot that does not match, or an empty one, is refilled or allocated
    /// whole. Either way the result is what [`Self::to_prepared`] returns, byte
    /// for byte.
    ///
    /// **The caller owns the invariant** that a pooled slot still holds this
    /// record's static streams: it must return only geometries this unpack
    /// handed out, unmodified except for their positions and normals. The
    /// shape test is the guard, not the proof.
    pub fn to_prepared_pooled<'a>(
        &self,
        segment: &Segment<'a>,
        pool: &mut [Option<fps::Geometry>],
    ) -> io::Result<Prepared<'a>> {
        let mut meshes = Vec::new();
        meshes
            .try_reserve_exact(self.meshes.len())
            .map_err(io::Error::other)?;
        for (index, mesh) in self.meshes.iter().enumerate() {
            let geometry = match pool.get_mut(index).and_then(Option::take) {
                Some(mut held) => {
                    if same_shape(&held, &mesh.geometry) {
                        held.positions.copy_from_slice(&mesh.geometry.positions);
                        if let (Some(target), Some(source)) =
                            (held.normals.as_mut(), mesh.geometry.normals.as_ref())
                        {
                            target.copy_from_slice(source);
                        }

                        if let (Some(target), Some(source)) =
                            (held.colours.as_mut(), mesh.geometry.colours.as_ref())
                        {
                            target.copy_from_slice(source);
                        }
                        // UV modifiers (CUVShiftModifier) write the held UVs;
                        // reuse must restore the stored ones like a fresh unpack.
                        if let (Some(target), Some(source)) =
                            (held.uvs.as_mut(), mesh.geometry.uvs.as_ref())
                        {
                            target.copy_from_slice(source);
                        }
                    } else {
                        refill_geometry(&mut held, &mesh.geometry)?;
                    }
                    held
                }
                None => clone_geometry(&mesh.geometry)?,
            };
            meshes.push(Mesh {
                geometry,
                material: mesh.material,
            });
        }
        Ok(Prepared {
            meshes,
            materials: self.read_materials(segment)?,
            outgoing: self.outgoing.clone(),
        })
    }

    /// Records this unpack holds, which is how long a pool for
    /// [`Self::to_prepared_pooled`] has to be.
    #[must_use]
    pub fn records(&self) -> usize {
        self.meshes.len()
    }

    /// [`Self::to_prepared`] consuming the unpack, so the build path moves its
    /// geometry instead of copying it.
    pub fn into_prepared<'a>(self, segment: &Segment<'a>) -> io::Result<Prepared<'a>> {
        let materials = self.read_materials(segment)?;
        let mut meshes = Vec::new();
        meshes
            .try_reserve_exact(self.meshes.len())
            .map_err(io::Error::other)?;
        for mesh in self.meshes {
            meshes.push(Mesh {
                geometry: mesh.geometry,
                material: mesh.material,
            });
        }
        Ok(Prepared {
            meshes,
            materials,
            outgoing: self.outgoing,
        })
    }

    fn read_materials<'a>(&self, segment: &Segment<'a>) -> io::Result<Vec<fps::DrawRecord<'a>>> {
        let mut materials = Vec::new();
        materials
            .try_reserve_exact(self.material_offsets.len())
            .map_err(io::Error::other)?;
        for &offset in &self.material_offsets {
            materials.push(fps::DrawRecord::read_at(segment.data, offset)?);
        }
        Ok(materials)
    }
}

/// [`prepare`] without the draw headers: everything about one FPS that does not
/// depend on where its object stands or how it is posed.
///
/// The record walk, the budget arithmetic and the per-record decode are
/// `prepare`'s own, in `prepare`'s order — the draw header is still read at the
/// point `prepare` read it, so a malformed header fails here and not later, and
/// only its offset is retained.
pub fn unpack(
    segment: &Segment<'_>,
    position_divisor: f32,
    mut incoming: vif::Registers,
    limits: Limits,
) -> io::Result<Unpacked> {
    let records = fps::records(segment, limits.records)?;
    let draws = fps::draw_records(segment, limits.records)?;
    let bindings = fps::draw_bindings(segment.data, &records, &draws)?;
    let mut meshes = Vec::new();
    meshes
        .try_reserve_exact(records.len())
        .map_err(io::Error::other)?;
    let mut material_offsets = Vec::new();
    material_offsets
        .try_reserve_exact(records.len())
        .map_err(io::Error::other)?;
    let mut material_addresses = BTreeMap::new();
    let mut vertices = limits.vertices;
    let mut triangles = limits.triangles;
    for (record, binding) in records.iter().zip(bindings) {
        let material = if let Some(binding) = binding {
            let offset = match binding {
                fps::DrawBinding::Listed(index) => draws[index].offset,
                fps::DrawBinding::Inline { offset } => offset,
            };
            Some(match material_addresses.get(&offset) {
                Some(&index) => index,
                None => {
                    let index = material_offsets.len();
                    // Read and discard: `prepare` refuses a header it cannot
                    // read at exactly this point, and retaining the offset must
                    // not defer that refusal to a later tick.
                    fps::DrawRecord::read_at(segment.data, offset)?;
                    material_offsets.push(offset);
                    material_addresses.insert(offset, index);
                    index
                }
            })
        } else {
            None
        };
        let geometry = record.geometry_with_initial(
            segment.data,
            position_divisor,
            vertices,
            triangles,
            incoming.clone(),
        )?;
        vertices = vertices
            .checked_sub(geometry.positions.len())
            .ok_or_else(|| io::Error::other("model vertex budget exceeded"))?;
        triangles = triangles
            .checked_sub(geometry.triangles.len())
            .ok_or_else(|| io::Error::other("model triangle budget exceeded"))?;
        incoming = record.outgoing_vif_state(segment.data, incoming)?;
        meshes.push(UnpackedMesh { geometry, material });
    }
    Ok(Unpacked {
        meshes,
        material_offsets,
        outgoing: incoming,
        vertices: limits.vertices.saturating_sub(vertices),
        triangles: limits.triangles.saturating_sub(triangles),
    })
}

/// Whether two geometries hold the same record: the same source offset, the
/// same vertex and triangle counts, and the same streams present at the same
/// lengths. It is the guard on a pooled buffer's static streams.
fn same_shape(held: &fps::Geometry, source: &fps::Geometry) -> bool {
    fn agrees<T, U>(held: Option<&Vec<T>>, source: Option<&Vec<U>>) -> bool {
        match (held, source) {
            (Some(held), Some(source)) => held.len() == source.len(),
            (None, None) => true,
            _ => false,
        }
    }
    held.record_offset == source.record_offset
        && held.positions.len() == source.positions.len()
        && held.triangles.len() == source.triangles.len()
        && agrees(held.colours.as_ref(), source.colours.as_ref())
        && agrees(held.normals.as_ref(), source.normals.as_ref())
        && agrees(held.uvs.as_ref(), source.uvs.as_ref())
}

/// Overwrite `target` with `source`, keeping every allocation `target` already
/// has. The result is what [`clone_geometry`] would have produced.
fn refill_geometry(target: &mut fps::Geometry, source: &fps::Geometry) -> io::Result<()> {
    fn refill<T: Copy>(target: &mut Vec<T>, source: &[T]) -> io::Result<()> {
        target.clear();
        target.try_reserve(source.len()).map_err(io::Error::other)?;
        target.extend_from_slice(source);
        Ok(())
    }
    fn refill_option<T: Copy>(
        target: &mut Option<Vec<T>>,
        source: Option<&Vec<T>>,
    ) -> io::Result<()> {
        match source {
            Some(values) => refill(target.get_or_insert_with(Vec::new), values),
            None => {
                // An absent stream is absent, not an empty one: the difference
                // is what `record_colours` and the vertex writer read.
                *target = None;
                Ok(())
            }
        }
    }
    target.record_offset = source.record_offset;
    refill(&mut target.positions, &source.positions)?;
    refill(&mut target.triangles, &source.triangles)?;
    refill_option(&mut target.colours, source.colours.as_ref())?;
    refill_option(&mut target.normals, source.normals.as_ref())?;
    refill_option(&mut target.uvs, source.uvs.as_ref())?;
    Ok(())
}

/// `fps::Geometry` is not `Clone`, and a fallible copy is what this workspace
/// allocates with; every vector is reserved before it is filled.
fn clone_geometry(geometry: &fps::Geometry) -> io::Result<fps::Geometry> {
    fn copy<T: Copy>(values: &[T]) -> io::Result<Vec<T>> {
        let mut out = Vec::new();
        out.try_reserve_exact(values.len())
            .map_err(io::Error::other)?;
        out.extend_from_slice(values);
        Ok(out)
    }
    fn copy_option<T: Copy>(values: Option<&Vec<T>>) -> io::Result<Option<Vec<T>>> {
        match values {
            Some(values) => Ok(Some(copy(values)?)),
            None => Ok(None),
        }
    }
    Ok(fps::Geometry {
        record_offset: geometry.record_offset,
        positions: copy(&geometry.positions)?,
        triangles: copy(&geometry.triangles)?,
        colours: copy_option(geometry.colours.as_ref())?,
        normals: copy_option(geometry.normals.as_ref())?,
        uvs: copy_option(geometry.uvs.as_ref())?,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ModifierNode {
    pub node: usize,
    /// FSS record `+0x0F`; one of [`physique::MODIFIER_NODE_TYPES`].
    pub node_type: u8,
    /// The parent node, when the record names one inside the tree.
    pub mesh_node: Option<usize>,
    /// Package offset of this modifier's own segment.
    pub segment_offset: u32,
    /// Package offset of the parent's segment, which for a mesh parent is the
    /// `FPS` the modifier's record indices refer to.
    pub mesh_segment_offset: Option<u32>,
}

/// Every node in the tree whose type selects one of the four modifier readers.
/// Node types outside that set are left to the caller; this does not claim the
/// set is complete, only that these four have readers.
pub fn modifier_nodes(tree: &ssf::Tree<'_>) -> io::Result<Vec<ModifierNode>> {
    let mut result = Vec::new();
    for (index, node) in tree.nodes.iter().enumerate() {
        let node_type = node.node_type();
        if !physique::MODIFIER_NODE_TYPES.contains(&node_type) {
            continue;
        }
        let parent = node.parent()?;
        let mesh_node = usize::try_from(parent)
            .ok()
            .filter(|&parent| parent != index && parent < tree.nodes.len());
        let mesh_segment_offset = match mesh_node.and_then(|parent| tree.nodes.get(parent)) {
            Some(parent) => Some(parent.segment_offset()?),
            None => None,
        };
        result.try_reserve(1).map_err(io::Error::other)?;
        result.push(ModifierNode {
            node: index,
            node_type,
            mesh_node,
            segment_offset: node.segment_offset()?,
            mesh_segment_offset,
        });
    }
    Ok(result)
}

/// A decoded `IDOM` modifier. The variant is chosen by the FSS node type, never
/// by the segment contents: all four share the `IDOM` magic and nothing else.
#[derive(Debug)]
pub enum Modifier<'a> {
    Physique(physique::Header<'a>),
    Morph(physique::MorphTarget<'a>),
    Reflect(physique::ReflectModifier<'a>),
    Refract(physique::RefractModifier<'a>),
    Rgba(physique::RgbaModifier<'a>),
    Wave(physique::WaveModifier<'a>),
    NormalWave(physique::WaveModifier<'a>),
}
impl Modifier<'_> {
    pub fn node_type(&self) -> u8 {
        match self {
            Self::Physique(_) => physique::NODE_PHYSIQUE,
            Self::Morph(_) => physique::NODE_MORPH,
            Self::Reflect(_) => physique::NODE_REFLECT,
            Self::Refract(_) => physique::NODE_REFRACT,
            Self::Rgba(_) => physique::NODE_RGBA,
            Self::Wave(_) => physique::NODE_WAVE,
            Self::NormalWave(_) => physique::NODE_NORMAL_WAVE,
        }
    }
    /// A stable name for reports, so callers do not spell the numbers again.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Physique(_) => "physique",
            Self::Morph(_) => "morph",
            Self::Reflect(_) => "reflect",
            Self::Refract(_) => "refract",
            Self::Rgba(_) => "rgba",
            Self::Wave(_) => "wave",
            Self::NormalWave(_) => "normal_wave",
        }
    }
}

pub fn parse_modifier<'a>(
    node_type: u8,
    segment: &Segment<'a>,
    limits: physique::ModifierLimits,
) -> io::Result<Modifier<'a>> {
    match node_type {
        physique::NODE_PHYSIQUE => Ok(Modifier::Physique(physique::parse_header(
            segment,
            limits.bones,
            limits.blocks,
        )?)),
        physique::NODE_MORPH => Ok(Modifier::Morph(physique::parse_morph(segment, limits)?)),
        physique::NODE_REFLECT => Ok(Modifier::Reflect(physique::parse_reflect(segment, limits)?)),
        physique::NODE_REFRACT => Ok(Modifier::Refract(physique::parse_refract(segment, limits)?)),
        physique::NODE_RGBA => Ok(Modifier::Rgba(physique::parse_rgba(segment, limits)?)),
        physique::NODE_WAVE => Ok(Modifier::Wave(physique::parse_wave(segment, limits)?)),
        physique::NODE_NORMAL_WAVE => {
            Ok(Modifier::NormalWave(physique::parse_wave(segment, limits)?))
        }
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "FSS node type has no modifier reader",
        )),
    }
}

/// A modifier resolved against the package chain.
#[derive(Debug)]
pub struct AttachedModifier<'a> {
    pub node: ModifierNode,
    /// Index into the segment slice the modifier was resolved against.
    pub segment: usize,
    /// Index of the parent's segment, when the parent names one that exists.
    pub mesh_segment: Option<usize>,
    pub modifier: Modifier<'a>,
}

/// Decode every modifier the tree attaches, strictly: a modifier node that does
/// not resolve to an `IDOM` segment, or whose segment does not decode, fails the
/// call. Callers that must survive one bad segment should walk
/// [`modifier_nodes`] and [`parse_modifier`] themselves.
pub fn modifiers<'a>(
    tree: &ssf::Tree<'_>,
    segments: &[Segment<'a>],
    limits: physique::ModifierLimits,
) -> io::Result<Vec<AttachedModifier<'a>>> {
    let nodes = modifier_nodes(tree)?;
    let mut result = Vec::new();
    result
        .try_reserve_exact(nodes.len())
        .map_err(io::Error::other)?;
    for node in nodes {
        let at = usize::try_from(node.segment_offset).map_err(io::Error::other)?;
        let index = segments
            .iter()
            .position(|segment| segment.offset == at)
            .ok_or_else(|| io::Error::other("modifier attachment not found"))?;
        let segment = segments
            .get(index)
            .ok_or_else(|| io::Error::other("modifier segment index out of range"))?;
        let mesh_segment = node
            .mesh_segment_offset
            .and_then(|offset| usize::try_from(offset).ok())
            .and_then(|offset| segments.iter().position(|segment| segment.offset == offset));
        result.push(AttachedModifier {
            node,
            segment: index,
            mesh_segment,
            modifier: parse_modifier(node.node_type, segment, limits)?,
        });
    }
    Ok(result)
}
