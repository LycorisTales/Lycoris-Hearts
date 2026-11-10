//! Preparation-qualified RLF ownership for a native Fall query transaction.
use crate::{
    LANDSCAPE_EDGES, LANDSCAPE_GROUPS, LANDSCAPE_QUERY_TRIANGLES, LANDSCAPE_TRIANGLES,
    LandscapeCache, SourceAssets, field_landscape,
};
use lycoris_assets::landscape;
use lycoris_core::DiskIndex;
use lycoris_engine::{
    fall_control::NativeQuad,
    world::{
        MapResource,
        fall_ground::{
            self, BackgroundPayload, BackgroundWrite, GroundAdmission, GroundBinding, GroundFrame,
            GroundSourceIdentity, NativeHeight, PreparedGroundSource, VacantGroundSource,
        },
        field_landscape::{Group, Runtime},
    },
};
use lycoris_formats::rlf;
use std::{io, sync::Arc};

/// A missing archive installs no proof. Absent geometry is recorded only after
/// inspecting the exact archive's native attachment5 pointer/sentinel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PreparedMetadata {
    pub map: u32,
    pub disk: DiskIndex,
    pub archive_digest: [u8; 32],
    pub geometry_digest: Option<[u8; 32]>,
}

impl PreparedMetadata {
    pub(crate) fn prepare(
        archive: &lycoris_assets::map_archive::PreparedMapArchive,
        cache: Option<&LandscapeCache>,
    ) -> io::Result<Self> {
        let present = archive.attachments()[4].is_some();
        if present != cache.is_some() {
            return Err(gap(
                "prepared ground attachment5 disagrees with decoded geometry",
            ));
        }
        Ok(Self {
            map: archive.map,
            disk: archive.file.disk,
            archive_digest: hash_bytes(archive.bytes()),
            geometry_digest: cache.map(|cache| cache.geometry_digest),
        })
    }

    pub(crate) fn identity(self, resource: MapResource) -> io::Result<GroundSourceIdentity> {
        if resource.map != self.map || resource.disk.is_some_and(|disk| disk != self.disk) {
            return Err(gap(
                "Fall prepared archive disagrees with selected slot0 source",
            ));
        }
        Ok(GroundSourceIdentity {
            resource,
            archive_digest: self.archive_digest,
            geometry_digest: self.geometry_digest,
        })
    }
}

pub(crate) fn admission(
    assets: &SourceAssets,
    binding: GroundBinding,
) -> io::Result<GroundAdmission> {
    if !binding.enabled() {
        return Ok(GroundAdmission::Disabled);
    }
    let resource = binding
        .resource
        .ok_or_else(|| gap("Fall attached slot0 has no native source lineage"))?;
    let metadata = assets
        .map_ground
        .get(&resource.map)
        .ok_or_else(|| gap("Fall native ground archive metadata is unprepared"))?;
    let identity = metadata.identity(resource)?;
    match identity.geometry_digest {
        None => match assets.landscapes.get(&resource.map) {
            Some(None) => Ok(GroundAdmission::Absent),
            _ => Err(gap(
                "Fall verified-null landscape disagrees with prepared cache",
            )),
        },
        Some(geometry_digest) => match assets
            .landscapes
            .get(&resource.map)
            .and_then(Option::as_ref)
        {
            Some(cache) if cache.geometry_digest == geometry_digest && cache.field_prepared => {
                Ok(GroundAdmission::Enabled {
                    resource,
                    geometry_digest,
                })
            }
            Some(_) => Err(gap(
                "Fall geometry or attached scene binding is unprepared/mismatched",
            )),
            None => Err(gap("Fall enabled prepared geometry is unavailable")),
        },
    }
}

