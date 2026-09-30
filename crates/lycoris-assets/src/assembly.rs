//! Static standard FSS attachments; runtime modifier effects remain incomplete.
use crate::{
    skin,
    transform::{self, NodeMatrices, ScaleFlagMode},
};
use lycoris_formats::{chain::Segment, fps, model, physique, ssf};
use std::io;

/// Package-local authored attachment identity. Two nodes sharing an FPS remain
/// distinct instances; this is not a live scene-generation identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AttachmentSource {
    pub tree_segment: usize,
    pub node: usize,
}

pub struct Instance<'a> {
    pub attachment: Option<AttachmentSource>,
    pub segment_index: usize,
    pub shadow_flags: u32,
    /// Authored fields for a possible volume-shadow submission; class dispatch
    /// still depends on loader state and is not inferred from these fields.
    pub shadow_parameters: Option<lycoris_formats::ssf::VolumeShadowParameters>,
    pub prepared: model::Prepared<'a>,
}

/// Validated ordinary SPF attachment with a live scene identity. Caller binds
/// against the same package/tree used to load the scene, at its imported offset.
pub struct BoundRenderer<'a, 'data> {
    object: crate::terrain_scene::ObjectId,
    mesh: &'a Segment<'data>,
}

impl<'a, 'data> BoundRenderer<'a, 'data> {
    pub fn bind(
        instance: &Instance<'data>,
        segments: &'a [Segment<'data>],
        scene: &crate::terrain_scene::StaticTerrainScene,
        imported_offset: usize,
    ) -> io::Result<Self> {
        let invalid = || {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "renderer attachment source mismatch",
            )
        };
        let source = instance.attachment.ok_or_else(invalid)?;
        if instance.shadow_flags != 0 || instance.shadow_parameters.is_some() {
            return Err(invalid());
        }
        let bound = Self::bind_source(source, segments, scene, imported_offset)?;
        if !std::ptr::eq(
            bound.mesh,
            segments.get(instance.segment_index).ok_or_else(invalid)?,
        ) {
            return Err(invalid());
        }
        Ok(bound)
    }

    /// Bind authored FPS bounds without decoding render geometry. Same package/
    /// tree contract as bind; the source node selects the mesh, not the caller.
    pub fn bind_source(
        source: AttachmentSource,
        segments: &'a [Segment<'data>],
        scene: &crate::terrain_scene::StaticTerrainScene,
        imported_offset: usize,
    ) -> io::Result<Self> {
        let invalid = || {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "renderer attachment source mismatch",
            )
        };
        let tree = ssf::parse(
            segments.get(source.tree_segment).ok_or_else(invalid)?,
            65536,
            65536,
        )?;
        let node = tree.nodes.get(source.node).ok_or_else(invalid)?;
        if node.data.len() < 0x90
            || !matches!(node.category(), 0 | 2)
            || node.node_type() != 1
            || node.shadow_flags()? != 0
            || node.suppresses_spf_attach()?
        {
            return Err(invalid());
        }
        let index = imported_offset
            .checked_add(source.node)
            .ok_or_else(invalid)?;
        let object = scene.object_id(index)?;
        scene.light_mask(object)?;
        let mesh_index = node.referenced_segment(segments)?.ok_or_else(invalid)?;
        let mesh = segments.get(mesh_index).ok_or_else(invalid)?;
        fps::bounding_center(mesh)?;
        fps::shadow_probe_y_offset(mesh)?;
        Ok(Self { object, mesh })
    }

    /// Recompute from the owning scene's current matrix, checking generation.
    pub fn prepare_frustum(
        &self,
        scene: &crate::terrain_scene::StaticTerrainScene,
        camera: Option<&crate::camera::PreparedFrustumCamera>,
        fade_range: f32,
    ) -> io::Result<(
        crate::terrain_scene::ObjectId,
        crate::camera::ObjectFrustumPreparation,
    )> {
        use crate::landscape::TerrainScene;
        let result = crate::camera::prepare_object_frustum(
            scene.flags(self.object)?,
            camera,
            fade_range,
            |parent| scene.facing_world(self.object, parent),
            || {
                let sphere = self.cone_object(scene, 0x100)?;
                Ok((sphere.center, sphere.radius))
            },
        )?;
        Ok((self.object, result))
    }

    /// Recompute from the owning scene's current matrix, checking generation.
    pub fn cone_object(
        &self,
        scene: &crate::terrain_scene::StaticTerrainScene,
        runtime_type: u16,
    ) -> io::Result<crate::terrain_scene::SceneConeObject> {
        scene.cone_object_from_fps(self.object, runtime_type, self.mesh)
    }

    pub fn refresh_transparency(
        &self,
        scene: &mut crate::terrain_scene::StaticTerrainScene,
    ) -> io::Result<u8> {
        scene.refresh_renderer_transparency(self.object, || {
            fps::transparency_header(self.mesh).map(Some)
        })
    }
}

