use super::*;

fn graphics(requested: &str, actual: &str) -> GraphicsFacts {
    GraphicsFacts {
        requested_backend: requested.to_owned(),
        actual_backend: actual.to_owned(),
        adapter: "test adapter".to_owned(),
        requested_samples: 4,
        obtained_samples: 4,
        surface_format: "Rgba8Unorm".to_owned(),
        offscreen_size: [1280, 720],
    }
}

#[test]
fn automatic_vulkan_fallback_is_reported_as_policy_not_reduction() {
    let entries = report(
        &graphics(
            "Auto (DX12 preferred; DX12 initialization failed: unavailable; Vulkan fallback selected)",
            "Vulkan",
        ),
        None,
    );
    assert!(!entries.iter().any(|entry| entry.code == "backend.fallback"));
}

#[test]
fn explicit_backend_mismatch_remains_a_reduction() {
    let entries = report(&graphics("Vulkan", "Dx12"), None);
    assert!(entries.iter().any(|entry| entry.code == "backend.fallback"));
}
