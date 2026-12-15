use crate::{
    blend::{self, BlendMode, RecordState, UnnamedAlphaPolicy},
    bucket,
    paint::{BoundingSphere, DrawItem, PaintList, SpherePolicy, TextureBinding, UvSource},
    pose::{NodePose, ScenePose},
};
use lycoris_formats::{chain::Segment, fps, model, physique, ssf, texture};
use std::io;

fn invalid(message: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

pub const FORCED_TRANSPARENT: u32 = 0x1000;

pub const RENDER_VISIBILITY_GATE: u32 = 0x0008;

pub const SHADOW_BRANCH: u32 = 0x4080;

pub const LIGHT_ENABLE: usize = 0x4e;

/// FPS byte that makes a mesh clip, rather than drop, triangles leaving the
/// clip volume near the camera.
pub const SCISSORING: usize = 0x4f;

pub const BOUNDING_RADIUS: usize = 0x28;

/// The second-pass shaders this build draws. A record's second-pass shader is
/// the first selector of its add-shader chain with a second-pass entry
/// ([`crate::uv_shift::record_second_pass_shader`]); 2, 4, 6 and 8 are
/// first-pass skinning and decompress shaders. Any other second-pass shader
/// is reported, and its record is drawn once.
///
/// The second pass reuses pass A's texture coordinates bit for bit.
pub const SECOND_PASS_REUSE_UV: i64 = 16;
/// The second pass copies a second stored UV block over pass A's.
pub const SECOND_PASS_SECOND_UV: i64 = 18;
/// The sphere map with one direction for the whole record: from the object's
/// origin to the eye.
pub const SECOND_PASS_SPHERE_OBJECT_EYE: i64 = 22;
/// The sphere map with the direction from each vertex to the eye.
pub const SECOND_PASS_SPHERE: i64 = 28;

/// One thing the build could not answer, reported rather than guessed.
#[derive(Debug, Clone)]
pub struct Diagnostic {
    pub node_index: Option<u32>,
    pub record_index: Option<u32>,
    pub message: String,
}

/// Switches that change which records exist. Their values decide the record
/// set, so a comparison must state them.
#[derive(Debug, Clone, Copy)]
pub struct BuildOptions {
    /// The object array's creation order for this model.
    pub model_index: u32,

    pub include_shadow: bool,
    /// Keep meshes whose every record is blended. A viewer convenience with no
    /// engine counterpart; it defaults to on.
    pub include_effects: bool,

    pub specified_camera: Option<bool>,
    /// Attaching also sets the renderer's bucket bit 0 for marked objects.
    /// Clones inherit the specified camera but are created with that bucket
    /// bit clear.
    pub specified_camera_sets_bucket: bool,

    pub runtime_bucket: Option<u8>,

    pub extend_transparent: bool,
    pub sphere: SpherePolicy,
    pub unnamed_alpha: UnnamedAlphaPolicy,
    pub limits: model::Limits,
    pub modifier_limits: physique::ModifierLimits,
    /// Bound on the local texture entries one FPS may declare.
    pub texture_entries: usize,
}

impl Default for BuildOptions {
    fn default() -> Self {
        Self {
            model_index: 0,
            include_shadow: false,
            include_effects: true,
            specified_camera: None,
            specified_camera_sets_bucket: true,
            runtime_bucket: None,
            extend_transparent: false,
            sphere: SpherePolicy::default(),
            unnamed_alpha: UnnamedAlphaPolicy::default(),
            limits: model::Limits {
                records: 65536,
                vertices: 4 * 1024 * 1024,
                triangles: 4 * 1024 * 1024,
            },
            modifier_limits: physique::ModifierLimits::default(),
            texture_entries: 65536,
        }
    }
}

/// The prepared scene: an item list in build order plus what could not be
/// answered.
#[derive(Debug, Default)]
pub struct ScenePreparation {
    pub list: PaintList,
    /// Nodes this build hid, by node index and stored name — the *effective*
    /// visibility, which is the file's stored one unless a pose replaced it.
    pub hidden_at_spawn: Vec<(u32, Option<String>)>,
    /// Nodes whose stored visibility hides them and whose posed visibility does
    /// not: the animation raising a node the file spawns hidden. Always empty
    /// for a build with no pose.
    pub raised_by_pose: Vec<(u32, Option<String>)>,
    pub diagnostics: Vec<Diagnostic>,
}

/// Build the paint list for every FSS tree in one package, in chain order.
///
/// Exactly the concatenation of [`build_tree`] over the package's `FSS\0`
/// segments under the same options — both route every tree through
/// [`append_tree`], so neither can drift from the other.
pub fn build_package(
    package: &[u8],
    segments: &[Segment<'_>],
    options: &BuildOptions,
) -> io::Result<ScenePreparation> {
    build_package_posed(package, segments, options, &ScenePose::stored())
}

/// [`build_package`] with one sampled animation frame applied first.
///
/// The pose is resolved against **one** tree — the `FSS\0` segment
/// [`ScenePose::sample`] was given — and [`ScenePose::applies_to`] refuses it
/// for any other, so a package carrying several trees poses only the one the
/// caller named and builds the rest from their stored state. A model package
/// carries exactly one tree; a map's slot-3 chain carries many, and each is a
/// separate placement with its own animation.
pub fn build_package_posed(
    package: &[u8],
    segments: &[Segment<'_>],
    options: &BuildOptions,
    pose: &ScenePose,
) -> io::Result<ScenePreparation> {
    let mut scene = ScenePreparation::default();
    for tree_segment in segments.iter().filter(|s| s.magic == *b"FSS\0") {
        append_tree(package, segments, tree_segment, options, pose, &mut scene)?;
    }
    Ok(scene)
}

pub fn build_tree(
    package: &[u8],
    segments: &[Segment<'_>],
    tree_segment: usize,
    options: &BuildOptions,
) -> io::Result<ScenePreparation> {
    build_tree_posed(
        package,
        segments,
        tree_segment,
        options,
        &ScenePose::stored(),
    )
}

/// [`build_tree`] with one sampled animation frame applied first.
pub fn build_tree_posed(
    package: &[u8],
    segments: &[Segment<'_>],
    tree_segment: usize,
    options: &BuildOptions,
    pose: &ScenePose,
) -> io::Result<ScenePreparation> {
    let segment = segments
        .get(tree_segment)
        .ok_or_else(|| invalid("FSS tree segment index out of range"))?;
    if segment.magic != *b"FSS\0" {
        return Err(invalid("addressed package segment is not an FSS tree"));
    }
    let mut scene = ScenePreparation::default();
    append_tree(package, segments, segment, options, pose, &mut scene)?;
    Ok(scene)
}

/// One tree's nodes, appended in tree order. The single body
/// [`build_package`] and [`build_tree`] share.
fn append_tree(
    package: &[u8],
    segments: &[Segment<'_>],
    tree_segment: &Segment<'_>,
    options: &BuildOptions,
    pose: &ScenePose,
    scene: &mut ScenePreparation,
) -> io::Result<()> {
    let tree = ssf::parse(tree_segment, 65536, 65536)?;
    let rgba = rgba_modifiers(&tree, segments, options, &mut scene.diagnostics)?;
    // A pose resolved against a different tree of the same package is not
    // silently applied to this one; it is simply not this tree's pose.
    let stored = ScenePose::stored();
    let pose = if pose.applies_to(tree_segment.offset) {
        pose
    } else {
        &stored
    };
    // The renderer's run refreshes hidden from the inherited value every
    // frame, after animation may have raised a child locally.
    let visibility = pose.inherited_visibilities(&tree)?;
    for (index, visibility) in visibility.into_iter().enumerate() {
        append_node(
            package, segments, &tree, index, &rgba, options, pose, visibility, scene,
        )?;
    }
    Ok(())
}

fn rgba_modifiers(
    tree: &ssf::Tree<'_>,
    segments: &[Segment<'_>],
    options: &BuildOptions,
    diagnostics: &mut Vec<Diagnostic>,
) -> io::Result<Vec<(usize, RgbaTint)>> {
    let mut output = Vec::new();
    for node in model::modifier_nodes(tree)? {
        if node.node_type != physique::NODE_RGBA {
            continue;
        }
        let Some(mesh_offset) = node.mesh_segment_offset else {
            continue;
        };
        let (Some(segment), Some(mesh)) = (
            segments
                .iter()
                .position(|s| u32::try_from(s.offset).is_ok_and(|o| o == node.segment_offset)),
            segments
                .iter()
                .position(|s| u32::try_from(s.offset).is_ok_and(|o| o == mesh_offset)),
        ) else {
            diagnostics.push(Diagnostic {
                node_index: u32::try_from(node.node).ok(),
                record_index: None,
                message: "RGBA modifier segment not found".into(),
            });
            continue;
        };
        let Some(owner) = node.mesh_node else {
            continue;
        };
        match physique::parse_rgba(&segments[segment], options.modifier_limits) {
            Ok(modifier) => output.push((
                mesh,
                RgbaTint {
                    owner,
                    initial: modifier.initial,
                    selection: modifier.selection,
                },
            )),
            Err(error) => diagnostics.push(Diagnostic {
                node_index: u32::try_from(node.node).ok(),
                record_index: None,
                message: format!("RGBA modifier not decoded: {error}"),
            }),
        }
    }
    Ok(output)
}

#[derive(Debug)]
struct RgbaTint {
    /// The mesh node owning the modifier. Controller creation binds RGBA
    /// channels only on that object, so an attachment instance drawing the same
    /// FPS reads the owner's lanes, never its own.
    owner: usize,
    initial: [f32; 4],
    selection: physique::RecordSelection,
}

/// Append one SSF node's records, when the node draws.
#[allow(clippy::too_many_arguments)]
fn append_node(
    package: &[u8],
    segments: &[Segment<'_>],
    tree: &ssf::Tree<'_>,
    index: usize,
    rgba: &[(usize, RgbaTint)],
    options: &BuildOptions,
    pose: &ScenePose,
    visibility: f32,
    scene: &mut ScenePreparation,
) -> io::Result<()> {
    let node = tree
        .nodes
        .get(index)
        .ok_or_else(|| invalid("FSS node index out of range"))?;
    let posed = pose.node(index);
    let node_index = u32::try_from(index).map_err(io::Error::other)?;
    if !node.is_mesh() {
        return Ok(());
    }
    // A non-zero node +0x18 skips attaching the cursor in this node's +0x08,
    // but it does not suppress the object. It is another instance of the
    // referenced node's renderer. Keep all object-owned policy below on
    // `node`; only FPS-backed material/geometry state comes from `source`.
    let source_index = tree.spf_attachment_source(index)?;
    let source = tree
        .nodes
        .get(source_index)
        .ok_or_else(|| invalid("FSS SPF source node out of range"))?;
    let name = node_name(tree, node, index);
    let multipass = node.multipass_membership()?;
    let render_flags = node_render_flags(node)?;
    let shadow = render_flags & SHADOW_BRANCH != 0;
    if !options.include_shadow && shadow {
        return Ok(());
    }
    let Some(mesh_index) = source.referenced_segment(segments)? else {
        scene.diagnostics.push(Diagnostic {
            node_index: Some(node_index),
            record_index: None,
            message: "mesh node names no package segment".into(),
        });
        return Ok(());
    };
    let segment = &segments[mesh_index];
    if segment.magic != *b"FPS\0" {
        scene.diagnostics.push(Diagnostic {
            node_index: Some(node_index),
            record_index: None,
            message: "mesh node attachment is not FPS".into(),
        });
        return Ok(());
    }

    if render_flags & RENDER_VISIBILITY_GATE != 0 || posed.visibility_gate_enabled {
        let stored = node.floats::<1>(0x20)?[0];
        if visibility < crate::pose::VISIBILITY_THRESHOLD {
            scene.hidden_at_spawn.push((node_index, name));
            return Ok(());
        }
        if stored < crate::pose::VISIBILITY_THRESHOLD {
            scene
                .raised_by_pose
                .try_reserve(1)
                .map_err(io::Error::other)?;
            scene.raised_by_pose.push((node_index, name.clone()));
        }
    } else if posed.hidden_6c_40 {
        // Ungated: the handler visibility setter's bit 0x40 holds until
        // another such call, whatever the visibility does meanwhile.
        scene.hidden_at_spawn.push((node_index, name));
        return Ok(());
    }

    let records = fps::records(segment, options.limits.records)?;
    let draws = fps::draw_records(segment, options.limits.records)?;
    let bindings = fps::draw_bindings(segment.data, &records, &draws)?;
    let prepared = model::prepare(
        segment,
        fps::POSITION_DIVISOR,
        fps::Record::polygon_vif_profile(),
        options.limits,
    )?;
    let states = blend::mesh_states(segment.data, &records, options.unnamed_alpha)?;
    // The record blend the draw-record binding publishes: the bound draw record's
    // ALPHA when the geometry record's own GIFtag sets PRIM.ABE, otherwise
    // opaque. It is what a record that inherits all its state falls back to.
    let bound_blends = bound_blends(segment.data, &records, &draws, &bindings, options)?;
    let shading_models = bound_shading_models(segment.data, &draws, &bindings)?;

    let entries = texture::entries(package, segment, options.texture_entries)?;
    let tint = rgba.iter().find(|(mesh, _)| *mesh == mesh_index);

    if !options.include_effects
        && !prepared.meshes.is_empty()
        && bound_blends.iter().all(|blend| *blend != BlendMode::Opaque)
    {
        return Ok(());
    }

    let screen_locked = match options.specified_camera {
        None => false,
        Some(true) => true,
        Some(false) => node_screen_locked(node)?,
    };

    let extend_transparent_mode = if options.extend_transparent || posed.extends_transparent() {
        blend::COLOUR_RATE_TRANSPARENT_MODE
    } else {
        0
    };
    let header = fps::transparency_header(segment).ok();
    // The internal polygon mode precedes any camera bucket override.
    let partitioned = header.is_some_and(|h| {
        h.kind_3c == 0
            && (h.field_04 != 0
                || h.flags_54 & 1 != 0
                || render_flags & FORCED_TRANSPARENT != 0
                || extend_transparent_mode != 0
                || options.runtime_bucket == Some(bucket::RUNTIME_LAYER))
    });
    let paint_bucket = match options.runtime_bucket {
        Some(value) => value,
        None => bucket::assign(bucket::BucketInputs {
            screen_locked: screen_locked && options.specified_camera_sets_bucket,
            fade_object_active: false,
            forced_transparent: render_flags & FORCED_TRANSPARENT != 0,
            runtime_layer: false,
            extend_transparent: extend_transparent_mode != 0,
            header,
        })?,
    };
    let light_enabled = segment
        .data
        .get(LIGHT_ENABLE)
        .is_some_and(|value| *value != 0);
    let scissoring = segment
        .data
        .get(SCISSORING)
        .is_some_and(|value| *value != 0);
    let sphere = node_sphere(segment, options.sphere);

    for (record_index, record) in records.iter().enumerate() {
        let mesh = prepared
            .meshes
            .get(record_index)
            .ok_or_else(|| invalid("prepared mesh missing for FPS record"))?;
        let state = states.get(record_index).copied().flatten();
        let colour_sum = colour_sum(mesh, record_index, tint.map(|(_, tint)| tint), &posed, pose)?;
        let mut blend = match state {
            Some(state) => state.blend,
            None => bound_blends
                .get(record_index)
                .copied()
                .unwrap_or(BlendMode::Opaque),
        };

        let record_blends_already = state.is_some_and(|state| state.prim.blending());
        if let Some(forced) =
            blend::transparent_override(extend_transparent_mode, record_blends_already)?
        {
            blend = forced;
        }
        // An inheriting record's TME, two-sidedness and ZMSK are equally
        // unknown. The reference reads them as textured, two-sided and
        // "unset"; those are its defaults, not engine readings.
        let textured = state.is_none_or(|state| state.textured);
        let index = u32::try_from(record_index).map_err(io::Error::other)?;
        let material = mesh.material.and_then(|slot| prepared.materials.get(slot));
        let texture = textured
            .then(|| slot_a_binding(material, &entries))
            .flatten();
        if textured && texture.is_none() {
            scene.diagnostics.push(Diagnostic {
                node_index: Some(node_index),
                record_index: Some(index),
                message: "textured record has no bound draw record".into(),
            });
        }
        let triangles = u32::try_from(mesh.geometry.triangles.len()).map_err(io::Error::other)?;
        scene.list.items.try_reserve(1).map_err(io::Error::other)?;
        scene.list.items.push(DrawItem {
            name: name.as_ref().map(|name| format!("{name}#{record_index}")),
            model_index: options.model_index,
            node_index,
            record_index: index,
            render_pass: multipass.direct_pass,
            clone_passes: multipass.clone_passes,
            bucket: paint_bucket,
            blend,
            texture,
            triangles,
            inherits_state: state.is_none(),
            textured,
            two_sided: state.is_none_or(|state| state.two_sided),
            zmsk: state.map(|state| state.zmsk),

            lit: light_enabled
                && shading_models
                    .get(record_index)
                    .is_some_and(|model| *model != 0),
            scissoring,
            second_pass: false,
            uv_source: UvSource::Stored,
            shadow,
            screen_locked,
            colour_sum,
            sphere,
            forced_sort_depth: None,
            transparent_tail: partitioned
                && (extend_transparent_mode != 0
                    || material.is_some_and(|m| m.raw[0x66] & 0x20 != 0)),
        });
        append_second_pass(
            segment,
            record,
            record_index,
            mesh,
            material,
            &entries,
            state,
            &name,
            options,
            extend_transparent_mode,
            scene,
        )?;
    }
    Ok(())
}

/// The record's second rasterisation, when its own header asks for one and its
/// second-pass shader is one this build draws.
#[allow(clippy::too_many_arguments)]
fn append_second_pass(
    segment: &Segment<'_>,
    record: &fps::Record,
    record_index: usize,
    mesh: &model::Mesh,
    material: Option<&fps::DrawRecord<'_>>,
    entries: &[texture::Entry<'_>],
    state: Option<RecordState>,
    name: &Option<String>,
    options: &BuildOptions,
    extend_transparent_mode: u8,
    scene: &mut ScenePreparation,
) -> io::Result<()> {
    // Both halves are required. The draw record's `+0x84` says the state
    // exists; the geometry header's bit 3 says this record goes through the
    // multi-texture polygonizer. Requiring both keeps a record that merely
    // inherits a second-slot draw record from acquiring a pass it is never
    // given.
    if record.flags & blend::offsets::GEOMETRY_SECOND_PASS == 0 {
        return Ok(());
    }
    let Some(material) = material else {
        return Ok(());
    };
    let slot_b_zmsk = state.is_some_and(|state| state.slot_b_zmsk);
    let Some(slot_b) = blend::slot_b_state(material, slot_b_zmsk, options.unnamed_alpha)? else {
        return Ok(());
    };
    let index = u32::try_from(record_index).map_err(io::Error::other)?;
    let Some((selector, parameter)) =
        crate::uv_shift::record_second_pass_shader(segment.data, record.offset)?
    else {
        return Ok(());
    };
    let node_index = scene
        .list
        .items
        .last()
        .ok_or_else(|| invalid("second pass without its own first pass"))?
        .node_index;
    let vertices = mesh.geometry.positions.len();
    let uv_source = match selector {
        SECOND_PASS_REUSE_UV => Some(UvSource::Stored),
        SECOND_PASS_SECOND_UV => {
            let block = crate::uv_shift::record_second_uv_block(
                segment.data,
                record.offset,
                parameter,
                vertices,
            )?;
            block.map(|block| UvSource::Block(block.into()))
        }
        // The paint plan retains the pass, while the GPU vertex stage receives
        // the current camera eye and the posed world position/normal. Keeping
        // camera data out of this pose-independent list means an orbit changes
        // the generated coordinates without rebuilding the package.
        SECOND_PASS_SPHERE => Some(UvSource::SphereVertexEye),
        SECOND_PASS_SPHERE_OBJECT_EYE => Some(UvSource::SphereObjectEye),
        other => {
            scene.diagnostics.push(Diagnostic {
                node_index: Some(node_index),
                record_index: Some(index),
                message: format!("unimplemented second-pass shader {other}"),
            });
            return Ok(());
        }
    };
    let Some(uv_source) = uv_source else {
        scene.diagnostics.push(Diagnostic {
            node_index: Some(node_index),
            record_index: Some(index),
            message: format!(
                "second-pass shader {selector} names no complete UV block at VU quad {parameter}"
            ),
        });
        return Ok(());
    };
    // The sphere map reflects about each vertex's normal; a record that
    // carries none is drawn once.
    if uv_source.sphere_map()
        && mesh
            .geometry
            .normals
            .as_ref()
            .is_none_or(|normals| normals.len() != vertices)
    {
        scene.diagnostics.push(Diagnostic {
            node_index: Some(node_index),
            record_index: Some(index),
            message: format!("second-pass shader {selector} has no normal per vertex"),
        });
        return Ok(());
    }
    let base = scene
        .list
        .items
        .last()
        .ok_or_else(|| invalid("second pass without its own first pass"))?;
    let mut item = base.clone();
    item.name = name.as_ref().map(|name| format!("{name}#{record_index}b"));

    item.blend = match blend::transparent_override(
        extend_transparent_mode,
        slot_b.prim.unwrap_or(blend::PRE_ABSENT_DEFAULT).blending(),
    )? {
        Some(forced) => forced,
        None => slot_b.blend,
    };
    item.textured = slot_b.textured;
    item.texture = slot_b
        .textured
        .then(|| local_binding(slot_b.texture, entries));
    item.zmsk = Some(slot_b.zmsk);
    // `lit` stays pass A's: the second kick re-sends pass A's RGBAQ bit for
    // bit, so slot B's ALPHA FIX lane (always 0) selects no kernel.
    // `scissoring` too: the second pass reruns the same clipping loop.
    item.second_pass = true;
    item.uv_source = uv_source;
    // Slot B's state is programmed for this draw and superseded by the next
    // record's own slot A, so it never inherits and is never inherited from.
    item.inherits_state = false;
    scene.list.items.try_reserve(1).map_err(io::Error::other)?;
    scene.list.items.push(item);
    Ok(())
}

fn slot_a_binding(
    material: Option<&fps::DrawRecord<'_>>,
    entries: &[texture::Entry<'_>],
) -> Option<TextureBinding> {
    material.map(|record| local_binding(record.texture, entries))
}

fn local_binding(reference: [u32; 2], entries: &[texture::Entry<'_>]) -> TextureBinding {
    let local_entry = texture::by_id(entries, reference[0])
        .ok()
        .and_then(|entry| {
            entries.iter().position(|candidate| {
                candidate.package_offset == entry.package_offset && candidate.id == entry.id
            })
        });
    TextureBinding {
        reference,
        local_entry,
    }
}

/// VU q8.y from the active draw header, kept across geometry records that
/// do not upload a new state block. Before the first binding the external
/// state is unresolved and the conservative colour-rate selector is zero.
fn bound_shading_models(
    data: &[u8],
    draws: &[fps::DrawRecord<'_>],
    bindings: &[Option<fps::DrawBinding>],
) -> io::Result<Vec<u32>> {
    let mut output = Vec::new();
    output
        .try_reserve_exact(bindings.len())
        .map_err(io::Error::other)?;
    for binding in bindings {
        let model = match binding {
            Some(fps::DrawBinding::Listed(index)) => {
                let draw = draws
                    .get(*index)
                    .ok_or_else(|| invalid("listed draw index out of range"))?;
                read_u32(draw.raw, 0, 0x24)
                    .ok_or_else(|| invalid("draw record shorter than its ALPHA"))?
            }
            Some(fps::DrawBinding::Inline { offset }) => {
                let draw = fps::DrawRecord::read_at(data, *offset)?;
                read_u32(draw.raw, 0, 0x24)
                    .ok_or_else(|| invalid("draw record shorter than its ALPHA"))?
            }
            None => 0,
        };
        output.push(model);
    }
    Ok(output)
}

/// The draw-record binding's per-record blend: the bound draw record's ALPHA when
/// the geometry record's own GIFtag sets PRIM.ABE, otherwise opaque, carried
/// across records that bind nothing.
fn bound_blends(
    data: &[u8],
    records: &[fps::Record],
    draws: &[fps::DrawRecord<'_>],
    bindings: &[Option<fps::DrawBinding>],
    options: &BuildOptions,
) -> io::Result<Vec<BlendMode>> {
    let mut output = Vec::new();
    output
        .try_reserve_exact(records.len())
        .map_err(io::Error::other)?;
    let mut current = BlendMode::Opaque;
    for (record, binding) in records.iter().zip(bindings) {
        if let Some(binding) = binding
            && record.flags & blend::offsets::GEOMETRY_STATE_BLOCK != 0
        {
            let raw = match binding {
                fps::DrawBinding::Listed(index) => {
                    draws
                        .get(*index)
                        .ok_or_else(|| invalid("listed draw index out of range"))?
                        .raw
                }
                fps::DrawBinding::Inline { offset } => fps::DrawRecord::read_at(data, *offset)?.raw,
            };
            let alpha = read_u64(raw, 0, 0x20)
                .ok_or_else(|| invalid("draw record shorter than its ALPHA"))?;
            let alpha = blend::GsAlpha::from_raw(alpha as u32);
            current = if record_abe(data, record.offset) {
                match options.unnamed_alpha {
                    UnnamedAlphaPolicy::TreatAsAlpha => BlendMode::classify(alpha),
                }
            } else {
                BlendMode::Opaque
            };
        }
        output.push(current);
    }
    Ok(output)
}

/// PRIM.ABE from a geometry record's own GIFtag.
fn record_abe(data: &[u8], record_offset: usize) -> bool {
    read_u64(data, record_offset, blend::offsets::RECORD_GIFTAG)
        .and_then(blend::Prim::from_giftag)
        .is_some_and(|prim| prim.blending())
}

fn colour_sum(
    mesh: &model::Mesh,
    record_index: usize,
    tint: Option<&RgbaTint>,
    posed: &NodePose,
    pose: &ScenePose,
) -> io::Result<f64> {
    let owner = tint.map(|tint| pose.node(tint.owner));
    let vertices = mesh.geometry.positions.len();
    let covered = match tint {
        Some(tint) => record_index < tint.selection.count && tint.selection.covers(record_index)?,
        None => false,
    };
    let colours = mesh
        .geometry
        .colours
        .as_ref()
        .filter(|values| values.len() == vertices);
    let rate = posed.effective_colour_rate();
    let rated = posed.colour_rate_written;
    let mut total = 0.0f64;
    for vertex in 0..vertices {
        let mut bytes = match colours {
            Some(values) => {
                let value = values
                    .get(vertex)
                    .ok_or_else(|| invalid("vertex colour index out of range"))?;
                [
                    f32::from(value[0]),
                    f32::from(value[1]),
                    f32::from(value[2]),
                    f32::from(value[3]),
                ]
            }
            None => [128.0; 4],
        };
        if let (Some(tint), Some(owner)) = (tint.filter(|_| covered), owner.as_ref()) {
            let scales = owner.rgba_scale(tint.initial);
            for (channel, value) in bytes.iter_mut().enumerate() {
                let scale = scales[channel];
                *value = (*value * scale).clamp(0.0, 255.0).trunc();
            }
        }
        if rated {
            for (channel, value) in bytes.iter_mut().enumerate() {
                *value = (*value * rate[channel]).min(255.0);
            }
        }
        for value in bytes {
            total += f64::from(value) / 128.0;
        }
    }
    Ok(total)
}

fn node_sphere(segment: &Segment<'_>, policy: SpherePolicy) -> Option<BoundingSphere> {
    match policy {
        SpherePolicy::AuthoredFpsSphere => {
            let center = fps::bounding_center(segment).ok()?;
            let radius = read_u32(segment.data, 0, BOUNDING_RADIUS).map(f32::from_bits)?;
            Some(BoundingSphere { center, radius })
        }
    }
}

/// The node's stored name, decoded far enough to be printable.
///
/// Names are Shift-JIS. The single-byte half-width katakana range is decoded
/// because shipped map names use it (`ｵﾌﾞｼﾞｪ07` and friends); a double-byte
/// lead makes the name `None` rather than inviting a guessed transcoding.
fn node_name(tree: &ssf::Tree<'_>, node: &ssf::Node<'_>, index: usize) -> Option<String> {
    let raw = node.name?;
    if tree.flags & 1 == 0 {
        return None;
    }
    let bytes: &[u8] = match raw.iter().position(|byte| *byte == 0) {
        Some(end) => raw.get(..end)?,
        None => raw,
    };
    if bytes.is_empty() {
        return Some(format!("node_{index}"));
    }
    let mut text = String::new();
    for byte in bytes {
        match byte {
            0x00..=0x7f => text.push(char::from(*byte)),
            0xa1..=0xdf => text.push(char::from_u32(0xff61 + u32::from(*byte - 0xa1))?),
            _ => return None,
        }
    }
    Some(text)
}

/// SSF node `+0x8C` == 1: this node is drawn through the engine's second
/// camera. Nodes whose record is too short to hold the field cannot have one.
fn node_screen_locked(node: &ssf::Node<'_>) -> io::Result<bool> {
    let name_offset = read_u16(node.data, 0, 2).ok_or_else(|| invalid("FSS node too short"))?;
    if name_offset < 0x90 {
        return Ok(false);
    }
    Ok(read_u32(node.data, 0, 0x8c) == Some(1))
}

fn node_render_flags(node: &ssf::Node<'_>) -> io::Result<u32> {
    read_u32(node.data, 0, 0x1c).ok_or_else(|| invalid("FSS node has no render flags"))
}

fn read_u16(data: &[u8], base: usize, offset: usize) -> Option<u16> {
    let at = base.checked_add(offset)?;
    let bytes = data.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn read_u32(data: &[u8], base: usize, offset: usize) -> Option<u32> {
    let at = base.checked_add(offset)?;
    let bytes = data.get(at..at.checked_add(4)?)?;
    let mut value = [0u8; 4];
    value.copy_from_slice(bytes);
    Some(u32::from_le_bytes(value))
}

fn read_u64(data: &[u8], base: usize, offset: usize) -> Option<u64> {
    let at = base.checked_add(offset)?;
    let bytes = data.get(at..at.checked_add(8)?)?;
    let mut value = [0u8; 8];
    value.copy_from_slice(bytes);
    Some(u64::from_le_bytes(value))
}