pub fn prepare<'a>(
    segments: &[Segment<'a>],
    root: NodeMatrices,
    mode: ScaleFlagMode,
    mut limits: model::Limits,
) -> io::Result<Vec<Instance<'a>>> {
    let mut result = Vec::new();
    for (tree_segment, fss) in segments
        .iter()
        .enumerate()
        .filter(|(_, segment)| segment.magic == *b"FSS\0")
    {
        let tree = ssf::parse(fss, 65536, 65536)?;
        let hierarchy = tree.hierarchy()?;
        let matrices = transform::evaluate_tree(&tree, root, mode, 65536)?;
        let worlds: Vec<_> = matrices
            .iter()
            .map(|value| value.map(|matrix| matrix.world))
            .collect();
        for (index, node) in tree.nodes.iter().enumerate() {
            if !matches!(node.category(), 0 | 2)
                || node.node_type() != 1
                || node.suppresses_spf_attach()?
            {
                continue;
            }
            let segment_index = node
                .referenced_segment(segments)?
                .ok_or_else(|| io::Error::other("FPS attachment not found"))?;
            let segment = &segments[segment_index];
            if segment.magic != *b"FPS\0" {
                return Err(io::Error::other("SPF attachment is not FPS"));
            }
            let world = worlds[index]
                .as_ref()
                .ok_or_else(|| io::Error::other("FPS world unresolved"))?;
            let mut prepared = model::prepare(
                segment,
                fps::POSITION_DIVISOR,
                fps::Record::polygon_vif_profile(),
                limits,
            )?;
            let mut modifier = None;
            for (child, candidate) in tree.nodes.iter().enumerate() {
                if hierarchy.parents[child] == Some(index) && candidate.node_type() == 0x40 {
                    if modifier.is_some() {
                        return Err(io::Error::new(
                            io::ErrorKind::Unsupported,
                            "multiple physique modifiers",
                        ));
                    }
                    modifier = Some(candidate);
                }
            }
            if let Some(modifier) = modifier {
                let target = modifier
                    .referenced_segment(segments)?
                    .ok_or_else(|| io::Error::other("physique attachment not found"))?;
                let header = physique::parse_header(&segments[target], 65536, 65536)?;
                let palette = skin::build_palette(&header, world, &worlds, 65536)?;
                let deformed = skin::deform_meshes(
                    &header,
                    &palette,
                    &prepared.meshes,
                    limits.vertices,
                    16 * 1024 * 1024,
                )?;
                for (mesh, deformed) in prepared.meshes.iter_mut().zip(deformed) {
                    mesh.geometry.positions = deformed.positions;
                    mesh.geometry.normals = deformed.normals;
                }
            }
            for mesh in &mut prepared.meshes {
                limits.vertices = limits
                    .vertices
                    .checked_sub(mesh.geometry.positions.len())
                    .ok_or_else(|| io::Error::other("assembly vertex budget"))?;
                limits.triangles = limits
                    .triangles
                    .checked_sub(mesh.geometry.triangles.len())
                    .ok_or_else(|| io::Error::other("assembly triangle budget"))?;
                for position in &mut mesh.geometry.positions {
                    *position = transform_vector(world, *position, true);
                }
                if let Some(normals) = &mut mesh.geometry.normals {
                    for normal in normals {
                        *normal = transform_vector(world, *normal, false);
                    }
                }
            }
            result.try_reserve(1).map_err(io::Error::other)?;
            result.push(Instance {
                attachment: Some(AttachmentSource {
                    tree_segment,
                    node: index,
                }),
                segment_index,
                shadow_flags: node.shadow_flags()?,
                shadow_parameters: node.volume_shadow_parameters()?,
                prepared,
            });
        }
    }
    // Packages without FSS expose standalone FPS geometry in its stored space.
    if !segments.iter().any(|segment| segment.magic == *b"FSS\0") {
        for (segment_index, segment) in segments
            .iter()
            .enumerate()
            .filter(|(_, s)| s.magic == *b"FPS\0")
        {
            let prepared = model::prepare(
                segment,
                fps::POSITION_DIVISOR,
                fps::Record::polygon_vif_profile(),
                limits,
            )?;
            for mesh in &prepared.meshes {
                limits.vertices = limits
                    .vertices
                    .checked_sub(mesh.geometry.positions.len())
                    .ok_or_else(|| io::Error::other("assembly vertex budget"))?;
                limits.triangles = limits
                    .triangles
                    .checked_sub(mesh.geometry.triangles.len())
                    .ok_or_else(|| io::Error::other("assembly triangle budget"))?;
            }
            result.try_reserve(1).map_err(io::Error::other)?;
            result.push(Instance {
                attachment: None,
                segment_index,
                shadow_flags: 0,
                shadow_parameters: None,
                prepared,
            });
        }
    }
    Ok(result)
}

fn transform_vector(matrix: &skin::MatrixRows, vector: [f32; 3], position: bool) -> [f32; 3] {
    std::array::from_fn(|row| {
        let mut value = matrix[row][0] * vector[0];
        value += matrix[row][1] * vector[1];
        value += matrix[row][2] * vector[2];
        if position {
            value += matrix[row][3];
        }
        value
    })
}
