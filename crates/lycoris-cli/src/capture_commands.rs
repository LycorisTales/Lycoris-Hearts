use lycoris_validation::{
    capture::CaptureReport,
    console::ConsoleCompareReport,
    gate::{self, GateInputs},
    image,
    mask::Mask,
};
use std::{io, path::Path};

/// The only scaling policy this comparator has.
///
/// There is deliberately no other value. A comparison against a console
/// reference happens at the console's own size — 640x224 for the interlaced
/// frame-mode states, 640x448 for the progressive one — because rescaling
/// either side would measure the resampler and not the renderer. The option
/// exists so the policy is stated on the command line and in `--help` rather
/// than being an unwritten property of the code.
pub const SCALE_POLICY_NONE: &str = "none";

/// The capture report the app writes beside an exported PNG.
fn sidecar_path(png: &Path) -> std::path::PathBuf {
    png.with_extension("capture.json")
}

pub fn compare(
    expected: &Path,
    actual: &Path,
    report_path: &Path,
    heatmap_path: Option<&Path>,
    mask_path: Option<&Path>,
    scale: &str,
) -> io::Result<()> {
    if scale != SCALE_POLICY_NONE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "scale_policy_unknown: {scale:?}; the only policy is {SCALE_POLICY_NONE:?}, which \
                 refuses a size mismatch instead of resampling either side"
            ),
        ));
    }
    let left = image::Rgba8::load(expected)?;
    let right = image::Rgba8::load(actual)?;
    if (left.width(), left.height()) != (right.width(), right.height()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "image_size_mismatch: {} is {}x{} and {} is {}x{}; under `--scale {SCALE_POLICY_NONE}` \
                 neither side is resampled. A comparison against a console reference is run at the \
                 console's own size, so the Rust capture is produced at that size rather than \
                 scaled to it.",
                expected.display(),
                left.width(),
                left.height(),
                actual.display(),
                right.width(),
                right.height()
            ),
        ));
    }
    let mask = match mask_path {
        Some(path) => Some(Mask::load(path)?),
        None => None,
    };
    let mut comparison = match mask.as_ref() {
        Some(mask) => image::compare_with_mask(&left, &right, mask)?,
        None => image::compare(&left, &right)?,
    };
    comparison.expected_path = Some(expected.display().to_string());
    comparison.actual_path = Some(actual.display().to_string());

    let mut captures = Vec::new();
    for png in [expected, actual] {
        let sidecar = sidecar_path(png);
        if sidecar.is_file() {
            captures.push(CaptureReport::load(&sidecar)?);
        } else {
            println!(
                "note: no capture report at {}; the configuration behind {} is unstated, so this comparison alone cannot establish the required capture configuration",
                sidecar.display(),
                png.display()
            );
        }
    }

    let evaluated = gate::evaluate(
        &comparison,
        GateInputs {
            displacement: None,
            captures: &captures,
        },
    );
    evaluated.save(report_path)?;
    if let Some(path) = heatmap_path {
        image::heatmap(&left, &right, gate::MAX_P99_CHANNEL_ERROR)?.save(path)?;
        println!("heatmap: {}", path.display());
    }
    let measured = comparison.pixels.saturating_sub(comparison.masked_pixels);
    println!(
        "{}x{}: MAE {:.6}, p99 {}, max {}, {} of {} measured pixels differ (scale policy {})",
        comparison.width,
        comparison.height,
        comparison.mae,
        comparison.p99,
        comparison.max_error,
        comparison.differing_pixels,
        measured,
        scale
    );
    if let Some(path) = mask_path {
        println!(
            "mask: {} excluded {} of {} pixels ({:.2}%)",
            path.display(),
            comparison.masked_pixels,
            comparison.pixels,
            comparison.masked_pixels as f64 * 100.0 / comparison.pixels as f64
        );
        for region in &comparison.mask_regions {
            println!("  masked {}: {} pixels", region.name, region.pixels);
        }
    }
    for count in &comparison.pixels_over {
        if count.pixels != 0 {
            println!(
                "  pixels over {}: {} ({:.4}%)",
                count.over,
                count.pixels,
                count.pixels as f64 * 100.0 / measured as f64
            );
        }
    }
    println!(
        "report: {} (verdict {:?}); run `lycoris capture-gate` to enforce it",
        report_path.display(),
        evaluated.verdict
    );
    Ok(())
}

/// Identifies the summary shape for consumers; bump on any incompatible change.
pub const CONSOLE_SUMMARY_SCHEMA: &str = "lycoris.console.compare.summary.v1";
/// How many attributed causes a state's summary row carries.
const TOP_DIFFERENCES: usize = 3;

