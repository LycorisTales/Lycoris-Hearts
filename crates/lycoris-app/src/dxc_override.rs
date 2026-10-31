//! The optional dynamic DXC compiler for Direct3D 12, shared by the game and
//! the viewer.

use egui_wgpu::wgpu;

/// Return the exact dynamic-DXC library requested for the DX12 compiler
/// discriminator. The production default remains wgpu's `Auto`; setting this
/// variable changes the compiler only and leaves every WGSL input untouched.
pub(crate) fn configured_dynamic_dxc_path() -> Result<Option<String>, Box<dyn std::error::Error>> {
    let Some(raw_path) = std::env::var_os("LYCORIS_DX12_DXC_PATH") else {
        return Ok(None);
    };
    let path = std::path::PathBuf::from(raw_path);
    if !path.is_file() {
        return Err(format!(
            "LYCORIS_DX12_DXC_PATH must name an existing dxcompiler.dll file: {}",
            path.display()
        )
        .into());
    }
    if !path
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("dxcompiler.dll"))
    {
        return Err(format!(
            "LYCORIS_DX12_DXC_PATH must name dxcompiler.dll, got {}",
            path.display()
        )
        .into());
    }
    let dxil = path
        .parent()
        .ok_or("LYCORIS_DX12_DXC_PATH has no parent directory")?
        .join("dxil.dll");
    if !dxil.is_file() {
        return Err(format!(
            "LYCORIS_DX12_DXC_PATH package is incomplete: missing sibling {}",
            dxil.display()
        )
        .into());
    }
    let path = path.canonicalize()?;
    Ok(Some(
        path.to_str()
            .ok_or("LYCORIS_DX12_DXC_PATH is not valid Unicode")?
            .to_owned(),
    ))
}

pub(crate) fn apply_dynamic_dxc_override(
    descriptor: &mut wgpu::InstanceDescriptor,
    dynamic_dxc_path: Option<&str>,
) {
    if let Some(path) = dynamic_dxc_path {
        descriptor.backend_options.dx12.shader_compiler = wgpu::Dx12Compiler::DynamicDxc {
            dxc_path: path.to_owned(),
        };
    }
}
