use super::*;
use lycoris_formats::tgil::LightRecord;

#[test]
fn a_scrolled_upscaled_chain_is_the_chain_built_again() -> io::Result<()> {
    use lycoris_formats::texture_order::ScrollRecord;
    let mut scroll = lycoris_assets::material_animation::ScrollAnimation::new(
        ScrollRecord {
            index: 0,
            offset: 0,
            slot: 0,
            window: [0, 0, 4, 2],
            far: [0, 0],
            mode: 0,
            id: 99,
            rate_bits: 0,
        },
        1,
    );
    scroll.write_counter(0, 1);
    scroll.write_counter(7, -1);
    // An authored 4x2 image upscaled four times, every texel its own.
    let pristine = fis::RgbaImage {
        dimensions: [16, 8],
        alpha: fis::AlphaScale::GsStored,
        pixels: (0..128u32)
            .map(|at| [at as u8, (at * 7) as u8, (at * 13) as u8, 0x80])
            .collect(),
    };
    let mips = decode::box_mip_chain(pristine.dimensions, &pristine.pixels)?;
    let moved = scroll_chain(&pristine, &mips, std::slice::from_ref(&scroll), 4)?;
    let mut drawn = pristine.clone();
    scroll_scaled(&mut drawn, &scroll, 4)?;
    let mut built = vec![(16, 8, drawn.pixels.clone())];
    built.extend(
        decode::box_mip_chain(drawn.dimensions, &drawn.pixels)?
            .into_iter()
            .map(|mip| (mip.width, mip.height, mip.pixels)),
    );
    assert_ne!(moved[0].2, pristine.pixels, "the scroll moves texels");
    assert_eq!(moved, built);
    Ok(())
}

#[test]
fn persistence_caps_the_object_manager_product_before_each_vertex_alpha() -> io::Result<()> {
    let mut bindings = LightBindings::empty("native alpha preparation".to_owned());
    bindings.manager_340 = [0.5, 2.0, 0.25, 4.0];
    let renderer = [0.25, 0.5, 0.75, 0.25];
    let uncapped = bindings.object_state_with_rate(0, [0.0; 3], renderer)?;
    assert_eq!(uncapped.state.base_colour, [0.125, 1.0, 0.1875, 1.0]);
    let capped = bindings.object_state_with_persistence(0, [0.0; 3], renderer, true, Some(0))?;
    assert_eq!(
        capped.state.base_colour[..3],
        uncapped.state.base_colour[..3]
    );
    assert_eq!(capped.state.base_colour[3].to_bits(), 0x3f7e_353f);
    for flags in [None, Some(2), Some(3)] {
        let state = bindings.object_state_with_persistence(0, [0.0; 3], renderer, true, flags)?;
        assert_eq!(state.state.base_colour, uncapped.state.base_colour);
    }
    assert_eq!(
        bindings
            .object_state_with_persistence(0, [0.0; 3], renderer, false, Some(0))?
            .state
            .base_colour,
        uncapped.state.base_colour,
    );
    let below = bindings.object_state_with_persistence(
        0,
        [0.0; 3],
        [1.0, 1.0, 1.0, 0.125],
        true,
        Some(0),
    )?;
    assert_eq!(below.state.base_colour[3], 0.5);
    // This small stored alpha still receives the cap on prepared alpha; it
    // must not be compared against the threshold after vertex multiplication.
    assert_eq!(capped.state.shade_vertex_unlit([128, 128, 128, 64])?[3], 63);
    assert_eq!(
        capped
            .state
            .shade_vertex([0.0, 1.0, 0.0], [128, 128, 128, 64])?[3],
        63
    );
    Ok(())
}

/// Anisotropy is refused by wgpu unless every filter mode is `Linear`
/// (`wgpu-core-30.0.1/src/device/resource.rs:2288-2315`), so a `Nearest`
/// base tap degrades the mode to a plain chain instead of failing to build
/// a sampler.
#[test]
fn anisotropy_is_only_asked_for_beside_a_linear_tap() {
    let levels: Vec<Anisotropy> = TextureFiltering::ALL
        .into_iter()
        .filter_map(|mode| match mode {
            TextureFiltering::Anisotropic(level) => Some(level),
            _ => None,
        })
        .collect();
    assert_eq!(levels.len(), 4);
    for level in levels {
        let mode = TextureFiltering::Anisotropic(level);
        assert!(mode.generates_mips());
        assert_eq!(mode.mipmap_filter(), wgpu::MipmapFilterMode::Linear);
        assert_eq!(mode.anisotropy(TextureFilter::Bilinear), level.ratio());
        assert_eq!(mode.anisotropy(TextureFilter::Nearest), 1);
        assert_eq!(Anisotropy::from_ratio(level.ratio()), Some(level));
    }
    assert!(TextureFiltering::Mipmapped.generates_mips());
    assert_eq!(
        TextureFiltering::Mipmapped.anisotropy(TextureFilter::Bilinear),
        1
    );
}

