use serde::{Deserialize, Serialize};
use std::{io, path::Path};

/// Identifies the mask file shape for consumers; bump on any incompatible
/// change.
pub const MASK_SCHEMA: &str = "lycoris.image.mask.v1";

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

/// One excluded rectangle, in pixel coordinates of the frame it was measured on.
///
/// `x`/`y` are the inclusive top-left pixel; `width`/`height` are counts, so the
/// rectangle covers `x..x + width` by `y..y + height`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaskRegion {
    pub name: String,
    /// `[width, height]` of the frame this rectangle was measured on. A region
    /// is applied only to an image of exactly that size. `null` applies it to
    /// any size, which is only honest for a rectangle that was not measured
    /// against a particular picture.
    #[serde(default)]
    pub frame: Option<[u32; 2]>,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    /// What is inside the rectangle and why it is excluded.
    pub note: String,
}

impl MaskRegion {
    /// True when this region was measured for an image of this size.
    pub fn applies_to(&self, width: u32, height: u32) -> bool {
        match self.frame {
            None => true,
            Some([w, h]) => w == width && h == height,
        }
    }
    /// Pixels the rectangle covers, before any clipping or overlap.
    pub fn pixels(&self) -> u64 {
        u64::from(self.width) * u64::from(self.height)
    }
    pub fn contains(&self, x: u32, y: u32) -> bool {
        x >= self.x && y >= self.y && x - self.x < self.width && y - self.y < self.height
    }
    fn check(&self) -> io::Result<()> {
        if self.width == 0 || self.height == 0 {
            return Err(invalid(format!(
                "mask_region_empty: {:?} is {}x{} and excludes nothing",
                self.name, self.width, self.height
            )));
        }
        let Some(right) = self.x.checked_add(self.width) else {
            return Err(invalid(format!(
                "mask_region_overflow: {:?} x {} + width {}",
                self.name, self.x, self.width
            )));
        };
        let Some(bottom) = self.y.checked_add(self.height) else {
            return Err(invalid(format!(
                "mask_region_overflow: {:?} y {} + height {}",
                self.name, self.y, self.height
            )));
        };
        if let Some([w, h]) = self.frame
            && (right > w || bottom > h)
        {
            return Err(invalid(format!(
                "mask_region_outside_frame: {:?} covers {}..{} x {}..{} but was measured on a \
                 {w}x{h} frame",
                self.name, self.x, right, self.y, bottom
            )));
        }
        Ok(())
    }
}

/// A named set of exclusion rectangles.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mask {
    pub schema: String,
    /// What this mask is for, in the file itself rather than only in a document.
    pub note: String,
    pub regions: Vec<MaskRegion>,
}

impl Mask {
    /// Build a mask in memory, checking every rectangle.
    pub fn new(note: impl Into<String>, regions: Vec<MaskRegion>) -> io::Result<Self> {
        let mask = Self {
            schema: MASK_SCHEMA.to_owned(),
            note: note.into(),
            regions,
        };
        mask.check()?;
        Ok(mask)
    }

    fn check(&self) -> io::Result<()> {
        if self.schema != MASK_SCHEMA {
            return Err(invalid(format!(
                "mask_schema_unknown: {:?}, expected {MASK_SCHEMA:?}",
                self.schema
            )));
        }
        if self.regions.is_empty() {
            return Err(invalid(
                "mask_empty: a mask with no regions excludes nothing and is not a mask",
            ));
        }
        for region in &self.regions {
            region.check()?;
        }
        Ok(())
    }

    /// Parse mask JSON.
    pub fn parse(bytes: &[u8]) -> io::Result<Self> {
        let mask: Self = serde_json::from_slice(bytes)
            .map_err(|error| invalid(format!("mask is not valid JSON for this schema: {error}")))?;
        mask.check()?;
        Ok(mask)
    }

    /// Read a mask JSON file.
    pub fn load(path: &Path) -> io::Result<Self> {
        let bytes = std::fs::read(path).map_err(|error| {
            io::Error::new(error.kind(), format!("{}: {error}", path.display()))
        })?;
        Self::parse(&bytes)
            .map_err(|error| io::Error::new(error.kind(), format!("{}: {error}", path.display())))
    }

