use super::*;

struct Inputs {
    builds: Vec<PackageBuild>,
    offsets: Vec<PackageOffsets>,
    items: Vec<SceneItem>,
    state: ClipState,
    particle_item_base: usize,
}

fn item(base: usize, count: usize) -> SceneItem {
    SceneItem {
        node: Some((0, 1)),
        key: PipelineKey {
            blend: BlendMode::Alpha,
            depth_write: true,
            cull: Cull::None,
            textured: false,
        },
        material: 0,
        tex1_1: Ok(None),
        sphere_map: false,
        multipass_target: None,
        shadow: false,
        vertex_base: base,
        vertex_count: count,
        triangles: (base..base + count)
            .step_by(3)
            .map(|base| [base as u32, base as u32 + 1, base as u32 + 2])
            .collect(),
        bustup: None,
    }
}

impl Inputs {
    fn new() -> Self {
        let mut first = PackageBuild::new(None);
        first.items.push(item(0, 3));
        let mut second = PackageBuild::new(None);
        second.items = vec![item(0, 3), item(3, 6)];
        for (build, alphas) in [
            (&mut first, vec![255; 3]),
            (&mut second, vec![255, 255, 255, 0, 0, 0, 89, 89, 89]),
        ] {
            for alpha in alphas {
                let mut vertex = [0u8; VERTEX_STRIDE_BYTES];
                vertex[COLOUR_LANE_OFFSET..COLOUR_LANE_OFFSET + 4]
                    .copy_from_slice(&[73, 117, 191, alpha]);
                vertex[24..28]
                    .copy_from_slice(&(FLAG_ALPHA_TEST | FLAG_FRAMEBUFFER_ALPHA).to_le_bytes());
                build.vertex_bytes.extend_from_slice(&vertex);
            }
        }
        let offsets = vec![
            PackageOffsets::default(),
            PackageOffsets {
                vertex_base: 3,
                item_base: 1,
                ..Default::default()
            },
        ];
        let builds = vec![first, second];
        let items = builds
            .iter()
            .zip(&offsets)
            .flat_map(|(build, offset)| {
                build.items.iter().cloned().map(move |mut item| {
                    item.vertex_base += offset.vertex_base;
                    for triangle in &mut item.triangles {
                        for index in triangle {
                            *index += offset.vertex_base as u32;
                        }
                    }
                    item
                })
            })
            .collect();
        Self {
            builds,
            offsets,
            items,
            // The camera stream reverses the two source triangles. Its GPU
            // index allocation has a prefix which is absent from CPU output.
            state: ClipState {
                index_base: 17,
                output: vec![9, 10, 11, 6, 7, 8],
                ..Default::default()
            },
            particle_item_base: 3,
        }
    }

    fn rejected(&self, item: usize, triangle: u32) -> bool {
        alpha_test_discards_triangle(
            &self.builds,
            &self.offsets,
            self.particle_item_base,
            &self.items,
            &self.state,
            item,
            triangle,
        )
    }

    fn vertex_mut(&mut self, local: usize) -> &mut [u8] {
        &mut self.builds[1].vertex_bytes
            [local * VERTEX_STRIDE_BYTES..(local + 1) * VERTEX_STRIDE_BYTES]
    }
}

#[test]
fn discard_requires_all_three_final_alpha_bytes_and_actual_test_flags() {
    let mut inputs = Inputs::new();
    assert!(inputs.rejected(2, 20));
    for local in 3..6 {
        inputs.vertex_mut(local)[COLOUR_LANE_OFFSET + 3] = 1;
        assert!(!inputs.rejected(2, 20), "nonzero corner{local}");
        inputs.vertex_mut(local)[COLOUR_LANE_OFFSET + 3] = 0;
        inputs.vertex_mut(local)[24..28].copy_from_slice(&FLAG_FRAMEBUFFER_ALPHA.to_le_bytes());
        assert!(
            !inputs.rejected(2, 20),
            "ATE off keeps depth and FBA; corner{local} may provoke the flat flag"
        );
        inputs.vertex_mut(local)[24..28]
            .copy_from_slice(&(FLAG_ALPHA_TEST | FLAG_FRAMEBUFFER_ALPHA).to_le_bytes());
    }
    assert!(inputs.rejected(2, 20));
    inputs.items[2].key.depth_write = false;
    assert!(inputs.rejected(2, 20));
    // Texture kind and texels cannot raise MODULATE's zero vertex alpha.
    // Qualify the actual packed textured bit, including dynamic consumers.
    inputs.items[2].key.textured = true;
    inputs.items[2].multipass_target = Some(1);
    assert!(!inputs.rejected(2, 20));
    for local in 3..6 {
        inputs.vertex_mut(local)[24..28]
            .copy_from_slice(&(FLAG_TEXTURED | FLAG_ALPHA_TEST).to_le_bytes());
    }
    assert!(inputs.rejected(2, 20));
}