/// Collect every `*.console-compare.json` under `directory` into one summary.
///
/// The comparisons themselves are produced by the viewer
/// (`lycoris-viewer --console-compare`), which needs a GPU; this side only
/// reads what it wrote, so the summary can be rebuilt without one and cannot
/// change a measurement while collecting it.
///
/// Two numbers are carried per state and they mean different things. The
/// **HUD-masked** row is the honest comparison: only the debug HUD is excluded.
/// The **content-masked** row additionally excludes rectangles of console
/// content the Rust scene does not draw, and the excluded shares are reported
/// beside it so it can never read as agreement.
pub fn console_summary(directory: &Path, out: &Path) -> io::Result<()> {
    let mut reports: Vec<(std::path::PathBuf, ConsoleCompareReport)> = Vec::new();
    let mut stack = vec![directory.to_path_buf()];
    while let Some(next) = stack.pop() {
        for entry in std::fs::read_dir(&next)
            .map_err(|error| io::Error::new(error.kind(), format!("{}: {error}", next.display())))?
        {
            let path = entry?.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.to_string_lossy().ends_with(".console-compare.json") {
                let report = ConsoleCompareReport::load(&path)?;
                reports.push((path, report));
            }
        }
    }
    if reports.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!(
                "no_console_comparisons: nothing under {} matches *.console-compare.json",
                directory.display()
            ),
        ));
    }
    reports.sort_by(|a, b| {
        (a.1.savestate.as_str(), a.0.as_path()).cmp(&(b.1.savestate.as_str(), b.0.as_path()))
    });
    let states: Vec<serde_json::Value> = reports
        .iter()
        .map(|(path, report)| {
            let worst: Vec<serde_json::Value> = report
                .grid
                .worst(TOP_DIFFERENCES)
                .into_iter()
                .map(|cell| {
                    serde_json::json!({
                        "row": cell.row,
                        "column": cell.column,
                        "rect": cell.rect,
                        "mae": cell.mae,
                        "max_error": cell.max_error,
                        "error_share": cell.error_share,
                    })
                })
                .collect();
            let causes: Vec<serde_json::Value> = report
                .attributed
                .iter()
                .take(TOP_DIFFERENCES)
                .map(|cause| {
                    serde_json::json!({
                        "code": cause.code,
                        "summary": cause.summary,
                        "error_share": cause.error_share,
                    })
                })
                .collect();
            serde_json::json!({
                "savestate": report.savestate,
                "report": path.display().to_string(),
                "map_id": report.map_id,
                "map_file_number": report.map_file_number,
                "day_frame": report.day_frame,
                "world_clock_ticks": report.world_clock_ticks,
                "backend": report.backend,
                "adapter": report.adapter,
                "display": [report.console_frame.width, report.console_frame.height],
                "draw_target": report.draw_target,
                "sample_count": report.sample_count,
                "blit_scale": report.blit.scale(),
                "blit_sample_offset": report.blit.sample_offset,
                "hud_masked": {
                    "mae": report.hud_masked.mae,
                    "p99": report.hud_masked.p99,
                    "max_error": report.hud_masked.max_error,
                    "differing_pixels": report.hud_masked.differing_pixels,
                    "measured_pixels": report.hud_masked.pixels - report.hud_masked.masked_pixels,
                    "masked_pixels": report.hud_masked.masked_pixels,
                },
                "content_masked": report.content_masked.as_ref().map(|row| serde_json::json!({
                    "mae": row.mae,
                    "p99": row.p99,
                    "max_error": row.max_error,
                    "measured_pixels": row.pixels - row.masked_pixels,
                })),
                "excluded_regions": report.excluded_regions.len(),
                "excluded_error_share": report.excluded_error_share,
                "excluded_pixel_share": report.excluded_pixel_share,
                "global_difference": report.global_difference,
                "top_differences": causes,
                "worst_cells": worst,
            })
        })
        .collect();
    let document = serde_json::json!({
        "schema": CONSOLE_SUMMARY_SCHEMA,
        "directory": directory.display().to_string(),
        "note": "Every row is a comparison of one Rust render against one console frame at the \
                 console's own size. `hud_masked` excludes the debug HUD only and is the honest \
                 number. `content_masked` additionally excludes rectangles of console content the \
                 Rust scene does not draw; `excluded_error_share` and `excluded_pixel_share` say \
                 how much was removed, and a non-empty `global_difference` means the two pictures \
                 disagree across the frame rather than in places, so nothing was excluded. These \
                 captures are 576x416 at one sample and are not M2-gate-eligible.",
        "states": states,
    });
    let bytes = serde_json::to_vec_pretty(&document).map_err(io::Error::other)?;
    let mut file = std::fs::File::create_new(out)
        .map_err(|error| io::Error::new(error.kind(), format!("{}: {error}", out.display())))?;
    io::Write::write_all(&mut file, &bytes)?;
    io::Write::write_all(&mut file, b"\n")?;
    for (_, report) in &reports {
        println!(
            "{:<24} map {:<4} {}x{} {:<7} MAE {:>9.6} p99 {:>3} max {:>3}; excluded {} region(s), \
             {:.2}% of the error",
            report.savestate,
            report.map_id,
            report.console_frame.width,
            report.console_frame.height,
            report.backend,
            report.hud_masked.mae,
            report.hud_masked.p99,
            report.hud_masked.max_error,
            report.excluded_regions.len(),
            report.excluded_error_share * 100.,
        );
    }
    println!("summary: {} ({} states)", out.display(), reports.len());
    Ok(())
}

/// Enforce a written gate report. Returns an error, and therefore a non-zero
/// exit status, when the verdict is a failure.
pub fn enforce(report_path: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let report = gate::GateReport::load(report_path)?;
    for measure in &report.measures {
        println!(
            "{} {}",
            if measure.within { "pass" } else { "----" },
            measure.statement
        );
    }
    if report.captures.is_empty() {
        println!(
            "note: this report carries no capture reports, so it is an image comparison rather than a capture gate result"
        );
    } else {
        for capture in &report.captures {
            println!(
                "capture: {} {} {}x{} {}x MSAA on {} ({})",
                capture.model,
                capture.backend,
                capture.width,
                capture.height,
                capture.sample_count,
                capture.adapter,
                if capture.gate_eligible() {
                    "gate-eligible"
                } else {
                    "not gate-eligible"
                }
            );
        }
    }
    if report.passed() {
        println!("verdict: pass");
        return Ok(());
    }
    for reason in &report.reasons {
        println!("reason: {reason}");
    }
    Err(format!(
        "capture_gate_failed: {} ({} reasons); expected output is not updated to match a differing Rust result",
        report_path.display(),
        report.reasons.len()
    )
    .into())
}

#[cfg(test)]
#[path = "../tests/unit/capture_commands/tests.rs"]
mod tests;