pub(crate) fn snapshot(
    assets: &SourceAssets,
    binding: GroundBinding,
    saved: Option<&Runtime>,
    frame: &GroundFrame,
) -> io::Result<Box<dyn PreparedGroundSource>> {
    let admitted = admission(assets, binding)?;
    if admitted == GroundAdmission::Disabled {
        return Ok(Box::new(VacantGroundSource::new(admitted, None)?));
    }
    let resource = binding
        .resource
        .ok_or_else(|| gap("Fall slot0 source lineage is unavailable"))?;
    let identity = assets.map_ground[&resource.map].identity(resource)?;
    if admitted == GroundAdmission::Absent {
        return Ok(Box::new(VacantGroundSource::new(admitted, Some(identity))?));
    }
    let cache = assets
        .landscapes
        .get(&resource.map)
        .and_then(Option::as_ref)
        .ok_or_else(|| gap("Fall enabled geometry is unavailable"))?;
    let mut binding = match &cache.field_binding {
        Some(Ok(binding)) => Some(binding.clone()),
        Some(Err(reason)) => return Err(gap(&format!("Fall native scene binding: {reason}"))),
        None => None,
    };
    let mut states = cache.authored.to_vec();
    if let Some(saved) = saved {
        saved.validate_bounds()?;
        if saved.ground_source != Some(identity) {
            return Err(gap(
                "Fall retained terrain has no matching prepared content identity",
            ));
        }
        if saved.resource != resource || saved.groups.len() != states.len() {
            return Err(gap(
                "Fall retained terrain resource/group identity differs from prepared source",
            ));
        }
        match &mut binding {
            Some(binding) => {
                binding.validate_runtime(saved)?;
                binding.restore_runtime(saved);
            }
            None if saved.binding => {
                return Err(gap("Fall retained attached terrain scene is unavailable"));
            }
            None => {}
        }
        for (state, group) in states.iter_mut().zip(&saved.groups) {
            state.flags = group.flags;
            state.origin = group.origin;
        }
    }
    Ok(Box::new(Source {
        identity,
        bytes: cache.bytes.clone(),
        states,
        binding,
        frame: frame.clone(),
    }))
}

struct Source {
    identity: GroundSourceIdentity,
    bytes: Arc<Vec<u8>>,
    states: Vec<landscape::GroupState>,
    binding: Option<field_landscape::Binding>,
    frame: GroundFrame,
}

impl Source {
    /// Evaluate source matrices against the retained frame into the private
    /// scene shadow, then apply each group's write at its actual query edge.
    fn refresh_targets(&mut self) -> io::Result<Vec<landscape::GroupState>> {
        let mut targets = self.states.clone();
        if let Some(binding) = &mut self.binding {
            binding.update_query_targets(
                &mut targets,
                self.frame.animation_frame,
                self.frame.day,
                &self.frame.objects,
                &self.frame.visibility,
                &self.frame.landscape_visibility,
            )?;
        } else {
            let landscape = rlf::parse(&self.bytes, LANDSCAPE_GROUPS, LANDSCAPE_TRIANGLES)?;
            for (group, state) in landscape.groups.iter().zip(&mut targets) {
                if let Some(op) = self
                    .frame
                    .landscape_visibility
                    .ops()
                    .iter()
                    .rev()
                    .find(|op| {
                        op.slot == 0 && op.kind == (state.flags & 7) as u8 && op.id == group.id
                    })
                {
                    state.flags = (state.flags & 0x7fff) | (u16::from(op.hidden) << 15);
                }
            }
        }
        Ok(targets)
    }
}

