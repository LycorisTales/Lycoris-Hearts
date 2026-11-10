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

#[test]
fn display_check_reads_the_seal_alpha() {
    // A sealed copy is opaque whatever its colour; a texture that kept
    // nothing reads zero in every channel.
    assert!(super::sealed(&[0, 0, 0, 255, 90, 80, 70, 255]));
    assert!(!super::sealed(&[0, 0, 0, 0, 0, 0, 0, 0]));
    assert!(!super::sealed(&[90, 80, 70, 255, 90, 80, 70, 38]));
}
