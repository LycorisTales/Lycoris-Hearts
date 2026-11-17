//! Recovered RLF landscape operations; no inferred terrain or miss fallback.
use std::io;

/// Scene adapter retains checked object identities across handler changes.
/// Implementations must reject stale IDs and satisfy matrix-ready semantics.
pub trait TerrainScene {
    type ObjectId: Copy;

    fn attach(
        &mut self,
        handler_index: usize,
        disabled: bool,
        visibility: f32,
    ) -> io::Result<Self::ObjectId>;
    fn flags(&self, object: Self::ObjectId) -> io::Result<u16>;
    fn world_position(&mut self, object: Self::ObjectId) -> io::Result<[f32; 3]>;
    /// Follow runtime parents regardless of visibility inheritance flags, then
    /// read the terminal object's local Y, not its world translation.
    fn top_parent_y(&self, _object: Self::ObjectId) -> io::Result<f32> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "terrain scene does not resolve object query context",
        ))
    }
}

/// Mutable terrain state is separate from borrowed immutable RLF bytes.
pub struct TerrainInstance<'a, 'data, Id> {
    landscape: &'a lycoris_formats::rlf::Landscape<'data>,
    states: Vec<GroupState>,
    attachments: Vec<Option<Id>>,
}

pub struct TerrainBindingState<Id> {
    states: Vec<GroupState>,
    attachments: Vec<Option<Id>>,
}

impl<Id> TerrainBindingState<Id> {
    pub fn retained_bytes(&self) -> usize {
        self.states.capacity() * std::mem::size_of::<GroupState>()
            + self.attachments.capacity() * std::mem::size_of::<Option<Id>>()
    }
}

impl<'a, 'data, Id: Copy> TerrainInstance<'a, 'data, Id> {
    pub fn into_binding(self) -> TerrainBindingState<Id> {
        TerrainBindingState {
            states: self.states,
            attachments: self.attachments,
        }
    }

    /// Restore detached state against its original immutable landscape. The
    /// caller keeps that source identity; checked object IDs still belong to
    /// the original scene and cannot be transferred to a replacement scene.
    pub fn from_binding(
        landscape: &'a lycoris_formats::rlf::Landscape<'data>,
        binding: TerrainBindingState<Id>,
    ) -> io::Result<Self> {
        if binding.states.len() != landscape.groups.len()
            || binding.attachments.len() != landscape.groups.len()
        {
            return Err(io::Error::other(
                "detached terrain binding group count mismatch",
            ));
        }
        Ok(Self {
            landscape,
            states: binding.states,
            attachments: binding.attachments,
        })
    }

    /// Restore the per-plan query starting state without rebinding objects.
    pub fn reset_groups(&mut self, groups: &[GroupState]) -> io::Result<()> {
        if groups.len() != self.states.len() {
            return Err(io::Error::other("terrain reset group count mismatch"));
        }
        self.states.copy_from_slice(groups);
        Ok(())
    }

