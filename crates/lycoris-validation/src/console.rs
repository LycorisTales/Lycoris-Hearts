use crate::{
    image::{ComparisonReport, Rgba8},
    mask::{Mask, MaskRegion},
};
use serde::{Deserialize, Serialize};
use std::io;

/// Identifies the console-comparison report shape; bump on any incompatible
/// change.
pub const CONSOLE_COMPARE_SCHEMA: &str = "lycoris.console.compare.v1";
/// Rows and columns of the per-region breakdown. Eight by eight over a 640x224
/// frame is 80x28 pixels a cell, which is about the size of the differences a
/// missing character or a wrong light leaves.
pub const GRID_ROWS: u32 = 8;
pub const GRID_COLUMNS: u32 = 8;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

/// How the GS samples the draw target during the copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BlitFilter {
    /// `TEX1.MMAG/MMIN = NEAREST`: one texel, `floor(u)`.
    Point,
    /// `TEX1.MMAG/MMIN = LINEAR`: the GS subtracts half a texel and blends the
    /// two neighbours with the UV register's four fractional bits, in integer
    /// arithmetic that truncates. Modelled here exactly that way rather than in
    /// floating point, so the result is reproducible and does not depend on a
    /// rounding mode.
    Bilinear,
}

impl BlitFilter {
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Point => "point (TEX1 NEAREST)",
            Self::Bilinear => "bilinear (TEX1 LINEAR, 4-bit UV fraction)",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BlitGeometry {
    /// Rectangle read out of the draw target.
    pub source: [u32; 4],
    /// Rectangle written in the display buffer.
    pub destination: [u32; 4],
    /// Size of the display buffer the copy writes into — the size the console
    /// reference frame is decoded at.
    pub display: [u32; 2],
    pub filter: BlitFilter,
    /// `[u, v]`, in source texels, added to the coordinate a destination pixel
    /// centre maps to.
    pub sample_offset: [f32; 2],
    /// Where every value above comes from, in the report rather than only in a
    /// document.
    pub evidence: String,
}

impl BlitGeometry {
    /// Refuse a geometry this module cannot apply exactly.
    pub fn check(&self) -> io::Result<()> {
        let [sx, sy, sw, sh] = self.source;
        let [dx, dy, dw, dh] = self.destination;
        let [width, height] = self.display;
        if sw == 0 || sh == 0 || dw == 0 || dh == 0 || width == 0 || height == 0 {
            return Err(invalid(format!(
                "blit_rectangle_empty: source {:?}, destination {:?}, display {:?}",
                self.source, self.destination, self.display
            )));
        }
        if dx.saturating_add(dw) > width || dy.saturating_add(dh) > height {
            return Err(invalid(format!(
                "blit_destination_outside_display: {:?} does not fit in {width}x{height}",
                self.destination
            )));
        }
        let _ = (sx, sy);
        if !self.sample_offset.iter().all(|value| value.is_finite()) {
            return Err(invalid("blit_sample_offset_nonfinite"));
        }
        if self.evidence.trim().is_empty() {
            return Err(invalid(
                "blit_evidence_missing: a blit geometry must state where its numbers come from",
            ));
        }
        Ok(())
    }

    /// `[source width / destination width, source height / destination height]`
    /// — the resampling ratio the copy applies, reported so it is never implicit.
    #[must_use]
    pub fn scale(&self) -> [f64; 2] {
        [
            f64::from(self.source[2]) / f64::from(self.destination[2]),
            f64::from(self.source[3]) / f64::from(self.destination[3]),
        ]
    }

