use super::*;

#[test]
fn automatic_selection_prefers_dx12() {
    let mut attempted = Vec::new();
    let result = select(BackendRequest::Auto, |backend| {
        attempted.push(backend);
        Ok::<_, &str>("dx12 device")
    });
    let (value, selection) = match result {
        Ok(success) => success,
        Err(error) => panic!("automatic selection failed: {error}"),
    };
    assert_eq!(value, "dx12 device");
    assert_eq!(attempted, [Backend::Dx12]);
    assert_eq!(selection.selected, Backend::Dx12);
    assert_eq!(selection.fallback_error, None);
    assert_eq!(selection.requested_report(), "Auto (DX12 preferred)");
}

#[test]
fn automatic_selection_records_dx12_failure_before_vulkan() {
    let mut attempted = Vec::new();
    let result = select(BackendRequest::Auto, |backend| {
        attempted.push(backend);
        match backend {
            Backend::Dx12 => Err("no DX12 adapter"),
            Backend::Vulkan => Ok("vulkan device"),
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

#[test]
fn explicit_requests_never_fall_back() {
    for request in [BackendRequest::Vulkan, BackendRequest::Dx12] {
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

#[test]
fn automatic_selection_reports_both_failures() {
    let result = select(BackendRequest::Auto, |backend| {
        Err::<(), _>(format!("{} unavailable", backend.label()))
    });
    let error = match result {
        Ok(_) => panic!("automatic request unexpectedly succeeded"),
        Err(error) => error,
    };
    assert_eq!(error.failures.len(), 2);
    assert_eq!(error.failures[0].0, Backend::Dx12);
    assert_eq!(error.failures[1].0, Backend::Vulkan);
    assert!(error.to_string().contains("Vulkan unavailable"));
    assert!(error.to_string().contains("Dx12 unavailable"));
}
