//! Headless GPU counter contract verification. Not a volume rasterization test.
use egui_wgpu::wgpu;
use lycoris_assets::shadow::{CounterSetup, counter_step, resolve_applies};

pub fn check_counter(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
) -> Result<(), Box<dyn std::error::Error>> {
    let source = format!(
        "{}\n{}",
        crate::shadow_resolve::SHADOW_COUNTER_WGSL,
        r#"
@group(0) @binding(0) var<storage, read_write> results: array<u32>;
@compute @workgroup_size(64)
fn check(@builtin(global_invocation_id) id: vec3<u32>) {
    let index = id.x;
    if index >= 2048u { return; }
    let alpha = index & 255u;
    let setup = (index >> 8u) & 3u;
    let increment = (index & 1024u) != 0u;
    let primed = prime_counter(alpha, (setup & 1u) != 0u, (setup & 2u) != 0u);
    let stepped = advance_counter(primed, increment);
    results[index*2u] = primed | (stepped << 8u) | (select(0u, 1u, resolve_counter(stepped)) << 16u);
    let rgb = resolve_shadow_rgb(vec3(alpha,255u-alpha,19u),vec3(128u,160u,192u),index%129u);
    results[index*2u+1u] = rgb.x | (rgb.y<<8u) | (rgb.z<<16u);
}
"#
    );
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("shadow counter contract"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("shadow counter contract"),
        layout: None,
        module: &module,
        entry_point: Some("check"),
        compilation_options: Default::default(),
        cache: None,
    });
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("counter output"),
        size: 2048 * 8,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("counter readback"),
        size: 2048 * 8,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let binding = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("counter storage"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: output.as_entire_binding(),
        }],
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &binding, &[]);
        pass.dispatch_workgroups(32, 1, 1);
    }
    encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, 2048 * 8);
    queue.submit([encoder.finish()]);
    let (sender, receiver) = std::sync::mpsc::channel();
    readback
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
    device.poll(wgpu::PollType::wait_indefinitely())?;
    receiver.recv()??;
    let mapped = readback.slice(..).get_mapped_range()?;
    let mut mismatch = None;
    for (index, bytes) in mapped.as_chunks::<8>().0.iter().enumerate() {
        let setup = CounterSetup {
            destination_alpha_test: index & 256 != 0,
            prime_seven: index & 512 != 0,
        };
        let primed = setup.prime(index as u8);
        let stepped = counter_step(primed, index & 1024 != 0);
        let expected = u32::from(primed)
            | (u32::from(stepped) << 8)
            | (u32::from(resolve_applies(stepped)) << 16);
        let rgb = lycoris_assets::shadow::resolve_rgb(
            [index as u8, 255 - index as u8, 19],
            [128, 160, 192],
            (index % 129) as u8,
        )?;
        let expected_rgb = u32::from(rgb[0]) | (u32::from(rgb[1]) << 8) | (u32::from(rgb[2]) << 16);
        if u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) != expected
            || u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) != expected_rgb
        {
            mismatch = Some(index);
            break;
        }
    }
    drop(mapped);
    readback.unmap();
    if let Some(index) = mismatch {
        return Err(format!("GPU shadow counter differs at case {index}").into());
    }
    println!(
        "Shadow counter/colour GPU contract: 2048 counter and RGB resolve cases match; volume rasterization tested separately"
    );
    Ok(())
}