    /// One line for a report or a log.
    #[must_use]
    pub fn summary(&self) -> String {
        let [x, y] = self.scale();
        format!(
            "{}x{} at ({},{}) -> {}x{} at ({},{}) in a {}x{} display buffer, {} ({x:.6} x {y:.6} \
             source texels per destination pixel), sample offset {:?}",
            self.source[2],
            self.source[3],
            self.source[0],
            self.source[1],
            self.destination[2],
            self.destination[3],
            self.destination[0],
            self.destination[1],
            self.display[0],
            self.display[1],
            self.filter.label(),
            self.sample_offset,
        )
    }
}

/// Sixteenths of a texel, the UV register's fractional precision.
const UV_FRACTION: i64 = 16;

pub fn blit(source: &Rgba8, geometry: &BlitGeometry, background: [u8; 4]) -> io::Result<Rgba8> {
    geometry.check()?;
    let [sx, sy, sw, sh] = geometry.source;
    if sx.saturating_add(sw) > source.width() || sy.saturating_add(sh) > source.height() {
        return Err(invalid(format!(
            "blit_source_outside_draw_target: {:?} does not fit in {}x{}",
            geometry.source,
            source.width(),
            source.height()
        )));
    }
    let [dx, dy, dw, dh] = geometry.destination;
    let [width, height] = geometry.display;
    let mut output = Rgba8::filled(width, height, background)?;
    let (scale_u, scale_v) = (f64::from(sw) / f64::from(dw), f64::from(sh) / f64::from(dh));
    let (offset_u, offset_v) = (
        f64::from(geometry.sample_offset[0]),
        f64::from(geometry.sample_offset[1]),
    );

    let (last_u, last_v) = (
        i64::from(sx) + i64::from(sw) - 1,
        i64::from(sy) + i64::from(sh) - 1,
    );
    let clamp = |value: i64, low: i64, high: i64| value.max(low).min(high);
    for row in 0..dh {
        let v = (f64::from(row) + 0.5) * scale_v + f64::from(sy) + offset_v;
        for column in 0..dw {
            let u = (f64::from(column) + 0.5) * scale_u + f64::from(sx) + offset_u;
            let colour = match geometry.filter {
                BlitFilter::Point => {
                    let tu = clamp(floor_i64(u), i64::from(sx), last_u);
                    let tv = clamp(floor_i64(v), i64::from(sy), last_v);
                    texel(source, tu, tv)?
                }
                BlitFilter::Bilinear => {
                    // The GS shifts a linear sample by half a texel and keeps
                    // four fractional bits of the result.
                    let fixed_u = floor_i64((u - 0.5) * UV_FRACTION as f64);
                    let fixed_v = floor_i64((v - 0.5) * UV_FRACTION as f64);
                    let (u0, fu) = (
                        fixed_u.div_euclid(UV_FRACTION),
                        fixed_u.rem_euclid(UV_FRACTION),
                    );
                    let (v0, fv) = (
                        fixed_v.div_euclid(UV_FRACTION),
                        fixed_v.rem_euclid(UV_FRACTION),
                    );
                    let taps = [
                        texel(
                            source,
                            clamp(u0, i64::from(sx), last_u),
                            clamp(v0, i64::from(sy), last_v),
                        )?,
                        texel(
                            source,
                            clamp(u0 + 1, i64::from(sx), last_u),
                            clamp(v0, i64::from(sy), last_v),
                        )?,
                        texel(
                            source,
                            clamp(u0, i64::from(sx), last_u),
                            clamp(v0 + 1, i64::from(sy), last_v),
                        )?,
                        texel(
                            source,
                            clamp(u0 + 1, i64::from(sx), last_u),
                            clamp(v0 + 1, i64::from(sy), last_v),
                        )?,
                    ];
                    let mut colour = [0u8; 4];
                    for (channel, slot) in colour.iter_mut().enumerate() {
                        let top = lerp(taps[0][channel], taps[1][channel], fu);
                        let bottom = lerp(taps[2][channel], taps[3][channel], fu);
                        *slot = u8::try_from(lerp_wide(top, bottom, fv)).unwrap_or(u8::MAX);
                    }
                    colour
                }
            };
            output.set_pixel(
                dx + column,
                dy + row,
                [colour[0], colour[1], colour[2], 255],
            )?;
        }
    }
    Ok(output)
}

/// `f64::floor` as an `i64` without a cast that could saturate silently on a
/// value the blit should never produce.
fn floor_i64(value: f64) -> i64 {
    let floored = value.floor();
    if floored >= i64::MAX as f64 {
        i64::MAX
    } else if floored <= i64::MIN as f64 {
        i64::MIN
    } else {
        floored as i64
    }
}

fn texel(image: &Rgba8, x: i64, y: i64) -> io::Result<[u8; 4]> {
    let (x, y) = (
        u32::try_from(x).map_err(|_| invalid("blit_texel_negative"))?,
        u32::try_from(y).map_err(|_| invalid("blit_texel_negative"))?,
    );
    image
        .pixel(x, y)
        .ok_or_else(|| invalid(format!("blit_texel_out_of_range: ({x}, {y})")))
}

/// `(a * (16 - f) + b * f) / 16`, truncating, on the GS's four-bit fraction.
fn lerp(a: u8, b: u8, fraction: i64) -> u32 {
    lerp_wide(u32::from(a), u32::from(b), fraction)
}

fn lerp_wide(a: u32, b: u32, fraction: i64) -> u32 {
    let fraction = u32::try_from(fraction.clamp(0, UV_FRACTION - 1)).unwrap_or(0);
    (a * (16 - fraction) + b * fraction) / 16
}

// ------------------------------------------------------- per-region breakdown

/// One cell of the [`grid_breakdown`] grid.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GridCell {
    pub row: u32,
    pub column: u32,
    /// `[x, y, width, height]` in the compared frame.
    pub rect: [u32; 4],
    /// Pixels of the cell the metrics were taken over.
    pub measured_pixels: u64,
    /// Pixels of the cell a mask excluded.
    pub masked_pixels: u64,
    /// Mean absolute error over the cell's pooled R, G and B samples.
    pub mae: f64,
    /// Largest R, G or B absolute error in the cell.
    pub max_error: u8,
    /// Pixels of the cell differing in any of R, G or B.
    pub differing_pixels: u64,
    /// This cell's share of the whole frame's absolute error, `0..=1`.
    pub error_share: f64,
}

