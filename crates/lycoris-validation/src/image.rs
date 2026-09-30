use crate::mask::Mask;
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{self, BufWriter},
    path::Path,
};

/// Channel order used by every report in this module.
pub const CHANNELS: [&str; 4] = ["r", "g", "b", "a"];
/// Per-pixel thresholds counted by default, in maximum RGB channel error.
pub const DEFAULT_PIXEL_THRESHOLDS: [u8; 6] = [0, 1, 2, 4, 8, 16];
/// Guard against a malformed or hostile PNG header claiming an enormous image.
const MAX_PIXELS: u64 = 64 * 1024 * 1024;
/// Identifies the report shape for consumers; bump on any incompatible change.
pub const COMPARISON_SCHEMA: &str = "lycoris.image.comparison.v1";

/// An 8-bit RGBA image. `pixels` is exactly `width * height * 4` bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rgba8 {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

impl Rgba8 {
    /// Take ownership of pixel bytes, refusing any length that is not exactly
    /// `width * height * 4`.
    pub fn new(width: u32, height: u32, pixels: Vec<u8>) -> io::Result<Self> {
        let expected = Self::byte_length(width, height)?;
        if pixels.len() != expected {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "image_length_mismatch: {width}x{height} RGBA8 needs {expected} bytes, got {}",
                    pixels.len()
                ),
            ));
        }
        Ok(Self {
            width,
            height,
            pixels,
        })
    }

    /// A uniform image, used by fixtures and as a comparison base.
    pub fn filled(width: u32, height: u32, colour: [u8; 4]) -> io::Result<Self> {
        let length = Self::byte_length(width, height)?;
        let mut pixels = Vec::new();
        pixels
            .try_reserve_exact(length)
            .map_err(|error| io::Error::other(format!("image_allocation_failed: {error}")))?;
        for _ in 0..length / 4 {
            pixels.extend_from_slice(&colour);
        }
        Self::new(width, height, pixels)
    }

    fn byte_length(width: u32, height: u32) -> io::Result<usize> {
        if width == 0 || height == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("image_empty: {width}x{height} has no pixels"),
            ));
        }
        let pixels = u64::from(width) * u64::from(height);
        if pixels > MAX_PIXELS {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("image_too_large: {width}x{height} exceeds the {MAX_PIXELS}-pixel limit"),
            ));
        }
        usize::try_from(pixels * 4)
            .map_err(|_| io::Error::other("image_too_large: byte length does not fit in usize"))
    }

    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }
    /// Number of pixels, not bytes.
    pub fn pixel_count(&self) -> u64 {
        u64::from(self.width) * u64::from(self.height)
    }
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }
    /// One pixel's RGBA, or `None` when the coordinate is outside the image.
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let index = (y as usize * self.width as usize + x as usize) * 4;
        self.pixels.get(index..index + 4)?.try_into().ok()
    }
    /// Overwrite one pixel. Returns an error rather than silently ignoring an
    /// out-of-range coordinate.
    pub fn set_pixel(&mut self, x: u32, y: u32, colour: [u8; 4]) -> io::Result<()> {
        if x >= self.width || y >= self.height {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "pixel_out_of_range: ({x}, {y}) outside {}x{}",
                    self.width, self.height
                ),
            ));
        }
        let index = (y as usize * self.width as usize + x as usize) * 4;
        let Some(slot) = self.pixels.get_mut(index..index + 4) else {
            return Err(io::Error::other("pixel_index_unreachable"));
        };
        slot.copy_from_slice(&colour);
        Ok(())
    }

    /// SHA-256 of the raw RGBA bytes. Stable across PNG encoder differences,
    /// which makes it the identity a cache may be keyed on — never a file mtime.
    pub fn pixels_sha256(&self) -> String {
        lycoris_core::sha256::Sha256::digest_hex(&self.pixels)
    }

    /// Decode PNG bytes to RGBA8. Palette and `tRNS` inputs are expanded; a
    /// grayscale or 16-bit source that does not normalize to RGBA8 is refused by
    /// name rather than reinterpreted.
    pub fn decode(bytes: &[u8]) -> io::Result<Self> {
        let mut decoder = png::Decoder::new(io::Cursor::new(bytes));
        decoder.set_transformations(
            png::Transformations::EXPAND
                | png::Transformations::STRIP_16
                | png::Transformations::ALPHA,
        );
        let mut reader = decoder
            .read_info()
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, format!("png: {error}")))?;
        let size = reader
            .output_buffer_size()
            .ok_or_else(|| io::Error::other("png_output_size_unavailable"))?;
        let mut buffer = Vec::new();
        buffer
            .try_reserve_exact(size)
            .map_err(|error| io::Error::other(format!("image_allocation_failed: {error}")))?;
        buffer.resize(size, 0);
        let info = reader
            .next_frame(&mut buffer)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, format!("png: {error}")))?;
        if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "png_not_rgba8: decoded as {:?}/{:?}; comparison inputs must be 8-bit RGBA",
                    info.color_type, info.bit_depth
                ),
            ));
        }
        buffer.truncate(info.buffer_size());
        Self::new(info.width, info.height, buffer)
    }

    /// Read a PNG file as RGBA8.
    pub fn load(path: &Path) -> io::Result<Self> {
        let bytes = std::fs::read(path).map_err(|error| {
            io::Error::new(error.kind(), format!("{}: {error}", path.display()))
        })?;
        Self::decode(&bytes)
            .map_err(|error| io::Error::new(error.kind(), format!("{}: {error}", path.display())))
    }

    /// Encode as an 8-bit RGBA PNG.
    pub fn encode(&self) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut bytes, self.width, self.height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder
                .write_header()
                .map_err(|error| io::Error::other(format!("png: {error}")))?;
            writer
                .write_image_data(&self.pixels)
                .map_err(|error| io::Error::other(format!("png: {error}")))?;
            writer
                .finish()
                .map_err(|error| io::Error::other(format!("png: {error}")))?;
        }
        Ok(bytes)
    }

    /// Write a new PNG file. Never overwrites: a harness output path is
    /// per-invocation, so a collision means two runs are sharing a destination
    /// and one of them would read the other's picture.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let bytes = self.encode()?;
        let file = File::create_new(path).map_err(|error| {
            io::Error::new(error.kind(), format!("{}: {error}", path.display()))
        })?;
        let mut writer = BufWriter::new(file);
        io::Write::write_all(&mut writer, &bytes)?;
        io::Write::flush(&mut writer)
    }
}

