//! Capture metadata used to validate image comparisons.
//!
//! Eligible captures record their dimensions, sample count, backend, adapter,
//! and any reductions in rendering effects. Source packages are identified by
//! content hash so a changed input cannot reuse a stale comparison.
use lycoris_core::GameBuild;
use serde::{Deserialize, Serialize};
use std::{io, path::Path};

/// Identifies the report shape for consumers; bump on any incompatible change.
pub const CAPTURE_SCHEMA: &str = "lycoris.capture.v1";
/// The required configuration for matched image comparisons.
pub const GATE_WIDTH: u32 = 1280;
pub const GATE_HEIGHT: u32 = 720;
pub const GATE_SAMPLE_COUNT: u32 = 4;

/// The inspection camera a capture was taken with. Degrees and a linear zoom
/// factor, matching the app's own camera; recorded so a later capture can be
/// reproduced rather than approximately re-aimed.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CaptureCamera {
    pub yaw: f32,
    pub pitch: f32,
    pub zoom: f32,
}

/// Everything needed to say what a PNG is and whether it may back a gate.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CaptureReport {
    pub schema: String,
    /// wgpu backend actually used, e.g. `Dx12` or `Vulkan`.
    pub backend: String,
    /// Adapter name as the driver reports it.
    pub adapter: String,
    /// Driver and driver version, when the backend supplies them.
    pub driver: Option<String>,
    pub width: u32,
    pub height: u32,
    /// Sample count the offscreen target was actually created with. A request
    /// that could not be honoured fails the capture; it is never lowered here.
    pub sample_count: u32,
    /// Source root the model was read from.
    pub source: String,
    /// SHA-256 over the canonical JSON of the source revision record. Provenance
    /// only — the revision carries timestamps, so it is not a cache key.
    pub source_revision_sha256: String,
    pub build: GameBuild,
    /// VFS address of the captured model.
    pub model: String,
    /// SHA-256 of the model package bytes. This is the content-addressed
    /// identity a cache may key on.
    pub model_package_sha256: String,
    pub camera: CaptureCamera,
    pub timestamp_unix_seconds: u64,
    /// The same instant rendered as RFC 3339 UTC, for a human reading the file.
    pub timestamp_utc: String,
    pub png_path: String,
    pub png_bytes: u64,
    pub png_sha256: String,
    /// Named effects, passes or sample counts that were reduced to obtain this
    /// picture. Must be empty for a gate-eligible capture.
    pub reduced_effects: Vec<String>,
    /// Free-form provenance the report should carry but that no field above
    /// covers, such as the incompleteness of the current inspection path.
    pub notes: Vec<String>,
}

impl CaptureReport {
    /// Reasons this capture may not back an image comparison gate. Empty means eligible.
    ///
    /// Eligibility is about the capture's configuration only. It says nothing
    /// about whether the picture is correct — that is the comparison's job.
    pub fn gate_eligibility(&self) -> Vec<String> {
        let mut reasons = Vec::new();
        if self.schema != CAPTURE_SCHEMA {
            reasons.push(format!(
                "capture schema is {:?}, expected {CAPTURE_SCHEMA:?}",
                self.schema
            ));
        }
        if self.width != GATE_WIDTH || self.height != GATE_HEIGHT {
            reasons.push(format!(
                "capture is {}x{}; the required capture configuration is {GATE_WIDTH}x{GATE_HEIGHT}",
                self.width, self.height
            ));
        }
        if self.sample_count != GATE_SAMPLE_COUNT {
            reasons.push(format!(
                "capture used {}x MSAA; the required capture configuration is {GATE_SAMPLE_COUNT}x and a reduced sample count is not accepted",
                self.sample_count
            ));
        }
        for reduction in &self.reduced_effects {
            reasons.push(format!(
                "capture declares a reduced effect: {reduction}; the plan forbids silently reducing effects or sample count"
            ));
        }
        if self.png_sha256.len() != 64 {
            reasons.push(
                "capture does not carry a SHA-256 of its PNG, so the picture is unidentified"
                    .to_owned(),
            );
        }
        if self.model_package_sha256.len() != 64 {
            reasons.push(
                "capture does not carry a content hash of its model package, so it cannot be matched to a fixture".to_owned(),
            );
        }
        reasons
    }

    /// True when nothing disqualifies the capture's configuration.
    pub fn gate_eligible(&self) -> bool {
        self.gate_eligibility().is_empty()
    }

    /// Read a capture report from JSON.
    pub fn load(path: &Path) -> io::Result<Self> {
        let bytes = std::fs::read(path).map_err(|error| {
            io::Error::new(error.kind(), format!("{}: {error}", path.display()))
        })?;
        serde_json::from_slice(&bytes).map_err(|error| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{}: capture report is not valid: {error}", path.display()),
            )
        })
    }

    /// Write a capture report as pretty JSON. Never overwrites, for the same
    /// reason the PNG writer does not.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let json = serde_json::to_vec_pretty(self).map_err(io::Error::other)?;
        let file = std::fs::File::create_new(path).map_err(|error| {
            io::Error::new(error.kind(), format!("{}: {error}", path.display()))
        })?;
        let mut writer = io::BufWriter::new(file);
        io::Write::write_all(&mut writer, &json)?;
        io::Write::write_all(&mut writer, b"\n")?;
        io::Write::flush(&mut writer)
    }
}

/// SHA-256 over the canonical JSON of a provenance record, so a producer can
/// summarise a structure this crate does not need to know the shape of.
pub fn provenance_sha256<T: Serialize>(value: &T) -> io::Result<String> {
    let json = serde_json::to_vec(value).map_err(io::Error::other)?;
    Ok(lycoris_core::sha256::Sha256::digest_hex(&json))
}

/// Seconds since the Unix epoch, or an error rather than a silent zero.
pub fn now_unix_seconds() -> io::Result<u64> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .map_err(|error| io::Error::other(format!("system clock is before the epoch: {error}")))
}

/// Render Unix seconds as RFC 3339 UTC. Proleptic Gregorian civil-from-days,
/// with no leap-second handling because the input has none either.
pub fn rfc3339_utc(seconds: u64) -> String {
    let days = (seconds / 86_400) as i64;
    let time = seconds % 86_400;
    // Howard Hinnant's civil_from_days, shifted to a March-based year.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = if month <= 2 { year + 1 } else { year };
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        time / 3600,
        (time % 3600) / 60,
        time % 60
    )
}

#[cfg(test)]
#[path = "../tests/unit/capture/tests.rs"]
mod tests;