/// A whole frame split into cells, so a difference can be placed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GridBreakdown {
    pub rows: u32,
    pub columns: u32,
    pub width: u32,
    pub height: u32,
    /// Total absolute R/G/B error over the measured pixels, the denominator of
    /// every cell's `error_share`.
    pub total_absolute_error: u64,
    pub cells: Vec<GridCell>,
}

impl GridBreakdown {
    /// The cells with the largest share of the error, worst first.
    #[must_use]
    pub fn worst(&self, count: usize) -> Vec<&GridCell> {
        let mut cells: Vec<&GridCell> = self.cells.iter().filter(|c| c.mae > 0.).collect();
        cells.sort_by(|a, b| {
            b.error_share
                .partial_cmp(&a.error_share)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| (a.row, a.column).cmp(&(b.row, b.column)))
        });
        cells.truncate(count);
        cells
    }
}

/// Split a masked comparison into a `rows x columns` grid of per-cell metrics.
///
/// Cells are as equal as integer division allows and the remainder goes to the
/// last row and column, so every pixel is in exactly one cell and none is
/// dropped. Masked pixels are excluded from a cell's metrics and counted in it.
pub fn grid_breakdown(
    expected: &Rgba8,
    actual: &Rgba8,
    mask: Option<&Mask>,
    rows: u32,
    columns: u32,
) -> io::Result<GridBreakdown> {
    if expected.width() != actual.width() || expected.height() != actual.height() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "image_size_mismatch: expected {}x{}, actual {}x{}",
                expected.width(),
                expected.height(),
                actual.width(),
                actual.height()
            ),
        ));
    }
    if rows == 0 || columns == 0 {
        return Err(invalid("grid_empty: a breakdown needs at least one cell"));
    }
    if rows > expected.height() || columns > expected.width() {
        return Err(invalid(format!(
            "grid_finer_than_the_frame: {columns}x{rows} cells over {}x{} pixels",
            expected.width(),
            expected.height()
        )));
    }
    let coverage = match mask {
        Some(mask) => Some(mask.coverage(expected.width(), expected.height())?),
        None => None,
    };
    let edges = |span: u32, count: u32| -> Vec<u32> {
        let step = span / count;
        let mut edges: Vec<u32> = (0..count).map(|index| index * step).collect();
        edges.push(span);
        edges
    };
    let x_edges = edges(expected.width(), columns);
    let y_edges = edges(expected.height(), rows);
    let mut cells = Vec::new();
    cells
        .try_reserve_exact(rows as usize * columns as usize)
        .map_err(io::Error::other)?;
    let mut total_absolute_error = 0u64;
    for row in 0..rows {
        for column in 0..columns {
            let (y0, y1) = (
                *y_edges.get(row as usize).unwrap_or(&0),
                *y_edges.get(row as usize + 1).unwrap_or(&0),
            );
            let (x0, x1) = (
                *x_edges.get(column as usize).unwrap_or(&0),
                *x_edges.get(column as usize + 1).unwrap_or(&0),
            );
            let mut sum = 0u64;
            let mut measured = 0u64;
            let mut masked = 0u64;
            let mut max_error = 0u8;
            let mut differing = 0u64;
            for y in y0..y1 {
                for x in x0..x1 {
                    if coverage.as_ref().is_some_and(|c| c.is_masked(x, y)) {
                        masked += 1;
                        continue;
                    }
                    let (Some(left), Some(right)) = (expected.pixel(x, y), actual.pixel(x, y))
                    else {
                        return Err(invalid("grid_pixel_unreachable"));
                    };
                    measured += 1;
                    let mut worst = 0u8;
                    for channel in 0..3 {
                        let error = left[channel].abs_diff(right[channel]);
                        sum += u64::from(error);
                        worst = worst.max(error);
                    }
                    if worst != 0 {
                        differing += 1;
                    }
                    max_error = max_error.max(worst);
                }
            }
            total_absolute_error += sum;
            cells.push(GridCell {
                row,
                column,
                rect: [x0, y0, x1 - x0, y1 - y0],
                measured_pixels: measured,
                masked_pixels: masked,
                mae: if measured == 0 {
                    0.
                } else {
                    sum as f64 / (measured as f64 * 3.)
                },
                max_error,
                differing_pixels: differing,
                error_share: 0.,
            });
        }
    }
    for cell in &mut cells {
        cell.error_share = if total_absolute_error == 0 {
            0.
        } else {
            // Recover this cell's sum from its own mean rather than keeping a
            // second accumulator: mae * measured * 3 is exactly the sum above.
            (cell.mae * cell.measured_pixels as f64 * 3.) / total_absolute_error as f64
        };
    }
    Ok(GridBreakdown {
        rows,
        columns,
        width: expected.width(),
        height: expected.height(),
        total_absolute_error,
        cells,
    })
}

