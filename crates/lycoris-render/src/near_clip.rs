use std::io;

pub const CLIP_HALF_WIDTH: f32 = 4090.0 / 2.0;

pub const AUTO_NEAR_DIVISOR: f32 = 16.0;

/// Eight `f32` ULPs. The legacy viewer's relative `risky` band.
///
/// `model_viewer._NEAR_GUARD_REL = 8.0 * float(np.finfo(np.float32).eps)`. Its
/// note calls the band "a tripwire against a numpy or BLAS build that
/// associates the per-item matrix-vector product differently, not a routine
/// correction".
pub const LEGACY_GUARD_REL: f32 = 8.0 * f32::EPSILON;

/// `model_viewer._NEAR_GUARD_ABS`. Keeps the band open near `z = 0`, where the
/// relative term closes.
pub const LEGACY_GUARD_ABS: f32 = 1e-4;

#[must_use]
pub fn auto_near_plane(scale_278: f32) -> f32 {
    scale_278 / AUTO_NEAR_DIVISOR
}

#[must_use]
pub fn band_coefficient(screen_scale: f32) -> f32 {
    (2.0 * screen_scale) / (2.0 * CLIP_HALF_WIDTH)
}

/// The legacy viewer's numerical tripwire: a vertex counts as `risky` when it
/// sits within `rel * |z| + abs` of a boundary.
///
/// This is not engine behavior. It exists so a renderer that computes depth
/// twice — once batched, once per item — can detect that the two associations
/// disagreed. Both terms are unfused, as in `kernels.c`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Guard {
    pub rel: f32,
    pub abs: f32,
}

impl Guard {
    /// [`LEGACY_GUARD_REL`] / [`LEGACY_GUARD_ABS`], the constants
    /// `lycoris_native.near` is called with.
    pub const LEGACY: Self = Self {
        rel: LEGACY_GUARD_REL,
        abs: LEGACY_GUARD_ABS,
    };

    fn is_valid(&self) -> bool {
        self.rel.is_finite() && self.abs.is_finite() && self.rel >= 0. && self.abs >= 0.
    }

    /// `fabsf(value - edge) < rel*fabsf(scale) + abs`, in `kernels.c`'s order.
    fn fires(&self, value: f32, edge: f32, scale: f32) -> bool {
        (value - edge).abs() < self.rel * scale.abs() + self.abs
    }
}

/// Which near-plane rule a run is scored under. Both reject whole triangles and
/// never reorder survivors; they differ in what a vertex is tested against.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ClipPolicy {
    /// `native/kernels.c::lycoris_near`, bit-for-bit. Near half-space only
    /// (`z >= near_z`), plus the per-record `risky` tripwire. Legacy behavior
    /// only — a regression reference, not an engine claim.
    LegacyNearGuard { near_z: f32, guard: Guard },

    EngineFrustum {
        near_z: f32,
        screen_scales: Option<[f32; 2]>,
        guard: Option<Guard>,
    },
}

impl ClipPolicy {
    /// Stable name for gate reports and diagnostics.
    #[must_use]
    pub fn label(&self) -> &'static str {
        match self {
            Self::LegacyNearGuard { .. } => "LegacyNearGuard",
            Self::EngineFrustum { .. } => "EngineFrustum",
        }
    }

    #[must_use]
    pub fn near_z(&self) -> f32 {
        match *self {
            Self::LegacyNearGuard { near_z, .. } | Self::EngineFrustum { near_z, .. } => near_z,
        }
    }

    fn guard(&self) -> Option<Guard> {
        match *self {
            Self::LegacyNearGuard { guard, .. } => Some(guard),
            Self::EngineFrustum { guard, .. } => guard,
        }
    }

    /// `[kx, ky]` when the side bands apply.
    fn bands(&self) -> Option<[f32; 2]> {
        match *self {
            Self::LegacyNearGuard { .. } => None,
            Self::EngineFrustum { screen_scales, .. } => {
                screen_scales.map(|s| s.map(band_coefficient))
            }
        }
    }

    fn validate(&self) -> io::Result<()> {
        let bands_ok = match self.bands() {
            Some(k) => k.into_iter().all(f32::is_finite),
            None => true,
        };
        let guard_ok = self.guard().is_none_or(|g| g.is_valid());
        if !self.near_z().is_finite() || !bands_ok || !guard_ok {
            return Err(invalid("nonfinite near-clip policy parameter"));
        }
        Ok(())
    }
}

