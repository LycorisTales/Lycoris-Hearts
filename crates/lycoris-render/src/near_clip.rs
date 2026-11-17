use std::io;

pub const CLIP_HALF_WIDTH: f32 = 4090.0 / 2.0;

pub const AUTO_NEAR_DIVISOR: f32 = 16.0;

#[must_use]
pub fn auto_near_plane(scale_278: f32) -> f32 {
    scale_278 / AUTO_NEAR_DIVISOR
}

#[must_use]
pub fn band_coefficient(screen_scale: f32) -> f32 {
    (2.0 * screen_scale) / (2.0 * CLIP_HALF_WIDTH)
}

/// The near-plane rule a run is scored under. It keeps or rejects whole
/// triangles and never reorders survivors.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ClipPolicy {
    EngineFrustum {
        near_z: f32,
        screen_scales: Option<[f32; 2]>,
        /// View depth inside which a scissoring record's failing triangle is
        /// clipped rather than dropped.
        scissor_depth: Option<f32>,
    },
}

impl ClipPolicy {
    /// Stable name for gate reports and diagnostics.
    #[must_use]
    pub fn label(&self) -> &'static str {
        match self {
            Self::EngineFrustum { .. } => "EngineFrustum",
        }
    }

    #[must_use]
    pub fn near_z(&self) -> f32 {
        let Self::EngineFrustum { near_z, .. } = *self;
        near_z
    }

    /// `[kx, ky]` when the side bands apply.
    fn bands(&self) -> Option<[f32; 2]> {
        let Self::EngineFrustum { screen_scales, .. } = *self;
        screen_scales.map(|s| s.map(band_coefficient))
    }

    fn scissor_depth(&self) -> Option<f32> {
        let Self::EngineFrustum { scissor_depth, .. } = *self;
        scissor_depth
    }

    fn validate(&self) -> io::Result<()> {
        let bands_ok = match self.bands() {
            Some(k) => k.into_iter().all(f32::is_finite),
            None => true,
        };
        let scissor_ok = self.scissor_depth().is_none_or(f32::is_finite);
        if !self.near_z().is_finite() || !bands_ok || !scissor_ok {
            return Err(invalid("nonfinite near-clip policy parameter"));
        }
        Ok(())
    }
}

/// One draw record's slice of the shared vertex and index buffers, plus the
/// view-space rows it is tested with.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClipRecord {
    pub vertex_base: usize,
    pub vertex_count: usize,
    pub index_base: usize,
    pub index_count: usize,
    /// `skip[i]`: leave this record alone. Its vertices are marked visible and
    /// its indices are copied through unchanged.
    pub skip: bool,
    /// Failing triangles with a corner inside the policy's scissor depth are
    /// kept for the rasterizer to clip.
    pub scissoring: bool,
    /// Rows 0, 1 and 2 of `view * model`. Row 2 is the depth row and is negated
    /// to give the engine's `z_view`. Rows 0 and 1 are read only by
    /// [`ClipPolicy::EngineFrustum`] with screen scales, and are ignored (and
    /// unvalidated) otherwise.
    pub rows: [[f32; 4]; 3],
}

impl Default for ClipRecord {
    fn default() -> Self {
        Self {
            vertex_base: 0,
            vertex_count: 0,
            index_base: 0,
            index_count: 0,
            skip: false,
            scissoring: false,
            rows: [[0.; 4]; 3],
        }
    }
}

/// Per-record result: the surviving index count and the rejected triangles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RecordDiagnostic {
    pub kept_indices: usize,
    pub rejected_triangles: usize,
}

/// Reusable per-run buffers. Nothing here is allocated per triangle; the
/// visibility buffer is one `bool` per vertex and the compaction tables one
/// entry per record, all reused across calls.
#[derive(Debug, Default)]
pub struct ClipScratch {
    visible: Vec<bool>,
    bases: Vec<usize>,
    counts: Vec<usize>,
}