/// A light record with every field explicit, so a test never depends on a
/// default the parser does not produce.
fn light(kind: u8, colour: [f32; 3], intensity: f32, group_mask: u32) -> LightRecord {
    LightRecord {
        kind,
        per_object_direction: 0,
        distance_attenuation: 0,
        guaranteed_row: 0,
        target_node: 0,
        colour,
        intensity,
        inner_angle: 30.0,
        outer_angle: 60.0,
        attenuation_start: 1.0,
        authored_cone_coefficients: [1.0, 1.0],
        spot_cutoff: 0.0,
        attenuation_end: 2.0,
        group_mask,
        attenuation_kind: 0,
        casts_shadow: 1,
        attenuation_cull: 0,
        additional_only: 0,
        shadow_weight_scale: 70.0,
        additional_enabled: 0,
        flag_41: 0,
        require_above: 0,
        reserved: [0; 13],
    }
}

fn bindings() -> io::Result<LightBindings> {
    // A directional light pointing down world +Y, and a second one in a
    // different group so the per-object mask decides which rows exist.
    let base = |position: [f32; 4], direction: [f32; 4]| lycoris_assets::lights::BaseParameters {
        position,
        direction,
    };
    LightBindings::new(
        "test".to_owned(),
        vec![
            SceneLight {
                name: Some("group-one".to_owned()),
                node_index: 1,
                record: light(0, [1.0, 0.5, 0.25], 1.0, 1),
                base: base([0.0, 10.0, 0.0, 1.0], [0.0, 1.0, 0.0, 1.0]),
            },
            SceneLight {
                name: Some("group-two".to_owned()),
                node_index: 2,
                record: light(0, [0.0, 0.0, 1.0], 1.0, 2),
                base: base([0.0, 10.0, 0.0, 1.0], [0.0, 1.0, 0.0, 1.0]),
            },
        ],
    )
}

/// The per-object LIGHTSTATE is assembled per object, from that object's
/// own light mask and world position, and the row it accepts is the one
/// `ManagerEligibility::accepts` lets through.
#[test]
fn each_object_assembles_its_own_light_rows() -> io::Result<()> {
    let bindings = bindings()?;
    let one = bindings.object_state(1, [0.0; 3])?;
    let two = bindings.object_state(2, [0.0; 3])?;
    let both = bindings.object_state(3, [0.0; 3])?;
    let neither = bindings.object_state(4, [0.0; 3])?;
    assert_eq!(one.rows.len(), 1);
    assert_eq!(one.rows[0].index, 0);
    assert_eq!(two.rows.len(), 1);
    assert_eq!(two.rows[0].index, 1);
    assert_eq!(both.rows.len(), 2);
    assert_eq!(neither.rows.len(), 0);

    assert_eq!(one.state.directions[0], [0.0, -1.0, 0.0]);
    assert_eq!(one.state.colours[0], [1.0, 0.5, 0.25, 0.0]);
    assert_eq!(two.state.colours[0], [0.0, 0.0, 1.0, 0.0]);

    assert_eq!(one.state.ambient, [0.0, 0.0, 0.0, 1.0]);
    assert_eq!(one.state.base_colour, [1.0; 4]);
    assert_eq!(
        one.state.shade_vertex([0.0, 1.0, 0.0], [128; 4])?,
        [0, 0, 0, 128]
    );
    // Head on, the stored byte is scaled by the row colour and truncated.
    assert_eq!(
        one.state.shade_vertex([0.0, -1.0, 0.0], [128; 4])?,
        [128, 64, 32, 128]
    );
    // An object with no accepted row still shades: the unlit colour-rate
    // path multiplies by quadword 13 alone, which here is the identity.
    assert_eq!(
        neither.state.shade_block(false, &[], &[[200; 4]])?,
        vec![[200; 4]]
    );
    assert_eq!(
        neither
            .state
            .shade_block(true, &[[0.0, -1.0, 0.0]], &[[200; 4]])?,
        vec![[0, 0, 0, 200]]
    );
    Ok(())
}