// -------------------------------------------------- excluded-content estimate

/// How [`estimate_excluded_regions`] turns a difference map into rectangles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExcludedContentOptions {
    /// A pixel counts as different when its maximum R/G/B error exceeds this.
    pub threshold: u8,
    /// Side of the square blocks the difference map is reduced to before
    /// components are found. Coarse on purpose: a rectangle is meant to name a
    /// missing object, not to trace its silhouette.
    pub block: u32,
    /// A block is hot when at least this many percent of its measured pixels
    /// are over `threshold`.
    pub block_coverage_percent: u32,
    /// Components smaller than this many blocks are dropped as noise.
    pub minimum_blocks: usize,
    /// Pixels added around each component's bounding box.
    pub margin: u32,
    /// A component whose bounding box covers more than this percent of the
    /// frame is **not** a rectangle of content: a difference that large is a
    /// property of the whole picture — lighting, ambient, framing — and
    /// excluding it would turn a global disagreement into a small number. Such
    /// components are reported separately and never become mask regions.
    pub maximum_frame_percent: u32,
}

impl Default for ExcludedContentOptions {
    fn default() -> Self {
        Self {
            threshold: 24,
            block: 8,
            block_coverage_percent: 50,
            minimum_blocks: 8,
            margin: 4,
            maximum_frame_percent: 25,
        }
    }
}