/// One draw record's slice of the shared vertex and index buffers, plus the
/// view-space rows it is tested with.
///
/// Mirrors the `vbase`/`vcount`/`ibase`/`icount`/`skip`/`rows` tables
/// `lycoris_native.NativeNearLayout` pins once per upload.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClipRecord {
    pub vertex_base: usize,
    pub vertex_count: usize,
    pub index_base: usize,
    pub index_count: usize,
    /// `skip[i]`: leave this record alone. Its vertices are marked visible, its
    /// indices are copied through unchanged and it is never `risky`.
    pub skip: bool,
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
            rows: [[0.; 4]; 3],
        }
    }
}

/// Per-record result. `kept_indices` is `counts[i]` in `lycoris_near`'s terms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RecordDiagnostic {
    pub kept_indices: usize,
    pub rejected_triangles: usize,
    /// `risky[i]`: at least one of this record's vertices sat inside the guard
    /// band. Always false for a skipped record, and always false when the
    /// policy carries no guard.
    pub risky: bool,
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

    /// Per-vertex survival flags from the last [`clip_records`] call — the
    /// `ok` array of `lycoris_near`.
    #[must_use]
    pub fn visible(&self) -> &[bool] {
        &self.visible
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// `(((p0*r0 + p1*r1) + p2*r2) + r3)`, the association `lycoris_near` uses.
///
/// Deliberately unfused: `kernels.c` writes plain `*` and `+` here, so
/// `f32::mul_add` would change the result.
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
/// `output` is first filled with `indices` verbatim and each record's survivors
/// are then written over the head of its own range, exactly as `lycoris_near`
/// does: survivors keep their input order, the tail of a range keeps its
/// pristine copy, and a record's run never moves. `output` is left with the
/// holes that [`compact_indices`] removes.
///
/// Nothing is allocated per triangle. `scratch` grows at most to one `bool` per
/// vertex and is reused.
///
/// # Errors
///
/// Returns [`io::ErrorKind::InvalidData`] when the policy carries a nonfinite
/// parameter, when the buffer lengths disagree, when a record leaves its
/// buffer, when a record is not whole triangles, when index ranges overlap or
/// descend, or when an index is outside the vertex buffer. The layout is fully
/// validated before anything is written, so a rejected call leaves `output` and
/// `diagnostics` untouched.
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

    // lycoris_near leaves `ok` untouched for vertices no record covers; the
    // viewer's own layout check makes the records partition the buffer, so that
    // gap is unreachable there. Here it is defined: uncovered vertices are not
    // visible, and a triangle referencing one is rejected.
    scratch.visible.clear();
    scratch.visible.resize(positions.len(), false);

    let near_z = policy.near_z();
    let bands = policy.bands();
    let guard = policy.guard();

    // Pass 1 — per-vertex visibility and the per-record risky flag, for every
    // record, before any triangle is tested. Records may share vertices; the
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
        let mut risky = false;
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
                    if let Some(guard) = guard {
                        risky |= guard.fires(offset, z, z);
                    }
                }
            }
            *visible = ok;
            if let Some(guard) = guard {
                risky |= guard.fires(z, near_z, z);
            }
        }
        diagnostic.risky = risky;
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
        let mut kept = 0usize;
        let (triangles, _) = indices[start..start + count].as_chunks::<3>();
        for triangle in triangles {
            if triangle
                .iter()
                .all(|&i| scratch.visible.get(i as usize).copied().unwrap_or(false))
            {
                output[start + kept..start + kept + 3].copy_from_slice(triangle);
                kept += 3;
            }
        }
        diagnostic.kept_indices = kept;
        diagnostic.rejected_triangles = (count - kept) / 3;
    }
    Ok(())
}

/// `native/kernels.c::lycoris_compact_indices`: remove the holes per-record
/// rejection left, without reordering **any** surviving primitive.
///
/// `bases[i]` is where record `i`'s run starts in `indices` and `counts[i]` how
/// many of its entries survived; `capacity` is the end of the last run.
/// `starts[i]` receives the run's new start, so adjacent equal-state draws can
/// then share one range. The whole layout is validated before a single entry
/// moves, so a malformed table never partially compacts.
///
/// # Errors
///
/// Returns [`io::ErrorKind::InvalidData`] when the tables disagree in length,
/// when `indices` is shorter than `capacity`, when the bases descend or a run
/// leaves its slot, or when a count is not a whole number of triangles.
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