#[test]
fn the_live_light_rate_moves_the_row_rate_and_leaves_unsampled_lights_alone() -> io::Result<()> {
    use lycoris_render::lighting::{LightAnimationClock, LiveLightRate, LiveLightRates};
    let mut bindings = bindings()?;
    assert_eq!(bindings.prepared[0].intensity, 1.0);
    assert_eq!(bindings.prepared[1].intensity, 1.0);
    let rates = LiveLightRates {
        day_frame: 34.2952,
        map_animation_frame: Some(407.0),
        lights: vec![LiveLightRate {
            name: "group-one".to_owned(),
            clock: LightAnimationClock::MapAnimation,
            frame: 407.0,
            intensity: Some(0.25),
            colour: Some([0.5, 0.25, 0.125]),
            colour_lanes: [None; 3],
            refusals: Vec::new(),
        }],
    };
    let notes = bindings.apply_live_light_rates(rates)?;
    assert!(
        notes.iter().any(|note| note.contains("group-one")
            && note.contains("intensity")
            && note.contains("map-animation")),
        "{notes:?}"
    );
    assert_eq!(bindings.prepared[0].intensity, 0.25);
    assert_eq!(bindings.shading[0].colour, [0.5, 0.25, 0.125]);
    // The unsampled light is untouched, seed and colour alike.
    assert_eq!(bindings.prepared[1].intensity, 1.0);
    assert_eq!(bindings.shading[1].colour, [0.0, 0.0, 1.0]);
    // The published row rate and therefore the shadow weight follow.
    let object = bindings.object_state(1, [0.0; 3])?;
    assert_eq!(object.rows.len(), 1);
    assert_eq!(object.rows[0].rate, 0.25);
    assert_eq!(object.rows[0].shadow_weight, 0.25 * 70.0);
    assert!(bindings.summary().contains("map animation frame 407"));
    Ok(())
}

#[test]
fn a_live_intensity_below_the_activation_threshold_deactivates_the_light() -> io::Result<()> {
    use lycoris_render::lighting::{LightAnimationClock, LiveLightRate, LiveLightRates};
    let mut bindings = bindings()?;
    let below = f32::from_bits(0x38d1_b717) / 2.0;
    bindings.apply_live_light_rates(LiveLightRates {
        day_frame: 0.0,
        map_animation_frame: None,
        lights: vec![LiveLightRate {
            name: "group-one".to_owned(),
            clock: LightAnimationClock::DayFrame,
            frame: 0.0,
            intensity: Some(below),
            colour: None,
            colour_lanes: [None; 3],
            refusals: Vec::new(),
        }],
    })?;
    assert!(!bindings.prepared[0].eligibility.active);
    assert!(bindings.object_state(1, [0.0; 3])?.rows.is_empty());
    // Restoring an intensity at or above the threshold re-activates it.
    bindings.apply_live_light_rates(LiveLightRates {
        day_frame: 0.0,
        map_animation_frame: None,
        lights: vec![LiveLightRate {
            name: "group-one".to_owned(),
            clock: LightAnimationClock::DayFrame,
            frame: 0.0,
            intensity: Some(f32::from_bits(0x38d1_b717)),
            colour: None,
            colour_lanes: [None; 3],
            refusals: Vec::new(),
        }],
    })?;
    assert!(bindings.prepared[0].eligibility.active);
    assert_eq!(bindings.object_state(1, [0.0; 3])?.rows.len(), 1);
    Ok(())
}

/// A nonfinite live value is refused rather than silently multiplied into
/// the manager list.
#[test]
fn a_nonfinite_live_light_value_is_refused() -> io::Result<()> {
    use lycoris_render::lighting::{LightAnimationClock, LiveLightRate, LiveLightRates};
    let mut bindings = bindings()?;
    let result = bindings.apply_live_light_rates(LiveLightRates {
        day_frame: 0.0,
        map_animation_frame: None,
        lights: vec![LiveLightRate {
            name: "group-one".to_owned(),
            clock: LightAnimationClock::DayFrame,
            frame: 0.0,
            intensity: Some(f32::NAN),
            colour: None,
            colour_lanes: [None; 3],
            refusals: Vec::new(),
        }],
    });
    match result {
        Ok(notes) => panic!("a nonfinite intensity must be refused, got {notes:?}"),
        Err(error) => assert_eq!(error.kind(), io::ErrorKind::Unsupported),
    }
    assert_eq!(bindings.prepared[0].intensity, 1.0);
    Ok(())
}