/// What [`estimate_excluded_regions`] found.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ExcludedContentEstimate {
    /// Rectangles small enough to be content rather than a global difference.
    pub regions: Vec<MaskRegion>,
    /// `[x, y, width, height]` of every component too large to be content.
    /// Their presence means the two pictures disagree across the frame.
    pub global: Vec<[u32; 4]>,
}

/// Bounding rectangles around the largest concentrations of difference.
///
/// This is a **diagnostic**: it says where the two pictures disagree most, and
/// the caller names what is there. Nothing here decides that a rectangle is
/// legitimate to exclude, and a comparison that uses these rectangles is only
/// meaningful beside the one that does not.
///
/// The result is deterministic: blocks are labelled in raster order, components
/// are eight-connected, and the rectangles are ordered by descending area and
/// then by position.
pub fn estimate_excluded_regions(
    expected: &Rgba8,
    actual: &Rgba8,
    mask: Option<&Mask>,
    options: &ExcludedContentOptions,
) -> io::Result<ExcludedContentEstimate> {
    if expected.width() != actual.width() || expected.height() != actual.height() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "image_size_mismatch: an excluded-content estimate compares one pair of frames",
        ));
    }
    if options.block == 0 || options.block_coverage_percent > 100 {
        return Err(invalid("excluded_content_options_invalid"));
    }
    let (width, height) = (expected.width(), expected.height());
    let coverage = match mask {
        Some(mask) => Some(mask.coverage(width, height)?),
        None => None,
    };
    let (columns, rows) = (
        width.div_ceil(options.block),
        height.div_ceil(options.block),
    );
    let mut hot = vec![false; rows as usize * columns as usize];
    for block_y in 0..rows {
        for block_x in 0..columns {
            let mut measured = 0u32;
            let mut over = 0u32;
            for y in block_y * options.block..((block_y + 1) * options.block).min(height) {
                for x in block_x * options.block..((block_x + 1) * options.block).min(width) {
                    if coverage.as_ref().is_some_and(|c| c.is_masked(x, y)) {
                        continue;
                    }
                    let (Some(left), Some(right)) = (expected.pixel(x, y), actual.pixel(x, y))
                    else {
                        continue;
                    };
                    measured += 1;
                    let worst = (0..3)
                        .map(|channel| left[channel].abs_diff(right[channel]))
                        .max()
                        .unwrap_or(0);
                    if worst > options.threshold {
                        over += 1;
                    }
                }
            }
            if measured != 0
                && over * 100 >= measured * options.block_coverage_percent
                && let Some(slot) =
                    hot.get_mut(block_y as usize * columns as usize + block_x as usize)
            {
                *slot = true;
            }
        }
    }
    // Eight-connected components over the block grid, flood-filled from the
    // first unvisited hot block in raster order.
    let mut visited = vec![false; hot.len()];
    let mut boxes: Vec<([u32; 4], usize)> = Vec::new();
    for start in 0..hot.len() {
        if !hot.get(start).copied().unwrap_or(false) || visited.get(start).copied().unwrap_or(true)
        {
            continue;
        }
        let mut stack = vec![start];
        if let Some(slot) = visited.get_mut(start) {
            *slot = true;
        }
        let (mut min_x, mut min_y, mut max_x, mut max_y) = (columns, rows, 0u32, 0u32);
        let mut size = 0usize;
        while let Some(index) = stack.pop() {
            let (bx, by) = (
                (index % columns as usize) as u32,
                (index / columns as usize) as u32,
            );
            size += 1;
            min_x = min_x.min(bx);
            min_y = min_y.min(by);
            max_x = max_x.max(bx);
            max_y = max_y.max(by);
            for dy in -1i64..=1 {
                for dx in -1i64..=1 {
                    let (nx, ny) = (i64::from(bx) + dx, i64::from(by) + dy);
                    if nx < 0 || ny < 0 || nx >= i64::from(columns) || ny >= i64::from(rows) {
                        continue;
                    }
                    let neighbour = ny as usize * columns as usize + nx as usize;
                    if hot.get(neighbour).copied().unwrap_or(false)
                        && !visited.get(neighbour).copied().unwrap_or(true)
                    {
                        if let Some(slot) = visited.get_mut(neighbour) {
                            *slot = true;
                        }
                        stack.push(neighbour);
                    }
                }
            }
        }
        if size < options.minimum_blocks {
            continue;
        }
        let x0 = (min_x * options.block).saturating_sub(options.margin);
        let y0 = (min_y * options.block).saturating_sub(options.margin);
        let x1 = (((max_x + 1) * options.block).saturating_add(options.margin)).min(width);
        let y1 = (((max_y + 1) * options.block).saturating_add(options.margin)).min(height);
        if x1 <= x0 || y1 <= y0 {
            continue;
        }
        boxes.push(([x0, y0, x1 - x0, y1 - y0], size));
    }
    boxes.sort_by(|a, b| {
        (b.0[2] * b.0[3])
            .cmp(&(a.0[2] * a.0[3]))
            .then_with(|| (a.0[1], a.0[0]).cmp(&(b.0[1], b.0[0])))
    });
    // A component covering most of the frame is a global disagreement, not an
    // object the console drew and this render did not. Naming it excluded
    // content would turn "the whole picture differs" into a small number.
    let frame = u64::from(width) * u64::from(height);
    let (large, boxes): (Vec<_>, Vec<_>) = boxes.into_iter().partition(|(rect, _)| {
        u64::from(rect[2]) * u64::from(rect[3]) * 100
            > frame * u64::from(options.maximum_frame_percent)
    });
    let mut global = Vec::new();
    global.try_reserve(large.len()).map_err(io::Error::other)?;
    global.extend(large.into_iter().map(|(rect, _)| rect));
    let mut regions = Vec::new();
    regions.try_reserve(boxes.len()).map_err(io::Error::other)?;
    for (index, (rect, size)) in boxes.iter().enumerate() {
        regions.push(MaskRegion {
            name: format!("excluded_content_{}", index + 1),
            frame: Some([width, height]),
            x: rect[0],
            y: rect[1],
            width: rect[2],
            height: rect[3],
            note: format!(
                "Estimated from the difference heatmap, not measured on the console: {size} \
                 {}x{} blocks in which more than {}% of the unmasked pixels differ by more than \
                 {} on a colour channel, plus a {}-pixel margin. Excluding it removes console \
                 content this render does not draw; it is not agreement.",
                options.block,
                options.block,
                options.block_coverage_percent,
                options.threshold,
                options.margin
            ),
        });
    }
    Ok(ExcludedContentEstimate { regions, global })
}

