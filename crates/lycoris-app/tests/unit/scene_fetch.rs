use super::*;

#[test]
fn the_fetch_entry_reads_colour_zero_at_the_scene_layouts_slots() -> Result<(), String> {
    for samples in [1, 2, 4, 8] {
        let msl = fetch_msl(samples)?;
        let entry = &msl[msl
            .find("fragment fs_fetchOutput fs_fetch(")
            .ok_or("no fs_fetch")?..];
        assert_eq!(entry.matches("[[color(0)]]").count(), 1);
        assert_eq!(
            entry
                .matches("metal::float4 gs_fetched = gs_framebuffer;")
                .count(),
            1
        );
        // A multisampled target runs it once per sample, reading that sample.
        assert_eq!(entry.contains("[[sample_id]]"), samples > 1);
        for slot in [
            "constant Camera& camera [[buffer(0)]]",
            "image [[texture(0)]]",
            "image_sampler [[sampler(0)]]",
        ] {
            assert!(entry.contains(slot), "{samples}x: no `{slot}`");
        }
        // The snapshot is neither declared nor read.
        assert!(!entry.contains("destination"));
    }
    Ok(())
}

#[test]
fn the_colour_check_holds_with_four_samples() -> std::io::Result<()> {
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()));
    let Ok(adapter) = adapter else {
        return Ok(());
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))
        .map_err(std::io::Error::other)?;
    for case in check_colour_arithmetic_on(&device, &queue, 4, None)? {
        assert!(
            !case.exact || case.observed == case.expected,
            "{}: {:?} vs {:?}",
            case.name,
            case.observed,
            case.expected
        );
    }
    Ok(())
}