#[test]
fn the_modifier_multiplies_then_truncates_to_whole_bytes() {
    // 129*0.5 = 64.5 truncates to 64, not rounds to 65.
    assert_eq!(modifier_quantise(129.0, 0.5), 64.0);
    // 200*2 = 400 clips to 255 before the truncation.
    assert_eq!(modifier_quantise(200.0, 2.0), 255.0);
    // 9*0.25 = 2.25 truncates to 2; a negative product clamps to 0.
    assert_eq!(modifier_quantise(9.0, 0.25), 2.0);
    assert_eq!(modifier_quantise(9.0, -1.0), 0.0);
    // An all-ones modifier is the identity on every byte.
    for byte in 0..=255u16 {
        assert_eq!(modifier_quantise(f32::from(byte), 1.0), f32::from(byte));
    }
}

#[test]
fn a_lens_flare_takes_its_parent_lights_colour_and_needs_its_streaks() {
    use lycoris_formats::lens_flare::{Element, FlareShape, LensFlare, Shape};
    let ghost = Element {
        position: 0.5,
        alpha: 1.0,
        shape: Shape::Iris {
            colour: 0x0080_8080,
            sides: 6,
            radius: 4.0,
            soft: 1.0,
        },
    };
    let flare = |elements: Vec<Element>, parent: Option<([f32; 3], f32)>| SceneLensFlare {
        owner: "map".to_owned(),
        tree_offset: 16,
        node_index: 3,
        position: [1.0, 2.0, 3.0],
        parent_light: parent.map(|_| 0),
        parent,
        definition: std::sync::Arc::new(LensFlare {
            colour: 0x0011_2233,
            intensity: 0.25,
            flag_23c: false,
            screen_wash: true,
            elements,
        }),
        streaks: None,
        coverage: None,
        actor_slot: None,
    };
    let mut bindings = LightBindings::empty("lens flare".to_owned());
    bindings.lens_flares = vec![
        flare(vec![ghost.clone()], Some(([1.0, 0.5, 0.0], 2.0))),
        flare(vec![ghost.clone()], None),
        flare(
            vec![Element {
                position: 0.0,
                alpha: 1.0,
                shape: Shape::Flare(FlareShape {
                    centre: 0,
                    edge: 0,
                    streaks: 1,
                    rays: 1,
                    length: [1.0; 2],
                    width: [1.0; 2],
                    length_jitter: 0.0,
                    width_jitter: 0.0,
                    step: 0.0,
                }),
            }],
            None,
        ),
    ];
    let sources = bindings.lens_flare_sources();
    // The streak flare has no flare layout yet and is left out.
    assert_eq!(sources.len(), 2);
    assert_eq!(sources[0].light.colour, 0x0000_7FFF);
    assert_eq!(sources[0].light.intensity, 2.0);
    assert_eq!(sources[1].light.colour, 0x0011_2233);
    assert_eq!(sources[1].light.intensity, 0.25);
    assert_eq!(sources[1].key, ("map".to_owned(), 16, 3));
    assert_eq!(sources[1].light.position, [1.0, 2.0, 3.0]);
}

/// A tree's hemisphere node with its flag set, then value types 332-335: the
/// hemisphere coefficients rebuild the ambient and the hemisphere row from
/// the stored colours; a tree without the node ignores them.
#[test]
fn stored_hemisphere_colours_rebuild_the_ambient_and_the_row() {
    let mut bindings = LightBindings::empty("hemisphere".to_owned());
    bindings.store_hemisphere([Some([1.0; 3]), None]);
    assert!(bindings.hemisphere.is_none());
    assert_eq!(bindings.hemisphere_390([0.1, 0.2, 0.3, 1.0]), None);
    bindings.install_hemisphere(Some(HemisphereNode {
        direction: [0.0, 1.0, 0.0],
        enabled: true,
        colours: lycoris_render::lighting::HemisphereColours {
            sky_370: [0.5, 0.5, 0.5],
            ground_380: [0.25, 0.25, 0.25],
        },
    }));
    bindings.store_hemisphere([Some([1.0, 0.75, 0.5]), Some([0.5, 0.25, 0.5])]);
    assert_eq!(
        bindings.hemisphere_390([0.1, 0.2, 0.3, 1.0]),
        Some([0.75, 0.5, 0.5, 1.0])
    );
    let row = bindings.hemisphere.map(|hemisphere| hemisphere.colour);
    assert_eq!(row, Some([0.25, 0.25, 0.0]));
}