/// The absolute R/G/B error inside a set of regions, and the whole frame's, over
/// the pixels a mask leaves measured.
///
/// The ratio is what a report should quote as an excluded-content share: how
/// much of the disagreement the rectangles account for.
pub fn error_inside(
    expected: &Rgba8,
    actual: &Rgba8,
    mask: Option<&Mask>,
    regions: &[MaskRegion],
) -> io::Result<(u64, u64)> {
    let (width, height) = (expected.width(), expected.height());
    if width != actual.width() || height != actual.height() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "image_size_mismatch",
        ));
    }
    let coverage = match mask {
        Some(mask) => Some(mask.coverage(width, height)?),
        None => None,
    };
    let (mut inside, mut total) = (0u64, 0u64);
    for y in 0..height {
        for x in 0..width {
            if coverage.as_ref().is_some_and(|c| c.is_masked(x, y)) {
                continue;
            }
            let (Some(left), Some(right)) = (expected.pixel(x, y), actual.pixel(x, y)) else {
                continue;
            };
            let error: u64 = (0..3)
                .map(|channel| u64::from(left[channel].abs_diff(right[channel])))
                .sum();
            total += error;
            if regions
                .iter()
                .any(|region| region.applies_to(width, height) && region.contains(x, y))
            {
                inside += error;
            }
        }
    }
    Ok((inside, total))
}

// -------------------------------------------------------------- the report