    pub fn new(landscape: &'a lycoris_formats::rlf::Landscape<'data>) -> io::Result<Self> {
        if landscape.groups.len() > 255 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "terrain group limit exceeded",
            ));
        }
        let mut states = Vec::new();
        states
            .try_reserve_exact(landscape.groups.len())
            .map_err(io::Error::other)?;
        let mut attachments = Vec::new();
        attachments
            .try_reserve_exact(landscape.groups.len())
            .map_err(io::Error::other)?;
        for group in &landscape.groups {
            states.push(GroupState::from_authored(group)?);
            attachments.push(None);
        }
        Ok(Self {
            landscape,
            states,
            attachments,
        })
    }

    pub fn bind(
        &mut self,
        handler: Option<&[SceneObjectName<'_>]>,
        max_objects: usize,
        scene: &mut impl TerrainScene<ObjectId = Id>,
    ) -> io::Result<()> {
        for (index, group) in self.landscape.groups.iter().enumerate() {
            match attachment_update(self.states[index].flags, group.id, handler, max_objects)? {
                AttachmentUpdate::Clear => self.attachments[index] = None,
                AttachmentUpdate::Preserve => {}
                AttachmentUpdate::Attach {
                    object_index,
                    disabled,
                    visibility,
                } => {
                    self.attachments[index] =
                        Some(scene.attach(object_index, disabled, visibility)?);
                }
            }
        }
        Ok(())
    }

    pub fn query(
        &mut self,
        request: BackgroundQuery,
        scene: &mut impl TerrainScene<ObjectId = Id>,
    ) -> io::Result<BackgroundResult> {
        query_background(
            Some(self.landscape),
            &mut self.states,
            request,
            |index, state| {
                if let Some(object) = self.attachments[index] {
                    let flags = scene.flags(object)?;
                    state.refresh_attachment(Some(flags), || scene.world_position(object))?;
                }
                Ok(())
            },
        )
    }

    pub fn group_states(&self) -> &[GroupState] {
        &self.states
    }

    /// Object context is resolved before the background enable check. A null
    /// object preserves the caller's query Y.
    pub fn query_for_object(
        &mut self,
        mut request: BackgroundQuery,
        object: Option<Id>,
        scene: &mut impl TerrainScene<ObjectId = Id>,
    ) -> io::Result<BackgroundResult> {
        request.top_parent_y = object
            .map(|object| scene.top_parent_y(object))
            .transpose()?;
        self.query(request, scene)
    }
}

/// The group lookup of Command 0x48, Command 0x49 and the selectable groups:
/// the first header whose kind bits & 3 and id match.
#[must_use]
pub fn group_header_index(
    groups: &[lycoris_formats::rlf::Group<'_>],
    kind: u8,
    id: u8,
) -> Option<usize> {
    groups
        .iter()
        .position(|group| group.flags & 3 == u16::from(kind) && group.id == id)
}

#[derive(Debug, Clone, Copy)]
pub struct SceneObjectName<'a> {
    pub present: bool,
    pub name: Option<&'a [u8]>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AttachmentUpdate {
    /// Null handler clears the group's handler pointer.
    Clear,
    /// A non-null handler with no match leaves its previous pointer unchanged.
    Preserve,

    Attach {
        object_index: usize,
        disabled: bool,
        visibility: f32,
    },
}

pub fn attachment_update(
    flags: u16,
    id: u8,
    handler: Option<&[SceneObjectName<'_>]>,
    max_objects: usize,
) -> io::Result<AttachmentUpdate> {
    let Some(objects) = handler else {
        return Ok(AttachmentUpdate::Clear);
    };
    if objects.len() > max_objects {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "landscape attachment object budget exceeded",
        ));
    }
    let prefix: &[u8] = match flags & 7 {
        0 => b"RLF_Normal",
        1 => b"RLF_Event",
        2 => b"RLF_Camera",
        3 => b"RLF_Zone",
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "unknown landscape attachment kind",
            ));
        }
    };
    // Engine stores quotient+ASCII-zero directly, even for IDs above 99.
    let digits = [id / 10 + b'0', id % 10 + b'0'];
    for (object_index, object) in objects.iter().enumerate() {
        if !object.present {
            continue;
        }
        let Some(name) = object.name else {
            continue;
        };
        if name.starts_with(prefix)
            && name.get(prefix.len()..prefix.len() + 2) == Some(digits.as_slice())
        {
            let disabled = flags & 0x8000 != 0;
            return Ok(AttachmentUpdate::Attach {
                object_index,
                disabled,
                visibility: if disabled { 0. } else { 1. },
            });
        }
    }
    Ok(AttachmentUpdate::Preserve)
}

#[derive(Debug, Clone, Copy)]
pub struct BackgroundQuery {
    pub point: [f32; 3],
    /// Local Y of the queried object's top parent, if an object is supplied.
    pub top_parent_y: Option<f32>,
    pub enabled: bool,
    pub max_triangles_per_group: usize,
}