/// A forgotten FilterTexture capture leaves its slot pending until the next
/// registration, which takes the same slot.
#[test]
fn a_forgotten_filter_texture_is_registered_again_in_its_slot() -> io::Result<()> {
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()));
    let Ok(adapter) = adapter else {
        return Ok(());
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))
        .map_err(io::Error::other)?;
    let mut library = MaterialLibrary::new(&device, &queue, 1 << 20)?;
    // Nothing names the slot yet, so nothing is pending.
    library.forget_filter_texture();
    assert!(!library.filter_texture_pending());
    let slot = library.filter_texture_material()?;
    let capture = device
        .create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: 4,
                height: 4,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
        .create_view(&Default::default());
    library.register_filter_texture(&device, &capture)?;
    assert!(!library.filter_texture_pending());
    library.forget_filter_texture();
    assert!(library.filter_texture_pending());
    library.register_filter_texture(&device, &capture)?;
    assert!(!library.filter_texture_pending());
    assert_eq!(library.filter_texture_index(), Some(slot));
    Ok(())
}

/// A lit receiver's byte replaces the planned CLAMP_1 on both axes: 2 repeats,
/// any other non-zero value clamps, and 0 keeps the plan.
#[test]
fn the_projector_byte_overrides_the_planned_address() {
    for planned in [AddressMode::Repeat, AddressMode::Clamp] {
        assert_eq!(planned.with_projector(0), planned);
        assert_eq!(planned.with_projector(2), AddressMode::Repeat);
        for byte in [1, 3, 255] {
            assert_eq!(planned.with_projector(byte), AddressMode::Clamp);
        }
    }
}

/// Every level of a texture filled from a staged picture reads back as the
/// texels that were staged, at widths whose rows are padded in the buffer
/// and at one whose rows are not.
#[test]
fn a_staged_picture_fills_a_texture_with_its_own_texels() -> io::Result<()> {
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()));
    let Ok(adapter) = adapter else {
        return Ok(());
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))
        .map_err(io::Error::other)?;
    for dimensions in [[12u32, 8u32], [64, 64], [200, 3]] {
        let pixels: Vec<[u8; 4]> = (0..dimensions[0] * dimensions[1])
            .map(|at| {
                [
                    at as u8,
                    (at >> 8) as u8,
                    (at * 7) as u8,
                    if at % 5 == 0 { 0 } else { 128 },
                ]
            })
            .collect();
        let mips = decode::box_mip_chain(dimensions, &pixels)?;
        let staged = StagedPicture::new(&device, dimensions, &pixels, &mips)
            .ok_or_else(|| io::Error::other("the picture was not staged"))?;
        assert!(staged.fits(&device, dimensions, &mips));
        // It also serves an upload that wants level 0 alone, and no other size.
        assert!(staged.fits(&device, dimensions, &[]));
        assert!(!staged.fits(&device, [dimensions[0] + 1, dimensions[1]], &mips));
        let level_0_only = StagedPicture::new(&device, dimensions, &pixels, &[])
            .ok_or_else(|| io::Error::other("level 0 was not staged"))?;
        assert!(!level_0_only.fits(&device, dimensions, &mips));

        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: dimensions[0],
                height: dimensions[1],
                depth_or_array_layers: 1,
            },
            mip_level_count: mips.len() as u32 + 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        staged.copy_into(&mut encoder, &texture, mips.len());
        queue.submit([encoder.finish()]);

        let levels = std::iter::once((dimensions[0], dimensions[1], pixels.as_slice())).chain(
            mips.iter()
                .map(|mip| (mip.width, mip.height, mip.pixels.as_slice())),
        );
        for (level, (width, height, expected)) in levels.enumerate() {
            let stride = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
            let readback = device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: u64::from(stride) * u64::from(height),
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            let mut encoder = device.create_command_encoder(&Default::default());
            encoder.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: level as u32,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyBufferInfo {
                    buffer: &readback,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(stride),
                        rows_per_image: Some(height),
                    },
                },
                wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );
            queue.submit([encoder.finish()]);
            let slice = readback.slice(..);
            let (sender, receiver) = std::sync::mpsc::channel();
            slice.map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.send(result);
            });
            device
                .poll(wgpu::PollType::Wait {
                    submission_index: None,
                    timeout: None,
                })
                .map_err(io::Error::other)?;
            receiver
                .recv()
                .map_err(io::Error::other)?
                .map_err(io::Error::other)?;
            let mapped = slice.get_mapped_range().map_err(io::Error::other)?;
            for (line, row) in expected.chunks_exact(width as usize).enumerate() {
                let at = line * stride as usize;
                assert_eq!(
                    &mapped[at..at + width as usize * 4],
                    row.as_flattened(),
                    "{dimensions:?} level {level} row {line}"
                );
            }
        }
    }
    Ok(())
}