/// One channel's error statistics across the whole image.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChannelError {
    pub channel: String,
    /// Mean absolute error over every pixel of this channel.
    pub mae: f64,
    /// Nearest-rank 99th percentile of the absolute error.
    pub p99: u8,
    /// Largest absolute error seen in this channel.
    pub max: u8,
    /// Pixels whose value differs at all in this channel.
    pub differing_pixels: u64,
}

/// Pixels whose maximum RGB channel error is strictly greater than `over`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThresholdCount {
    pub over: u8,
    pub pixels: u64,
}

/// One mask region's contribution to the excluded area.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaskedRegionCount {
    pub name: String,
    pub pixels: u64,
}

/// The machine-readable result of comparing two images.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ComparisonReport {
    pub schema: String,
    pub width: u32,
    pub height: u32,
    /// Pixels in the image. Every metric below is taken over
    /// `pixels - masked_pixels` of them.
    pub pixels: u64,
    /// Pixels excluded by a mask, counted once each however many regions cover
    /// them. Absent in a report written before masks existed, which measured
    /// every pixel; zero means the same thing.
    #[serde(default)]
    pub masked_pixels: u64,
    /// Per-region excluded pixel counts, clipped to the image. Regions may
    /// overlap, so these sum to at least `masked_pixels`.
    #[serde(default)]
    pub mask_regions: Vec<MaskedRegionCount>,
    /// The mask's own note, carried so the report says why pixels were dropped.
    #[serde(default)]
    pub mask_note: Option<String>,
    /// Which channels the aggregate `mae`, `p99` and `max_error` cover.
    pub metric_channels: String,
    /// Mean absolute error over all R, G and B samples.
    pub mae: f64,
    /// Nearest-rank 99th percentile over all R, G and B absolute errors.
    pub p99: u8,
    /// Largest R, G or B absolute error anywhere in the image.
    pub max_error: u8,
    /// Pixels differing in any of the four channels.
    pub differing_pixels: u64,
    /// Pixel counts above each threshold, by maximum RGB channel error.
    pub pixels_over: Vec<ThresholdCount>,
    /// R, G, B and A measured separately.
    pub channels: Vec<ChannelError>,
    pub identical: bool,
    pub expected_pixels_sha256: String,
    pub actual_pixels_sha256: String,
    pub expected_path: Option<String>,
    pub actual_path: Option<String>,
}