#[derive(Debug)]
pub struct BackgroundResult {
    pub height: f32,
    /// None means the engine returned before clearing/updating background caches.
    pub cache_update: Option<BackgroundSelection>,
}

/// Ordered background query. The refresh callback performs attached-object
/// updates immediately before each group query, retaining mutations in states.
/// Disabled/absent terrain preserves prior caches and returns original input Y.
pub fn query_background(
    landscape: Option<&lycoris_formats::rlf::Landscape<'_>>,
    states: &mut [GroupState],
    request: BackgroundQuery,
    mut refresh: impl FnMut(usize, &mut GroupState) -> io::Result<()>,
) -> io::Result<BackgroundResult> {
    let Some(landscape) = landscape.filter(|_| request.enabled) else {
        return Ok(BackgroundResult {
            height: request.point[1],
            cache_update: None,
        });
    };
    if states.len() != landscape.groups.len() || states.len() > 255 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "background group state count mismatch",
        ));
    }
    let mut selection = BackgroundSelection::new(request.top_parent_y.unwrap_or(request.point[1]))?;
    let point = [request.point[0], selection.query_y, request.point[2]];
    for (index, (group, state)) in landscape.groups.iter().zip(states).enumerate() {
        refresh(index, state)?;
        if let Some(hit) = query_group(
            group,
            landscape.vertices,
            *state,
            point,
            request.max_triangles_per_group,
        )? {
            selection.consider(index as u8, state.flags, &hit)?;
        }
    }
    Ok(BackgroundResult {
        height: selection.height,
        cache_update: Some(selection),
    })
}

/// Current group state after attached-object visibility and world-position
/// refresh. The scene owner must perform that refresh before querying.
#[derive(Debug, Clone, Copy)]
pub struct GroupState {
    pub flags: u16,
    pub origin: [f32; 3],
}

impl GroupState {
    pub fn from_authored(group: &lycoris_formats::rlf::Group<'_>) -> io::Result<Self> {
        let reader = lycoris_formats::reader::Reader::new(group.header);
        let mut origin = [0.; 3];
        for (lane, value) in origin.iter_mut().enumerate() {
            *value = f32::from_bits(reader.u32(8 + lane * 4).map_err(io::Error::other)?);
        }
        Ok(Self {
            flags: group.flags,
            origin,
        })
    }

    pub fn refresh_attachment(
        &mut self,
        object_flags: Option<u16>,
        world_position: impl FnOnce() -> io::Result<[f32; 3]>,
    ) -> io::Result<()> {
        let Some(flags) = object_flags else {
            return Ok(());
        };
        if flags & 0x41 != 0 {
            self.flags |= 0x8000;
            return Ok(());
        }
        self.flags &= 0x7fff;
        self.origin = world_position()?;
        Ok(())
    }
}

#[derive(Debug)]
pub struct GroupHit {
    pub triangle: usize,
    pub kind: u8,
    pub height: f32,
    pub payload: u32,
    pub auxiliary_vertex: Option<[f32; 4]>,
}

#[derive(Debug)]
pub struct BackgroundSelection {
    pub height: f32,
    pub normal_payload: u32,
    pub event_payload: u32,
    pub camera_payload: u32,
    pub hit_flags: u32,
    pub auxiliary_vertex: [f32; 4],
    pub query_y: f32,
    event_y: f32,
    normal_delta: Option<f32>,
    camera_height: f32,
}