    /// Write the mask as pretty JSON. Never overwrites, for the reason
    /// [`crate::image::Rgba8::save`] does not: a mask a second run replaced is
    /// a comparison whose exclusions are not the ones its report names.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        self.check()?;
        let bytes = serde_json::to_vec_pretty(self).map_err(io::Error::other)?;
        let mut file = std::fs::File::create_new(path).map_err(|error| {
            io::Error::new(error.kind(), format!("{}: {error}", path.display()))
        })?;
        io::Write::write_all(&mut file, &bytes)?;
        io::Write::write_all(&mut file, b"\n")
    }

    /// The frame sizes this mask carries regions for, in first-seen order.
    pub fn frame_sizes(&self) -> Vec<[u32; 2]> {
        let mut sizes: Vec<[u32; 2]> = Vec::new();
        for region in &self.regions {
            if let Some(size) = region.frame
                && !sizes.contains(&size)
            {
                sizes.push(size);
            }
        }
        sizes
    }

    /// The regions measured for an image of this size.
    pub fn applicable(&self, width: u32, height: u32) -> Vec<&MaskRegion> {
        self.regions
            .iter()
            .filter(|region| region.applies_to(width, height))
            .collect()
    }

    /// Resolve the mask against one image size.
    ///
    /// Fails when no region was measured for this size: a mask that quietly
    /// excludes nothing would report a full-coverage comparison that is not one.
    pub fn coverage(&self, width: u32, height: u32) -> io::Result<Coverage> {
        self.check()?;
        let applicable = self.applicable(width, height);
        if applicable.is_empty() {
            return Err(invalid(format!(
                "mask_not_measured_for_size: this mask carries regions for {:?} and none for \
                 {width}x{height}; a mask is never scaled between frame sizes",
                self.frame_sizes()
            )));
        }
        let count = usize::try_from(u64::from(width) * u64::from(height))
            .map_err(|_| io::Error::other("mask_coverage_too_large"))?;
        let mut excluded = Vec::new();
        excluded
            .try_reserve_exact(count)
            .map_err(|error| io::Error::other(format!("mask_allocation_failed: {error}")))?;
        excluded.resize(count, false);
        let mut regions = Vec::new();
        for region in &applicable {
            let mut covered = 0u64;
            for y in region.y..region.y.saturating_add(region.height).min(height) {
                for x in region.x..region.x.saturating_add(region.width).min(width) {
                    let index = y as usize * width as usize + x as usize;
                    if let Some(slot) = excluded.get_mut(index) {
                        *slot = true;
                        covered += 1;
                    }
                }
            }
            regions.push(RegionCoverage {
                name: region.name.clone(),
                pixels: covered,
            });
        }
        let masked_pixels = excluded.iter().filter(|flag| **flag).count() as u64;
        if masked_pixels >= u64::from(width) * u64::from(height) {
            return Err(invalid(format!(
                "mask_excludes_everything: {masked_pixels} of {} pixels at {width}x{height}, so \
                 there is nothing left to measure",
                u64::from(width) * u64::from(height)
            )));
        }
        Ok(Coverage {
            width,
            height,
            excluded,
            masked_pixels,
            regions,
        })
    }
}

/// One region's clipped pixel count. Regions may overlap, so these sum to at
/// least [`Coverage::masked_pixels`], which counts distinct pixels.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegionCoverage {
    pub name: String,
    pub pixels: u64,
}

/// A mask resolved against one image size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Coverage {
    width: u32,
    height: u32,
    excluded: Vec<bool>,
    masked_pixels: u64,
    regions: Vec<RegionCoverage>,
}

impl Coverage {
    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }
    /// Distinct pixels excluded, with overlaps counted once.
    pub fn masked_pixels(&self) -> u64 {
        self.masked_pixels
    }
    /// Pixels the comparison measures.
    pub fn measured_pixels(&self) -> u64 {
        (u64::from(self.width) * u64::from(self.height)).saturating_sub(self.masked_pixels)
    }
    pub fn regions(&self) -> &[RegionCoverage] {
        &self.regions
    }
    /// True when this pixel is excluded. Out-of-range coordinates are not
    /// excluded, because they are not part of the image at all.
    pub fn is_masked(&self, x: u32, y: u32) -> bool {
        if x >= self.width || y >= self.height {
            return false;
        }
        self.excluded
            .get(y as usize * self.width as usize + x as usize)
            .copied()
            .unwrap_or(false)
    }
    /// Row-major exclusion flags, one per pixel.
    pub fn flags(&self) -> &[bool] {
        &self.excluded
    }
}

#[cfg(test)]
#[path = "../tests/unit/mask/tests.rs"]
mod tests;