/// One named cause of a difference, with whatever share of it could be measured.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AttributedDifference {
    /// A short stable code, e.g. `content.characters-missing`.
    pub code: String,
    /// What the cause is, in one line.
    pub summary: String,
    /// The evidence for naming it — an address, a report row, a measurement.
    pub evidence: String,
    /// Share `0..=1` of the frame's absolute error this cause accounts for, when
    /// it could be separated. `null` means the cause is named but its share was
    /// not measured, which is not the same as zero.
    pub error_share: Option<f64>,
}

/// One image written by a console comparison.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FrameRecord {
    pub path: String,
    pub width: u32,
    pub height: u32,
    pub pixels_sha256: String,
}

impl FrameRecord {
    pub fn new(path: &std::path::Path, image: &Rgba8) -> Self {
        Self {
            path: path.display().to_string(),
            width: image.width(),
            height: image.height(),
            pixels_sha256: image.pixels_sha256(),
        }
    }
}

/// The whole result of comparing one Rust render against one console frame.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConsoleCompareReport {
    pub schema: String,
    /// The savestate stem, e.g. `1 - Map6`.
    pub savestate: String,
    pub map_id: u32,
    pub map_file_number: u32,

    pub world_clock_ticks: u64,

    pub day_frame: f64,
    /// Where the day frame came from, stated rather than assumed.
    pub day_frame_source: String,
    pub backend: String,
    pub adapter: String,
    pub driver: Option<String>,
    /// The GS draw target the scene was rendered at.
    pub draw_target: [u32; 2],

    pub xyoffset: [f32; 2],
    /// `SCISSOR` as `[x0, x1, y0, y1]`, inclusive.
    pub scissor: [u16; 4],
    /// Sample count the draw target was rendered at. The GS has no MSAA, so
    /// this is 1 and the capture is deliberately not the 1280x720 4x gate
    /// configuration.
    pub sample_count: u32,
    pub blit: BlitGeometry,
    pub console_frame: FrameRecord,
    pub rust_frame: FrameRecord,
    pub rust_draw_target: FrameRecord,
    /// The comparison with the debug-HUD mask alone. This is the honest number.
    pub hud_masked: ComparisonReport,
    /// The same comparison with the estimated console-only content excluded as
    /// well. Not agreement: the excluded rectangles are listed below.
    pub content_masked: Option<ComparisonReport>,
    /// The rectangles `content_masked` additionally excluded.
    pub excluded_regions: Vec<MaskRegion>,
    /// Difference components too large to be content, `[x, y, width, height]`.
    /// A non-empty list means the two pictures disagree across the frame, so
    /// nothing was excluded on their account.
    #[serde(default)]
    pub global_difference: Vec<[u32; 4]>,
    /// Share `0..=1` of the HUD-masked absolute error that fell inside them.
    pub excluded_error_share: f64,
    /// Share `0..=1` of the HUD-measured pixels they cover.
    pub excluded_pixel_share: f64,
    pub grid: GridBreakdown,
    pub attributed: Vec<AttributedDifference>,
    /// Every reduction the renderer declared for this scene.
    pub reduced_effects: Vec<String>,
    pub notes: Vec<String>,
}

impl ConsoleCompareReport {
    /// Write the report as pretty JSON, never overwriting.
    pub fn save(&self, path: &std::path::Path) -> io::Result<()> {
        let bytes = serde_json::to_vec_pretty(self).map_err(io::Error::other)?;
        let mut file = std::fs::File::create_new(path).map_err(|error| {
            io::Error::new(error.kind(), format!("{}: {error}", path.display()))
        })?;
        io::Write::write_all(&mut file, &bytes)?;
        io::Write::write_all(&mut file, b"\n")
    }

    pub fn load(path: &std::path::Path) -> io::Result<Self> {
        let bytes = std::fs::read(path).map_err(|error| {
            io::Error::new(error.kind(), format!("{}: {error}", path.display()))
        })?;
        serde_json::from_slice(&bytes)
            .map_err(|error| invalid(format!("{}: {error}", path.display())))
    }
}

#[cfg(test)]
#[path = "../tests/unit/console/tests.rs"]
mod tests;