impl BackgroundSelection {
    pub fn new(effective_y: f32) -> io::Result<Self> {
        const QUERY_DROP: f32 = 28.0;
        let query_y = effective_y - QUERY_DROP;
        let event_y = QUERY_DROP + query_y;
        if ![effective_y, query_y, event_y]
            .into_iter()
            .all(f32::is_finite)
        {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "nonfinite background query",
            ));
        }
        Ok(Self {
            height: effective_y,
            normal_payload: 0,
            event_payload: 0,
            camera_payload: 0,
            hit_flags: 0,
            auxiliary_vertex: [0., -1., 0., 1.],
            query_y,
            event_y,
            normal_delta: None,
            camera_height: f32::MAX,
        })
    }

    /// Group index replaces payload's high byte for normal/camera hits. Event
    /// lane masks preserve the payload's high byte.
    pub fn consider(&mut self, group_index: u8, flags: u16, hit: &GroupHit) -> io::Result<()> {
        let delta = hit.height - self.query_y;
        if !hit.height.is_finite() || !delta.is_finite() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "nonfinite background hit",
            ));
        }
        let tagged = (hit.payload & 0x00ff_ffff) | (u32::from(group_index) << 24);
        match hit.kind {
            0 => {
                if hit.height < self.query_y - 250. {
                    return Ok(());
                }
                let accept = match self.normal_delta {
                    None => true,
                    Some(previous) if previous < 0. => previous < delta,
                    Some(previous) => delta > 0. && delta < previous,
                };
                if accept {
                    let auxiliary = hit.auxiliary_vertex.ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::InvalidData,
                            "normal hit lacks auxiliary vertex",
                        )
                    })?;
                    self.height = hit.height;
                    self.normal_delta = Some(delta);
                    self.normal_payload = tagged;
                    self.auxiliary_vertex = auxiliary;
                    self.hit_flags |= 1;
                }
            }
            1 | 3 => {
                let difference = hit.height - self.event_y;
                if !difference.is_finite() {
                    return Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        "nonfinite event height delta",
                    ));
                }
                if difference.abs() <= 50. {
                    if hit.kind == 3 {
                        self.event_payload = hit.payload;
                        self.hit_flags |= 8;
                    } else {
                        let mut payload = hit.payload;
                        for (flag, mask) in [(0x10, 0xffu32), (0x20, 0xff00), (0x40, 0xff0000)] {
                            if flags & flag == 0 {
                                payload &= !mask;
                            }
                        }
                        self.event_payload |= payload;
                        self.hit_flags |= 2;
                    }
                }
            }
            2 => {
                if self.query_y < hit.height && hit.height < self.camera_height {
                    self.camera_height = hit.height;
                    self.camera_payload = tagged;
                    self.hit_flags |= 4;
                }
            }
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "unknown background hit kind",
                ));
            }
        }
        Ok(())
    }
}

pub fn query_group(
    group: &lycoris_formats::rlf::Group<'_>,
    vertices: &[u8],
    state: GroupState,
    point: [f32; 3],
    max_triangles: usize,
) -> io::Result<Option<GroupHit>> {
    use lycoris_formats::reader::Reader;
    if state.flags & 0x8000 != 0 {
        return Ok(None);
    }
    let invalid = || {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "nonfinite landscape group query",
        )
    };
    let header = Reader::new(group.header);
    let float = |offset| {
        header
            .u32(offset)
            .map(f32::from_bits)
            .map_err(io::Error::other)
    };
    let bounds = [float(0x18)?, float(0x20)?, float(0x24)?, float(0x2c)?];
    let xz = [point[0] - state.origin[0], point[2] - state.origin[2]];
    if !bounds
        .into_iter()
        .chain(xz)
        .chain(state.origin)
        .all(f32::is_finite)
    {
        return Err(invalid());
    }
    if xz[0] < bounds[0] || xz[1] < bounds[1] || xz[0] > bounds[2] || xz[1] > bounds[3] {
        return Ok(None);
    }
    let (triangles, tail) = group.triangles.as_chunks::<12>();
    if !tail.is_empty() || triangles.len() > max_triangles {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid or over-budget landscape triangles",
        ));
    }
    let vertex = |index: u16| -> io::Result<[f32; 4]> {
        let reader = Reader::new(vertices)
            .bytes(usize::from(index) * 16, 16)
            .map_err(io::Error::other)?;
        let reader = Reader::new(reader);
        let mut result = [0.; 4];
        for (lane, value) in result.iter_mut().enumerate() {
            *value = f32::from_bits(reader.u32(lane * 4).map_err(io::Error::other)?);
        }
        Ok(result)
    };
    for (index, triangle) in triangles.iter().enumerate() {
        let reader = Reader::new(triangle);
        let a = vertex(reader.u16(0).map_err(io::Error::other)?)?;
        let b = vertex(reader.u16(2).map_err(io::Error::other)?)?;
        let c = vertex(reader.u16(4).map_err(io::Error::other)?)?;
        let mut inside = true;
        for (a, b) in [(a, b), (b, c), (c, a)] {
            let edge = (b[0] - a[0]) * (xz[1] - a[2]) - (b[2] - a[2]) * (xz[0] - a[0]);
            if !edge.is_finite() {
                return Err(invalid());
            }
            if edge < 0. {
                inside = false;
                break;
            }
        }
        if !inside {
            continue;
        }
        let kind = (state.flags & 7) as u8;
        let (height, auxiliary_vertex) = match kind {
            0 => (
                triangle_height([a, b, c].map(|v| [v[0], v[1], v[2]]), xz)?,
                Some(vertex(reader.u16(6).map_err(io::Error::other)?)?),
            ),
            1..=3 => {
                if ![a[1], b[1], c[1]].into_iter().all(f32::is_finite) {
                    return Err(invalid());
                }
                (
                    (a[1].min(b[1]).min(c[1]) + a[1].max(b[1]).max(c[1])) * 0.5,
                    None,
                )
            }
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "unknown landscape group kind",
                ));
            }
        };
        let height = height + state.origin[1];
        if !height.is_finite() {
            return Err(invalid());
        }
        return Ok(Some(GroupHit {
            triangle: index,
            kind,
            height,
            payload: reader.u32(8).map_err(io::Error::other)?,
            auxiliary_vertex,
        }));
    }
    Ok(None)
}