/// Nearest-rank percentile over an exact error histogram: the smallest error
/// `e` for which at least `fraction` of the samples are `<= e`. Integer
/// arithmetic only, so the answer does not depend on a float rounding mode.
fn percentile(histogram: &[u64; 256], total: u64, numerator: u64, denominator: u64) -> u8 {
    if total == 0 {
        return 0;
    }
    let rank = total.saturating_mul(numerator).div_ceil(denominator).max(1);
    let mut seen = 0u64;
    for (error, count) in histogram.iter().enumerate() {
        seen = seen.saturating_add(*count);
        if seen >= rank {
            return u8::try_from(error).unwrap_or(u8::MAX);
        }
    }
    u8::MAX
}

/// Compare two images of identical dimensions.
///
/// A size mismatch is an error, not a rescale: the plan's tolerances describe
/// matched fixtures, and comparing a resampled picture would measure the
/// resampler.
pub fn compare(expected: &Rgba8, actual: &Rgba8) -> io::Result<ComparisonReport> {
    compare_with_thresholds(expected, actual, &DEFAULT_PIXEL_THRESHOLDS)
}

/// `compare` excluding the mask's rectangles from every metric.
///
/// The excluded pixels are counted in the report. The mask must carry regions
/// measured for this image's size; it is never scaled to fit, for the same
/// reason the images are not.
pub fn compare_with_mask(
    expected: &Rgba8,
    actual: &Rgba8,
    mask: &Mask,
) -> io::Result<ComparisonReport> {
    compare_masked(expected, actual, &DEFAULT_PIXEL_THRESHOLDS, Some(mask))
}

/// `compare` with an explicit threshold list for the per-pixel counts.
pub fn compare_with_thresholds(
    expected: &Rgba8,
    actual: &Rgba8,
    thresholds: &[u8],
) -> io::Result<ComparisonReport> {
    compare_masked(expected, actual, thresholds, None)
}