impl PreparedGroundSource for Source {
    fn admission(&self) -> GroundAdmission {
        GroundAdmission::Enabled {
            resource: self.identity.resource,
            geometry_digest: self.identity.geometry_digest.unwrap(),
        }
    }
    fn identity(&self) -> Option<GroundSourceIdentity> {
        Some(self.identity)
    }
    fn water_surface_height(&mut self, group: u8) -> io::Result<Option<f32>> {
        self.binding.as_mut().map_or(Ok(None), |binding| {
            binding.water_surface_height(
                group,
                self.frame.animation_frame,
                self.frame.day,
                &self.frame.objects,
            )
        })
    }
    fn battle_lines(&mut self) -> io::Result<Vec<lycoris_engine::combat::movement::LandscapeLine>> {
        use lycoris_engine::combat::movement::{LandscapeLine, MAX_BATTLE_LINES};
        use lycoris_formats::reader::Reader;
        let parsed = rlf::parse(&self.bytes, LANDSCAPE_GROUPS, LANDSCAPE_TRIANGLES)?;
        let count = parsed.groups.iter().try_fold(0usize, |sum, group| {
            sum.checked_add(group.edges.len() / 4)
                .filter(|count| *count <= MAX_BATTLE_LINES)
                .ok_or_else(|| gap("prepared battlefield line budget exceeded"))
        })?;
        let mut lines = Vec::new();
        lines.try_reserve_exact(count).map_err(io::Error::other)?;
        // CLandscapeLineIterator::Next 1B66A0..1B66F8: the 16-byte vertex
        // (all four words) `vadd.xyzw` the group offset, whose w is 0.
        let vertex = |index: u16| -> io::Result<[f32; 4]> {
            let reader = Reader::new(parsed.vertices);
            let start = usize::from(index) * 16;
            let mut point = [0.0; 4];
            for (lane, value) in point.iter_mut().enumerate() {
                *value = f32::from_bits(reader.u32(start + 4 * lane).map_err(io::Error::other)?);
            }
            if !point.into_iter().all(f32::is_finite) {
                return Err(gap("non-finite prepared battlefield vertex"));
            }
            Ok(point)
        };
        // USA1B6530..1B6778: first group0, then remaining groups, each edge in
        // source order. Iterator attribute points to that group's header.
        for (index, group) in parsed.groups.iter().enumerate() {
            let state = self
                .states
                .get(index)
                .ok_or_else(|| gap("battlefield group state is unavailable"))?;
            let (edges, tail) = group.edges.as_chunks::<4>();
            if !tail.is_empty() {
                return Err(gap("partial prepared battlefield edge"));
            }
            for edge in edges {
                let a = vertex(u16::from_le_bytes([edge[0], edge[1]]))?;
                let b = vertex(u16::from_le_bytes([edge[2], edge[3]]))?;
                // 1B66A8: the group origin is added with VU0 `vadd`.
                use lycoris_engine::vu0::add;
                let start = [add(a[0], state.origin[0]), add(a[2], state.origin[2])];
                let end = [add(b[0], state.origin[0]), add(b[2], state.origin[2])];
                // The offset's w lane is 0 (iterator +0x2C, 1B6638).
                let w = [add(a[3], 0.0), add(b[3], 0.0)];
                if !start.into_iter().chain(end).all(f32::is_finite) {
                    return Err(gap("non-finite prepared battlefield line"));
                }
                lines.push(LandscapeLine {
                    start,
                    end,
                    w,
                    attribute: Some(state.flags.to_le_bytes()),
                });
            }
        }
        Ok(lines)
    }
    fn height(&mut self, point: NativeQuad) -> io::Result<NativeHeight> {
        let targets = self.refresh_targets()?;
        let landscape = rlf::parse(&self.bytes, LANDSCAPE_GROUPS, LANDSCAPE_TRIANGLES)?;
        if self.states.len() != landscape.groups.len() || targets.len() != self.states.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "background group state count mismatch",
            ));
        }
        // CBackGround::GetHeight 273000 in EE words, so an exponent-255
        // coordinate gets the console's answer. Each group's refreshed state
        // is written at its own query edge (2B3908..2B3974).
        let states = &mut self.states;
        let (height, payload) =
            fall_ground::landscape_height(&landscape, point, LANDSCAPE_QUERY_TRIANGLES, |index| {
                states[index] = targets[index];
                Ok(Group {
                    flags: states[index].flags,
                    origin: states[index].origin,
                })
            })?;
        Ok(NativeHeight {
            height,
            cache_write: BackgroundWrite::Replace(payload),
            source: Some(self.identity),
        })
    }
    fn cross_line(
        &mut self,
        group: u8,
        from: NativeQuad,
        to: NativeQuad,
    ) -> io::Result<Option<lycoris_engine::movement::CrossSegment>> {
        // USA2B3430..2B3794 has no refresh call: GetCross's preceding
        // destination GetHeight already refreshed these retained group words.
        let landscape = rlf::parse(&self.bytes, LANDSCAPE_GROUPS, LANDSCAPE_TRIANGLES)?;
        let index = usize::from(group);
        let Some(record) = landscape.groups.get(index) else {
            return Ok(None);
        };
        let state = self
            .states
            .get(index)
            .ok_or_else(|| gap("Fall retained group index is unavailable"))?;
        // SearchCrossLine 2B3430 in EE words, like the height query.
        fall_ground::landscape_cross_line(
            record,
            landscape.vertices,
            Group {
                flags: state.flags,
                origin: state.origin,
            },
            from,
            to,
            LANDSCAPE_EDGES,
        )
    }
    fn runtime(&self) -> io::Result<Option<Runtime>> {
        let mut runtime = Runtime::new(self.identity.resource);
        runtime.ground_source = Some(self.identity);
        runtime.groups = self
            .states
            .iter()
            .map(|state| lycoris_engine::world::field_landscape::Group {
                flags: state.flags,
                origin: state.origin,
            })
            .collect();
        if let Some(binding) = &self.binding {
            binding.capture_runtime(&mut runtime);
        }
        runtime.validate_bounds()?;
        Ok(Some(runtime))
    }
}