#[test]
fn discard_uses_prepared_indices_and_both_package_and_camera_rebases() {
    let mut inputs = Inputs::new();
    assert!(
        !inputs.rejected(2, 17),
        "first submitted triangle is nonzero"
    );
    assert!(inputs.rejected(2, 20), "second submitted triangle is zero");
    assert!(!inputs.rejected(1, 20), "another item's vertex interval");
    inputs.state.index_base = 4097;
    assert!(!inputs.rejected(2, 4097));
    assert!(inputs.rejected(2, 4100));
    inputs.state.output.swap(0, 3);
    assert!(
        !inputs.rejected(2, 4100),
        "one current output index now names a nonzero corner"
    );
}

#[test]
fn discard_retains_particles_unowned_ranges_and_unknown_flags() {
    let mut inputs = Inputs::new();
    for triangle in [0, 16, 21, 23, u32::MAX] {
        assert!(!inputs.rejected(2, triangle));
    }
    assert!(!inputs.rejected(3, 20));
    inputs.particle_item_base = 2;
    assert!(!inputs.rejected(2, 20));
    inputs.particle_item_base = 3;
    for flag in [128, 512] {
        inputs.vertex_mut(3)[24..28].copy_from_slice(&(FLAG_ALPHA_TEST | flag).to_le_bytes());
        assert!(!inputs.rejected(2, 20));
    }
    inputs.vertex_mut(3)[24..28].copy_from_slice(&FLAG_ALPHA_TEST.to_le_bytes());
    for blend in [BlendMode::Opaque, BlendMode::Add, BlendMode::Subtract] {
        inputs.items[2].key.blend = blend;
        assert!(!inputs.rejected(2, 20));
    }
    inputs.items[2].key.blend = BlendMode::Alpha;
    inputs.items[2].shadow = true;
    assert!(!inputs.rejected(2, 20));
    inputs.items[2].shadow = false;
    inputs.state.output[3] = 2;
    assert!(!inputs.rejected(2, 20), "vertex before the owning package");
    inputs.state.output[3] = 99;
    assert!(!inputs.rejected(2, 20));
    inputs.state.output[3] = 6;
    assert!(inputs.rejected(2, 20));
    inputs.builds[1]
        .vertex_bytes
        .truncate(6 * VERTEX_STRIDE_BYTES - 1);
    assert!(!inputs.rejected(2, 20));
    let mut inputs = Inputs::new();
    inputs.builds[1].items.clear();
    assert!(!inputs.rejected(2, 20));
    let mut inputs = Inputs::new();
    inputs.builds.clear();
    assert!(!inputs.rejected(2, 20));
    let mut inputs = Inputs::new();
    inputs.offsets.clear();
    assert!(!inputs.rejected(2, 20));
}

#[test]
fn discard_retains_camera_late_fresnel_but_not_uv_only_records() {
    let mut inputs = Inputs::new();
    inputs.builds[1].reflect_records.push(ReflectRecord {
        vertex_base: 4,
        positions: vec![[0.0; 3]],
        normals: vec![[0.0, 0.0, -1.0]],
        world: [[0.0; 4]; 4],
        blocks: Vec::new(),
        fresnel: Some(lycoris_render::fresnel::Fresnel {
            bias: 128.0,
            squared_scale: 0.0,
        }),
        bustup: false,
        screen_locked: false,
        render_pass: 0,
        clone_passes: 0,
    });
    assert!(!inputs.rejected(2, 20), "one late corner is sufficient");
    inputs.builds[1].reflect_records[0].vertex_base = 6;
    assert!(inputs.rejected(2, 20), "a different triangle is late");
    inputs.builds[1].reflect_records[0].vertex_base = 4;
    inputs.builds[1].reflect_records[0].fresnel = None;
    assert!(inputs.rejected(2, 20), "UV changes cannot raise alpha");
}