/// `compare_with_thresholds` with an optional exclusion mask.
pub fn compare_masked(
    expected: &Rgba8,
    actual: &Rgba8,
    thresholds: &[u8],
    mask: Option<&Mask>,
) -> io::Result<ComparisonReport> {
    if expected.width != actual.width || expected.height != actual.height {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "image_size_mismatch: expected {}x{}, actual {}x{}; matched fixtures are never resampled to compare",
                expected.width, expected.height, actual.width, actual.height
            ),
        ));
    }
    let coverage = match mask {
        Some(mask) => Some(mask.coverage(expected.width, expected.height)?),
        None => None,
    };
    let masked_pixels = coverage.as_ref().map_or(0, |c| c.masked_pixels());
    let mask_regions = coverage.as_ref().map_or_else(Vec::new, |c| {
        c.regions()
            .iter()
            .map(|region| MaskedRegionCount {
                name: region.name.clone(),
                pixels: region.pixels,
            })
            .collect()
    });
    let excluded = coverage.as_ref().map(|c| c.flags());

    let mut histograms = [[0u64; 256]; 4];
    let mut sums = [0u64; 4];
    let mut differing_pixels = 0u64;
    let mut rgb_histogram = [0u64; 256];
    let mut over = vec![0u64; thresholds.len()];
    for (index, (left, right)) in expected
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .zip(actual.pixels.as_chunks::<4>().0)
        .enumerate()
    {
        if excluded.is_some_and(|flags| flags.get(index).copied().unwrap_or(false)) {
            continue;
        }
        let mut worst_rgb = 0u8;
        let mut any = false;
        for channel in 0..4 {
            let error = left[channel].abs_diff(right[channel]);
            histograms[channel][usize::from(error)] += 1;
            sums[channel] += u64::from(error);
            if error != 0 {
                any = true;
                if channel < 3 {
                    worst_rgb = worst_rgb.max(error);
                }
            }
        }
        if any {
            differing_pixels += 1;
        }
        rgb_histogram[usize::from(worst_rgb)] += 1;
        for (slot, threshold) in over.iter_mut().zip(thresholds) {
            if worst_rgb > *threshold {
                *slot += 1;
            }
        }
    }
    let pixels = expected.pixel_count();
    let measured = pixels.saturating_sub(masked_pixels);
    let channels = (0..4)
        .map(|channel| ChannelError {
            channel: CHANNELS.get(channel).copied().unwrap_or("?").to_owned(),
            mae: sums[channel] as f64 / measured as f64,
            p99: percentile(&histograms[channel], measured, 99, 100),
            max: histograms[channel]
                .iter()
                .rposition(|count| *count != 0)
                .and_then(|error| u8::try_from(error).ok())
                .unwrap_or(0),
            differing_pixels: measured.saturating_sub(histograms[channel][0]),
        })
        .collect::<Vec<_>>();
    // Aggregate over the R, G and B samples pooled together, which is what the
    // plan's single MAE and p99 figures describe.
    let mut pooled = [0u64; 256];
    for histogram in histograms.iter().take(3) {
        for (slot, count) in pooled.iter_mut().zip(histogram.iter()) {
            *slot += *count;
        }
    }
    let pooled_total = measured * 3;
    let mae = (sums[0] + sums[1] + sums[2]) as f64 / pooled_total as f64;
    let max_error = pooled
        .iter()
        .rposition(|count| *count != 0)
        .and_then(|error| u8::try_from(error).ok())
        .unwrap_or(0);
    Ok(ComparisonReport {
        schema: COMPARISON_SCHEMA.to_owned(),
        width: expected.width,
        height: expected.height,
        pixels,
        masked_pixels,
        mask_regions,
        mask_note: mask.map(|mask| mask.note.clone()),
        metric_channels: "rgb".to_owned(),
        mae,
        p99: percentile(&pooled, pooled_total, 99, 100),
        max_error,
        differing_pixels,
        pixels_over: thresholds
            .iter()
            .zip(over)
            .map(|(over, pixels)| ThresholdCount {
                over: *over,
                pixels,
            })
            .collect(),
        channels,
        identical: differing_pixels == 0,
        expected_pixels_sha256: expected.pixels_sha256(),
        actual_pixels_sha256: actual.pixels_sha256(),
        expected_path: None,
        actual_path: None,
    })
}

/// Error heatmap. Each pixel encodes its maximum RGB channel error `e`:
///
/// - `e == 0` — black, opaque.
/// - `1 <= e <= tolerance` — blue, `64 + 48 * e` saturating: a visible but
///   clearly in-tolerance difference.
/// - `e > tolerance` — red, `96 + 8 * (e - tolerance)` saturating.
///
/// Red therefore means "over the p99 channel tolerance at this pixel", which is
/// the question a reader of the heatmap actually has. Alpha differences are not
/// drawn; they are in the per-channel report.
pub fn heatmap(expected: &Rgba8, actual: &Rgba8, tolerance: u8) -> io::Result<Rgba8> {
    if expected.width != actual.width || expected.height != actual.height {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "image_size_mismatch: expected {}x{}, actual {}x{}",
                expected.width, expected.height, actual.width, actual.height
            ),
        ));
    }
    let mut pixels = Vec::new();
    pixels
        .try_reserve_exact(expected.pixels.len())
        .map_err(|error| io::Error::other(format!("image_allocation_failed: {error}")))?;
    for (left, right) in expected
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .zip(actual.pixels.as_chunks::<4>().0)
    {
        let error = (0..3)
            .map(|channel| left[channel].abs_diff(right[channel]))
            .max()
            .unwrap_or(0);
        let colour = if error == 0 {
            [0, 0, 0, 255]
        } else if error <= tolerance {
            [0, 0, 64u8.saturating_add(error.saturating_mul(48)), 255]
        } else {
            [
                96u8.saturating_add(error.saturating_sub(tolerance).saturating_mul(8)),
                0,
                0,
                255,
            ]
        };
        pixels.extend_from_slice(&colour);
    }
    Rgba8::new(expected.width, expected.height, pixels)
}

#[cfg(test)]
#[path = "../tests/unit/image/tests.rs"]
mod tests;
