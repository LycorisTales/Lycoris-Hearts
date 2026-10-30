use super::*;

#[test]
fn media_rejects_incomplete_excessive_reshaped_or_changed_history() -> Result<(), String> {
    assert!(HostAaMediaState::new([0, 3], Vec::new()).is_err());
    assert!(HostAaMediaState::new([16385, 1], Vec::new()).is_err());
    assert!(HostAaMediaState::new([8192, 8192], Vec::new()).is_err());
    assert!(HostAaMediaState::new([2, 3], vec![9; 23]).is_err());
    let media = HostAaMediaState::new([2, 3], vec![9; 24])?;
    media.validate()?;
    let mut changed = media.clone();
    changed.pixels[0] ^= 1;
    assert!(changed.validate().is_err());
    let mut changed = media.clone();
    changed.dimensions = [3, 2];
    assert!(
        changed.validate().is_err(),
        "equal byte counts do not grant another target shape"
    );
    let mut changed = media;
    changed.schema = 2;
    assert!(changed.validate().is_err());
    Ok(())
}

#[test]
fn fxaa_shader_parses_and_validates() {
    use egui_wgpu::wgpu::naga;
    let module = naga::front::wgsl::parse_str(include_str!("../../../src/fxaa.wgsl"))
        .unwrap_or_else(|error| panic!("fxaa.wgsl: {}", error.emit_to_string("fxaa.wgsl")));
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .expect("fxaa.wgsl validates");
}
