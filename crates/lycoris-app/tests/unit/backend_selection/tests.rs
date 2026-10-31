use super::*;

#[cfg(windows)]
#[test]
fn automatic_selection_records_dx12_failure_before_vulkan() {
    let mut attempted = Vec::new();
    let result = select(BackendRequest::Auto, |backend| {
        attempted.push(backend);
        match backend {
            Backend::Dx12 => Err("no DX12 adapter"),
            Backend::Vulkan => Ok("vulkan device"),
            Backend::Metal => Err("Metal is not a Windows backend"),
        }
    });
    let (_, selection) = match result {
        Ok(success) => success,
        Err(error) => panic!("automatic fallback failed: {error}"),
    };
    assert_eq!(attempted, [Backend::Dx12, Backend::Vulkan]);
    assert_eq!(selection.selected, Backend::Vulkan);
    assert_eq!(selection.fallback_error.as_deref(), Some("no DX12 adapter"));
    assert_eq!(
        selection.requested_report(),
        "Auto (DX12 preferred; DX12 initialization failed: no DX12 adapter; Vulkan fallback selected)"
    );
    assert!(
        selection
            .summary()
            .contains("selected Vulkan before the first frame")
    );
}

#[cfg(target_vendor = "apple")]
#[test]
fn automatic_selection_on_apple_tries_metal_only() {
    let mut attempted = Vec::new();
    let result = select(BackendRequest::Auto, |backend| {
        attempted.push(backend);
        Ok::<_, &str>(())
    });
    let (_, selection) = match result {
        Ok(success) => success,
        Err(error) => panic!("automatic selection failed: {error}"),
    };
    assert_eq!(attempted, [Backend::Metal]);
    assert_eq!(selection.fallback_error, None);
    assert_eq!(selection.requested_report(), "Auto (Metal preferred)");
}

#[test]
fn explicit_requests_never_fall_back() {
    for request in [
        BackendRequest::Vulkan,
        BackendRequest::Dx12,
        BackendRequest::Metal,
    ] {
        let mut attempted = Vec::new();
        let result = select(request, |backend| {
            attempted.push(backend);
            Err::<(), _>("unavailable")
        });
        let error = match result {
            Ok(_) => panic!("explicit request unexpectedly succeeded"),
            Err(error) => error,
        };
        assert_eq!(attempted.len(), 1);
        assert_eq!(attempted[0].label(), request.label());
        assert_eq!(error.failures.len(), 1);
    }
}