/// The height of a triangle's plane at a point. Caller has already tested the
/// local X/Z point against a normal-group triangle. This does not test
/// containment.
/// Preserve the engine's zero-divisor substitution rather than rejecting a
/// degenerate triangle. Ordered host f32, not exact VU exceptional arithmetic.
pub fn triangle_height(vertices: [[f32; 3]; 3], point_xz: [f32; 2]) -> io::Result<f32> {
    let invalid = || {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "nonfinite landscape interpolation",
        )
    };
    if !vertices
        .into_iter()
        .flatten()
        .chain(point_xz)
        .all(f32::is_finite)
    {
        return Err(invalid());
    }
    let first = std::array::from_fn::<_, 3, _>(|i| vertices[1][i] - vertices[0][i]);
    let second = std::array::from_fn::<_, 3, _>(|i| vertices[2][i] - vertices[0][i]);
    let denominator = first[0] * second[2] - first[2] * second[0];
    let normal_x = first[1] * second[2] - first[2] * second[1];
    let normal_z = first[0] * second[1] - first[1] * second[0];
    let x = (point_xz[0] - vertices[0][0]) * normal_x;
    let z = (point_xz[1] - vertices[0][2]) * normal_z;
    let height = (x + z) / if denominator == 0. { 1. } else { denominator } + vertices[0][1];
    if ![denominator, normal_x, normal_z, x, z, height]
        .into_iter()
        .all(f32::is_finite)
    {
        return Err(invalid());
    }
    Ok(height)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CrossSegment {
    pub a: [f32; 3],
    pub b: [f32; 3],
    pub cross: [f32; 3],
}

/// The engine's `c.lt.s` compare: false for an unordered pair, which is what
/// the following `bc1f` branches on. `a >= b` would not reproduce that.
fn is_less(a: f32, b: f32) -> bool {
    matches!(a.partial_cmp(&b), Some(std::cmp::Ordering::Less))
}

pub fn search_cross_line(
    group: &lycoris_formats::rlf::Group<'_>,
    vertices: &[u8],
    state: GroupState,
    from: [f32; 3],
    to: [f32; 3],
    max_edges: usize,
) -> io::Result<Option<CrossSegment>> {
    search_cross_line_mode(group, vertices, state, from, to, max_edges, false)
}