impl ClipScratch {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Per-vertex survival flags from the last [`clip_records`] call.
    #[must_use]
    pub fn visible(&self) -> &[bool] {
        &self.visible
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// `(((p0*r0 + p1*r1) + p2*r2) + r3)`, in exactly that association.
///
/// Deliberately unfused: `f32::mul_add` would change the result.
#[must_use]
#[inline]
pub fn ordered_row_dot(row: &[f32; 4], p: &[f32; 3]) -> f32 {
    ((p[0] * row[0] + p[1] * row[1]) + p[2] * row[2]) + row[3]
}

/// The engine's depth for one vertex: row 2 of `view * model`, negated.
///
/// `look_at_game` returns GL-style rows (right / up / -forward), so the depth
/// that grows into the screen — the `z_view` the screen matrix divides by, and
/// exactly the `w` the game projection produces — is that row negated.
#[must_use]
#[inline]
pub fn view_depth(row2: &[f32; 4], p: &[f32; 3]) -> f32 {
    -ordered_row_dot(row2, p)
}

/// Whether one vertex survives `policy`, given the record's rows.
///
/// Exposed so a differential run can score a single vertex against the same
/// arithmetic the batched pass uses.
#[must_use]
pub fn vertex_survives(policy: &ClipPolicy, rows: &[[f32; 4]; 3], p: &[f32; 3]) -> bool {
    let z = view_depth(&rows[2], p);
    let mut ok = z >= policy.near_z();
    if let Some([kx, ky]) = policy.bands() {
        for (row, k) in [(&rows[0], kx), (&rows[1], ky)] {
            ok &= (ordered_row_dot(row, p) * k).abs() <= z;
        }
    }
    ok
}

/// A failing triangle the rasterizer clips: a corner in front of the eye
/// inside the scissor depth `limit`, and one at or beyond the near plane.
fn scissored(
    limit: Option<f32>,
    near_z: f32,
    row2: &[f32; 4],
    positions: &[[f32; 3]],
    triangle: &[u32; 3],
) -> bool {
    let Some(limit) = limit else {
        return false;
    };
    let depths = triangle.map(|i| {
        positions
            .get(i as usize)
            .map_or(f32::NAN, |p| view_depth(row2, p))
    });
    depths.iter().any(|&z| z > 0. && z < limit) && depths.iter().any(|&z| z >= near_z)
}

fn validate_layout(
    policy: &ClipPolicy,
    vertices: usize,
    indices: &[u32],
    records: &[ClipRecord],
    output: &[u32],
    diagnostics: &[RecordDiagnostic],
) -> io::Result<()> {
    policy.validate()?;
    if output.len() != indices.len() {
        return Err(invalid(
            "near-clip output length differs from the index list",
        ));
    }
    if diagnostics.len() != records.len() {
        return Err(invalid("one near-clip diagnostic per record is required"));
    }
    let reads_side_rows = policy.bands().is_some();
    let mut index_end = 0usize;
    for record in records {
        let vertex_end = record
            .vertex_base
            .checked_add(record.vertex_count)
            .ok_or_else(|| invalid("near-clip vertex range overflows"))?;
        let next_index_end = record
            .index_base
            .checked_add(record.index_count)
            .ok_or_else(|| invalid("near-clip index range overflows"))?;
        if vertex_end > vertices {
            return Err(invalid("near-clip record leaves the vertex buffer"));
        }
        if next_index_end > indices.len() {
            return Err(invalid("near-clip record leaves the index buffer"));
        }
        if record.index_count % 3 != 0 {
            return Err(invalid("near-clip record is not whole triangles"));
        }
        // lycoris_compact_indices requires ascending, non-overlapping ranges;
        // gaps between them are exactly the holes it later removes.
        if record.index_base < index_end {
            return Err(invalid("near-clip index ranges overlap or descend"));
        }
        index_end = next_index_end;
        if record.skip {
            continue;
        }
        let rows = if reads_side_rows {
            &record.rows[..]
        } else {
            &record.rows[2..]
        };
        if !rows.iter().flatten().all(|v| v.is_finite()) {
            return Err(invalid("nonfinite near-clip record row"));
        }

        let Some(span) = indices.get(record.index_base..next_index_end) else {
            return Err(invalid("near-clip record leaves the index buffer"));
        };
        if span.iter().any(|&i| i as usize >= vertices) {
            return Err(invalid("near-clip index is outside the vertex buffer"));
        }
    }
    Ok(())
}

/// Apply `policy` to every record, writing compacted per-record index runs into
/// `output` and one [`RecordDiagnostic`] per record.
///
/// `output` starts as a copy of `indices`; each record's survivors, in input
/// order, overwrite the head of its range, leaving holes for [`compact_indices`].
///
/// # Errors
///
/// [`io::ErrorKind::InvalidData`] for a nonfinite policy parameter, disagreeing
/// buffer lengths, a record outside its buffer or not whole triangles,
/// overlapping or descending ranges, or an index outside the vertex buffer; a
/// rejected call leaves `output` and `diagnostics` untouched.
pub fn clip_records(
    policy: &ClipPolicy,
    positions: &[[f32; 3]],
    indices: &[u32],
    records: &[ClipRecord],
    scratch: &mut ClipScratch,
    output: &mut [u32],
    diagnostics: &mut [RecordDiagnostic],
) -> io::Result<()> {
    validate_layout(
        policy,
        positions.len(),
        indices,
        records,
        output,
        diagnostics,
    )?;

    // Vertices no record covers are not visible, and a triangle referencing one
    // is rejected; the viewer's layout check makes the records partition the
    // buffer, so that never happens there.
    scratch.visible.clear();
    scratch.visible.resize(positions.len(), false);

    let near_z = policy.near_z();
    let bands = policy.bands();
    let scissor_depth = policy.scissor_depth();

    // Pass 1 — per-vertex visibility, for every record, before any triangle is
    // tested. Records may share vertices; the
    // reference resolves that the same way, by completing this pass first.
    for (record, diagnostic) in records.iter().zip(diagnostics.iter_mut()) {
        *diagnostic = RecordDiagnostic::default();
        let span = record.vertex_base..record.vertex_base + record.vertex_count;
        if record.skip {
            for visible in &mut scratch.visible[span] {
                *visible = true;
            }
            continue;
        }
        for (position, visible) in positions[span.clone()]
            .iter()
            .zip(&mut scratch.visible[span])
        {
            let z = view_depth(&record.rows[2], position);
            let mut ok = z >= near_z;
            if let Some([kx, ky]) = bands {
                for (row, k) in [(&record.rows[0], kx), (&record.rows[1], ky)] {
                    let offset = (ordered_row_dot(row, position) * k).abs();
                    ok &= offset <= z;
                }
            }
            *visible = ok;
        }
    }

    // Pass 2 — whole-triangle rejection, in input order, per record.
    for (record, diagnostic) in records.iter().zip(diagnostics.iter_mut()) {
        let start = record.index_base;
        let count = record.index_count;
        let span = start..start + count;
        output[span.clone()].copy_from_slice(&indices[span]);
        if record.skip {
            diagnostic.kept_indices = count;
            continue;
        }
        // Scissoring meshes clip a failing triangle only when a corner is
        // nearer than the scissor depth; every other failing triangle is
        // dropped whole.
        let limit = scissor_depth.filter(|_| record.scissoring);
        let mut kept = 0usize;
        let (triangles, _) = indices[start..start + count].as_chunks::<3>();
        for triangle in triangles {
            let visible = triangle
                .iter()
                .all(|&i| scratch.visible.get(i as usize).copied().unwrap_or(false));
            if visible || scissored(limit, near_z, &record.rows[2], positions, triangle) {
                output[start + kept..start + kept + 3].copy_from_slice(triangle);
                kept += 3;
            }
        }
        diagnostic.kept_indices = kept;
        diagnostic.rejected_triangles = (count - kept) / 3;
    }
    Ok(())
}

/// Remove the holes per-record rejection left, without reordering **any**
/// surviving primitive. `bases[i]` is where record `i`'s run starts in
/// `indices`, `counts[i]` how many of its entries survived and `capacity` the
/// end of the last run; `starts[i]` receives the run's new start, so adjacent
/// equal-state draws can share one range.
///
/// # Errors
///
/// [`io::ErrorKind::InvalidData`] when the tables disagree in length, `indices`
/// is shorter than `capacity`, the bases descend, a run leaves its slot, or a
/// count is not whole triangles. Nothing moves before the layout validates.
pub fn compact_indices(
    bases: &[usize],
    counts: &[usize],
    capacity: usize,
    indices: &mut [u32],
    starts: &mut [usize],
) -> io::Result<()> {
    if bases.len() != counts.len() || starts.len() != bases.len() {
        return Err(invalid("index compaction tables differ in length"));
    }
    if indices.len() < capacity {
        return Err(invalid("index compaction capacity exceeds the buffer"));
    }
    let mut end = 0usize;
    for (i, (&base, &count)) in bases.iter().zip(counts).enumerate() {
        let next = bases.get(i + 1).copied().unwrap_or(capacity);
        if base < end || next < base || next > capacity || count > next - base || count % 3 != 0 {
            return Err(invalid("invalid index compaction counts"));
        }
        end = next;
    }
    let mut destination = 0usize;
    for ((&base, &count), start) in bases.iter().zip(counts).zip(starts.iter_mut()) {
        *start = destination;
        if count != 0 && destination != base {
            indices.copy_within(base..base + count, destination);
        }
        destination += count;
    }
    Ok(())
}

/// Where one [`clip_and_compact`] run writes its results.
#[derive(Debug)]
pub struct ClipOutput<'a> {
    /// One entry per input index; receives the compacted survivors.
    pub indices: &'a mut [u32],
    /// One entry per record.
    pub diagnostics: &'a mut [RecordDiagnostic],
    /// One entry per record: where that record's compacted run begins.
    pub starts: &'a mut [usize],
}

/// Apply clip_records, then compact_indices over the same records. Surviving indices remain in
/// input order, and output.starts marks each record's run. Trailing entries outside every record
/// remain unchanged. Returns the total survivor count.
///
/// # Errors
///
/// As clip_records and compact_indices; also rejects a starts length different from the record count.
pub fn clip_and_compact(
    policy: &ClipPolicy,
    positions: &[[f32; 3]],
    indices: &[u32],
    records: &[ClipRecord],
    scratch: &mut ClipScratch,
    output: ClipOutput<'_>,
) -> io::Result<usize> {
    let ClipOutput {
        indices: compacted,
        diagnostics,
        starts,
    } = output;
    if starts.len() != records.len() {
        return Err(invalid("one compaction start per record is required"));
    }
    clip_records(
        policy,
        positions,
        indices,
        records,
        scratch,
        compacted,
        diagnostics,
    )?;
    scratch.bases.clear();
    scratch.counts.clear();
    scratch
        .bases
        .extend(records.iter().map(|record| record.index_base));
    scratch
        .counts
        .extend(diagnostics.iter().map(|d| d.kept_indices));
    let capacity = records
        .last()
        .map_or(0, |record| record.index_base + record.index_count);
    compact_indices(&scratch.bases, &scratch.counts, capacity, compacted, starts)?;
    Ok(scratch.counts.iter().sum())
}
