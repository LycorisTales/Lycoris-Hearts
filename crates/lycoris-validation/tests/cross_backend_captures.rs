//! Compare user-supplied backend captures and report their differences.
//!
//! Backend sample positions may differ, so only configuration consistency and
//! successful measurement are asserted. Set LYCORIS_CAPTURE_FIXTURES to the
//! directory containing PNG captures and their JSON sidecars.
use lycoris_validation::{capture::CaptureReport, gate, image};
use std::{io, path::PathBuf};

fn captures_directory() -> Option<PathBuf> {
    std::env::var_os("LYCORIS_CAPTURE_FIXTURES").map(PathBuf::from)
}

#[test]
fn dx12_and_vulkan_captures_are_compared_and_reported() -> io::Result<()> {
    let Some(directory) = captures_directory() else {
        return Ok(());
    };
    let mut compared = 0;
    for model in ["1585", "1209"] {
        let dx12 = directory.join(format!("model-{model}-dx12.png"));
        let vulkan = directory.join(format!("model-{model}-vulkan.png"));
        if !dx12.is_file() || !vulkan.is_file() {
            println!(
                "skipped model {model}: {} or {} is absent; no cross-backend comparison was made",
                dx12.display(),
                vulkan.display()
            );
            continue;
        }
        let left = image::Rgba8::load(&dx12)?;
        let right = image::Rgba8::load(&vulkan)?;
        let report = image::compare(&left, &right)?;
        println!(
            "model {model} DX12 vs Vulkan at {}x{}: MAE {:.6}, p99 {}, max {}, {} of {} pixels differ",
            report.width,
            report.height,
            report.mae,
            report.p99,
            report.max_error,
            report.differing_pixels,
            report.pixels
        );
        // Both captures must state the configuration they were taken at, and
        // both must be the same configuration, or the comparison is meaningless
        // whatever its numbers say.
        for png in [&dx12, &vulkan] {
            let sidecar = png.with_extension("capture.json");
            let capture = CaptureReport::load(&sidecar)?;
            println!(
                "  {} {} on {} at {}x{} {}x MSAA; {} declared reductions",
                capture.model,
                capture.backend,
                capture.adapter,
                capture.width,
                capture.height,
                capture.sample_count,
                capture.reduced_effects.len()
            );
            assert_eq!(
                capture.width,
                lycoris_validation::capture::GATE_WIDTH,
                "{} was not captured at the gate width",
                sidecar.display()
            );
            assert_eq!(
                capture.sample_count,
                lycoris_validation::capture::GATE_SAMPLE_COUNT,
                "{} was not captured at the gate sample count",
                sidecar.display()
            );
        }
        // The plan's tolerances are evaluated and printed so the cross-backend
        // difference can be read against them, without turning that difference
        // into a migration-equivalence verdict.
        let evaluated = gate::evaluate_image(&report);
        println!(
            "  against the migration tolerances: {:?}",
            evaluated.verdict
        );
        for reason in &evaluated.reasons {
            println!("  {reason}");
        }
        compared += 1;
    }
    if compared == 0 {
        println!(
            "no cross-backend comparison ran: {} holds none of the expected captures",
            directory.display()
        );
    }
    Ok(())
}
