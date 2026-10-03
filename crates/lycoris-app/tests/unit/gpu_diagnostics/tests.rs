use super::*;

#[test]
fn normal_device_destruction_does_not_report_a_failure() {
    let diagnostics = GpuDiagnostics::with_path("test adapter".into(), None);
    diagnostics.device_lost(wgpu::DeviceLostReason::Destroyed, "normal shutdown");
    assert!(diagnostics.check().is_ok());
    diagnostics.device_lost(wgpu::DeviceLostReason::Unknown, "driver reset");
    assert!(diagnostics.check().unwrap_err().contains("driver reset"));
}

#[test]
fn first_gpu_failure_is_durable_bounded_and_remains_terminal() -> std::io::Result<()> {
    let path = std::env::temp_dir().join(format!(
        "lycoris-gpu-diagnostic-{}-{}.log",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let diagnostics =
        GpuDiagnostics::with_path("test RTX adapter / DX12".into(), Some(path.clone()));
    for index in 0..40 {
        diagnostics.record(format!("resize {index}"));
    }
    diagnostics.device_lost(wgpu::DeviceLostReason::Unknown, "original driver reset");
    let first = std::fs::read_to_string(&path)?;
    assert!(first.contains("test RTX adapter / DX12"));
    assert!(!first.contains("resize 0\n"));
    assert!(first.contains("resize 39\n"));
    assert_eq!(first.matches("ms resize").count(), HISTORY_LIMIT);
    assert!(first.contains("original driver reset"));
    diagnostics.fail("secondary validation failure".into());
    diagnostics.record("later surface recreation".into());
    assert_eq!(std::fs::read_to_string(&path)?, first);
    assert!(
        diagnostics
            .check()
            .unwrap_err()
            .contains("original driver reset")
    );
    std::fs::remove_file(path)
}