pub(crate) fn payload(selection: &landscape::BackgroundSelection) -> BackgroundPayload {
    let mut words = [0; 12];
    words[0] = selection.normal_payload;
    words[1] = selection.event_payload;
    words[2] = selection.camera_payload;
    words[4] = selection.hit_flags;
    for (word, value) in words[8..].iter_mut().zip(selection.auxiliary_vertex) {
        *word = value.to_bits();
    }
    BackgroundPayload {
        words_1430_145f: words,
        rejected_14e0: u32::from(selection.hit_flags & 1 == 0),
    }
}

/// Collision uses the same complete payload, but keeps its existing ordinary
/// timing. A missing prepared answer leaves query memory undefined/preserved.
pub(crate) fn collision_height(
    assets: &mut SourceAssets,
    map: Option<u32>,
    point: [f32; 3],
) -> io::Result<Option<NativeHeight>> {
    let Some(map) = map else {
        return Ok(None);
    };
    let metadata = assets.map_ground.get(&map).copied();
    let Some(cache) = assets.landscapes.get_mut(&map).and_then(Option::as_mut) else {
        return Ok(None);
    };
    if !cache.field_prepared {
        return Ok(None);
    }
    let parsed = rlf::parse(&cache.bytes, LANDSCAPE_GROUPS, LANDSCAPE_TRIANGLES)?;
    let answer = landscape::query_background(
        Some(&parsed),
        &mut cache.states,
        landscape::BackgroundQuery {
            point,
            top_parent_y: None,
            enabled: true,
            max_triangles_per_group: LANDSCAPE_QUERY_TRIANGLES,
        },
        |_, _| Ok(()),
    )?;
    let selection = answer
        .cache_update
        .ok_or_else(|| gap("Collision enabled height omitted native selection"))?;
    let source = cache
        .runtime_owner
        .zip(metadata)
        .map(|(resource, metadata)| metadata.identity(resource))
        .transpose()?;
    let out = NativeHeight {
        height: answer.height,
        cache_write: BackgroundWrite::Replace(payload(&selection)),
        source,
    };
    assets.ground_hits += 1;
    Ok(Some(out))
}

fn gap(reason: &str) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, reason)
}

pub(crate) fn hash_bytes(bytes: &[u8]) -> [u8; 32] {
    let mut hash = lycoris_core::digest::Digest::new();
    hash.update(bytes);
    hash.finish()
}

#[cfg(test)]
#[path = "../tests/unit/fall_ground/tests.rs"]
mod tests;