pub fn search_cross_line_mode(
    group: &lycoris_formats::rlf::Group<'_>,
    vertices: &[u8],
    state: GroupState,
    from: [f32; 3],
    to: [f32; 3],
    max_edges: usize,
    nearest_only: bool,
) -> io::Result<Option<CrossSegment>> {
    use lycoris_formats::reader::Reader;
    let invalid = || {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "nonfinite landscape segment cast",
        )
    };
    let (edges, tail) = group.edges.as_chunks::<4>();
    if !tail.is_empty() || edges.len() > max_edges {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid or over-budget landscape edges",
        ));
    }
    let vertex = |index: u16| -> io::Result<[f32; 3]> {
        let bytes = Reader::new(vertices)
            .bytes(usize::from(index) * 16, 12)
            .map_err(io::Error::other)?;
        let reader = Reader::new(bytes);
        let mut result = [0.; 3];
        for (lane, value) in result.iter_mut().enumerate() {
            *value = f32::from_bits(reader.u32(lane * 4).map_err(io::Error::other)?);
        }
        Ok(result)
    };
    let start = [from[0] - state.origin[0], from[2] - state.origin[2]];
    let end = [to[0] - state.origin[0], to[2] - state.origin[2]];
    let motion = [end[0] - start[0], end[1] - start[1]];
    if !start
        .into_iter()
        .chain(end)
        .chain(motion)
        .chain(state.origin)
        .all(f32::is_finite)
    {
        return Err(invalid());
    }
    let mut nearest = None;
    let mut distance = f32::MAX;
    for edge in edges {
        let reader = Reader::new(edge);
        let first = vertex(reader.u16(0).map_err(io::Error::other)?)?;
        let second = vertex(reader.u16(2).map_err(io::Error::other)?)?;

        let side_a = motion[0] * (start[1] - first[2]) + motion[1] * (first[0] - start[0]);
        let side_b = motion[0] * (start[1] - second[2]) + motion[1] * (second[0] - start[0]);
        if !is_less(side_a * side_b, 0.) {
            continue;
        }

        let span = [second[0] - first[0], second[2] - first[2]];
        let side_from = span[0] * (first[2] - start[1]) + span[1] * (start[0] - first[0]);
        let side_to = span[0] * (first[2] - end[1]) + span[1] * (end[0] - first[0]);
        if !is_less(side_from * side_to, 0.) {
            continue;
        }

        let denominator = motion[0] * span[1] - motion[1] * span[0];
        if denominator == 0. {
            continue;
        }
        let parameter =
            (span[0] * (start[1] - first[2]) - span[1] * (start[0] - first[0])) / denominator;
        let cross = [
            start[0] + motion[0] * parameter,
            start[1] + motion[1] * parameter,
        ];
        let segment = CrossSegment {
            a: [
                first[0] + state.origin[0],
                first[1] + state.origin[1],
                first[2] + state.origin[2],
            ],
            b: [
                second[0] + state.origin[0],
                second[1] + state.origin[1],
                second[2] + state.origin[2],
            ],
            cross: [cross[0] + state.origin[0], 0., cross[1] + state.origin[2]],
        };
        if ![
            side_a,
            side_b,
            side_from,
            side_to,
            denominator,
            parameter,
            cross[0],
            cross[1],
        ]
        .into_iter()
        .chain(segment.a)
        .chain(segment.b)
        .all(f32::is_finite)
        {
            return Err(invalid());
        }
        if !nearest_only {
            return Ok(Some(segment));
        }
        let dx = segment.cross[0] - from[0];
        let dz = segment.cross[2] - from[2];
        let length = (dx * dx + dz * dz).sqrt();
        if length < distance {
            nearest = Some(segment);
            distance = length;
        }
    }
    Ok(nearest)
}

#[cfg(test)]
#[path = "../tests/unit/landscape/orbit_cross_tests.rs"]
mod orbit_cross_tests;

#[cfg(test)]
#[path = "../tests/unit/landscape/group_header_tests.rs"]
mod group_header_tests;
