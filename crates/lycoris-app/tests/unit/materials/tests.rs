include!("../p12_palette_cache_tests.rs");
use super::*;
use lycoris_formats::{fps::Geometry, tgil::LightRecord};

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

#[test]
fn console_mode_is_the_gs_tex1_sampling_and_asks_for_no_chain() {
    assert_eq!(TextureFiltering::default(), TextureFiltering::Console);
    assert!(!TextureFiltering::Console.generates_mips());
    assert_eq!(
        TextureFiltering::Console.mipmap_filter(),
        wgpu::MipmapFilterMode::Nearest,
        "MXL = 0 has no second level to filter between"
    );
    for filter in [TextureFilter::Bilinear, TextureFilter::Nearest] {
        assert_eq!(TextureFiltering::Console.anisotropy(filter), 1);
    }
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

#[test]
fn every_mode_round_trips_through_the_string_it_persists_as() {
    for mode in TextureFiltering::ALL {
        assert_eq!(TextureFiltering::parse(mode.setting()), Some(mode));
        assert!(!mode.label().is_empty());
    }
    assert_eq!(TextureFiltering::parse("wat"), None);
}

/// The process-wide selection starts on the console's sampling, and the
/// code it is carried as round-trips for every mode.
///
/// The selection itself is deliberately **not** mutated here: it is what
/// [`crate::scene_pass::SceneOptions::default`] reads, so writing it from
/// one test would reach every other test running beside it.
#[test]
fn the_process_wide_selection_defaults_to_the_console() {
    assert_eq!(TextureFiltering::active(), TextureFiltering::Console);
    for mode in TextureFiltering::ALL {
        assert_eq!(TextureFiltering::from_code(mode.code()), mode);
    }
    assert_eq!(
        TextureFiltering::from_code(200),
        TextureFiltering::Console,
        "an unknown code is the console's sampling, never a guess"
    );
}

/// Under the default, `upload` writes exactly one level per image — the
/// same single `write_texture` the path made before the option existed —
/// and generates no mip texels at all.
#[test]
#[ignore = "requires GPU; verifies the default uploads exactly what it did before"]
fn console_mode_uploads_one_level_and_no_mip_texels() -> io::Result<()> {
    let (device, queue) = test_device().ok_or_else(|| io::Error::other("GPU required"))?;
    let mut library = MaterialLibrary::new(&device, &queue, 1 << 20)?;
    assert_eq!(library.filtering(), TextureFiltering::Console);
    let image = fis::RgbaImage {
        dimensions: [64, 32],
        pixels: vec![[128, 64, 32, 128]; 64 * 32],
        alpha: fis::AlphaScale::GsStored,
    };
    // The neutral bind is the library's one prior upload: one texel.
    assert_eq!(library.uploaded_texels(), 1);
    library.upload(&device, &queue, &image, AddressMode::Repeat)?;
    assert_eq!(library.mip_texels(), 0);
    assert_eq!(library.uploaded_texels(), 1 + 64 * 32);
    Ok(())
}

/// `Mipmapped` and `Anisotropic` build the whole chain from the resolved
/// RGBA, and a particle image keeps the console sampler and its single
/// level in every mode.
#[test]
#[ignore = "requires GPU; verifies the generated chain and the particle exemption"]
fn a_filtered_mode_builds_the_chain_but_leaves_particles_alone() -> io::Result<()> {
    let (device, queue) = test_device().ok_or_else(|| io::Error::other("GPU required"))?;
    let image = fis::RgbaImage {
        dimensions: [64, 32],
        pixels: vec![[128, 64, 32, 128]; 64 * 32],
        alpha: fis::AlphaScale::GsStored,
    };
    // 32x16 + 16x8 + 8x4 + 4x2 + 2x1 + 1x1 = 682 texels above level 0.
    let expected_mips = 32 * 16 + 16 * 8 + 8 * 4 + 4 * 2 + 2 + 1;
    for mode in [
        TextureFiltering::Mipmapped,
        TextureFiltering::Anisotropic(Anisotropy::X16),
    ] {
        let mut library = MaterialLibrary::new_with_filter(
            &device,
            &queue,
            1 << 20,
            TextureFilter::Bilinear,
            mode,
        )?;
        library.upload(&device, &queue, &image, AddressMode::Repeat)?;
        assert_eq!(library.mip_texels(), expected_mips, "{mode:?}");
        assert_eq!(
            library.uploaded_texels(),
            1 + 64 * 32 + expected_mips,
            "{mode:?}"
        );
        // The particle path takes the console sampler and one level only.
        library.upload_console(&device, &queue, &image, AddressMode::Repeat)?;
        assert_eq!(library.mip_texels(), expected_mips, "{mode:?}");
    }
    Ok(())
}

/// A particle image's bind slot is live across a layout replacement, and
/// only [`MaterialLibrary::retain_particle_sources`] retires it.
///
/// Before this, `retain_packages` built its liveness set from `cache`
/// alone, so the slot a particle image occupied was freed while
/// `particle_cache` still named it; the replacement's first `upload` took
/// that hole, and the next `resolve_particle` returned the cached index 窶・
/// now another image's. The particle draw kept its vertices, its order and
/// its material index and sampled a different texture, which is the
/// texture-identity regression this test prevents.
#[test]
#[ignore = "requires GPU; verifies a particle bind survives layout retirement"]
fn layout_retirement_keeps_particle_binds_and_retires_only_unwanted_sources() -> io::Result<()> {
    let (device, queue) = test_device().ok_or_else(|| io::Error::other("GPU required"))?;
    let mut library = MaterialLibrary::new(&device, &queue, 64)?;
    let image = fis::RgbaImage {
        dimensions: [1, 1],
        pixels: vec![[128, 64, 32, 128]],
        alpha: fis::AlphaScale::GsStored,
    };
    // One record image belonging to a package the next layout drops, and
    // one particle image, which belongs to no package at all.
    let id = library.register_package("dropped", &[1, 2])?;
    let record = library.upload(&device, &queue, &image, AddressMode::Repeat)?;
    library.remaining_pixels -= 1;
    library.cache.insert(
        (
            id,
            0,
            [0, 0],
            AddressMode::Repeat,
            palette_morph::LiveParameters::default(),
            Vec::new(),
            library.filtering,
        ),
        record,
    );
    let particle = library.upload(&device, &queue, &image, AddressMode::Repeat)?;
    library.remaining_pixels -= 1;
    let key = (
        "particle-source-digest".to_owned(),
        743_552,
        0,
        library.filtering,
    );
    library.particle_cache.insert(key.clone(), particle);
    assert_ne!(record, particle);

    let mut staged = library.clone();
    staged.retain_packages(&std::collections::BTreeSet::new());
    // The record's slot is freed and refunded; the particle's is not, and
    // the cache that names it still resolves to the image it named.
    assert!(staged.bind(record).is_none());
    assert!(staged.bind(particle).is_some());
    assert_eq!(staged.particle_cache.get(&key), Some(&particle));
    // The replacement's own uploads must not be handed that slot.
    let next = staged.upload(&device, &queue, &image, AddressMode::Repeat)?;
    assert_ne!(next, particle);
    assert!(staged.bind(particle).is_some());
    assert_eq!(
        staged.resolve_particle(
            &device,
            &queue,
            ParticleImageRequest {
                source: &[],
                digest: "particle-source-digest",
                fis_offset: 743_552,
                csa: 0,
                address: AddressMode::Repeat,
            },
        )?,
        particle,
        "a cache hit must name the image it cached, not a recycled slot"
    );

    // A source the incoming picture no longer draws is retired here, and
    // only here: the slot comes back and the pixels are refunded.
    let before = staged.remaining_pixels;
    staged.retain_particle_sources(&std::collections::BTreeSet::new());
    assert!(staged.particle_cache.is_empty());
    assert!(staged.bind(particle).is_none());
    assert_eq!(staged.remaining_pixels, before + 1);
    // A source it still draws is kept.
    let mut kept = library.clone();
    kept.retain_particle_sources(&std::collections::BTreeSet::from([
        "particle-source-digest".to_owned(),
    ]));
    assert!(kept.bind(particle).is_some());
    assert_eq!(kept.particle_cache.get(&key), Some(&particle));
    Ok(())
}

#[test]
#[ignore = "requires GPU; verifies texture retirement and generational identity"]
fn layout_retirement_reuses_bind_slots_without_reusing_package_ids() -> io::Result<()> {
    let (device, queue) = test_device().ok_or_else(|| io::Error::other("GPU required"))?;
    let mut library = MaterialLibrary::new(&device, &queue, 64)?;
    let image = fis::RgbaImage {
        dimensions: [1, 1],
        pixels: vec![[128, 64, 32, 128]],
        alpha: fis::AlphaScale::GsStored,
    };
    let mut last_id = None;
    for _ in 0..64 {
        let id = library.register_package("same label", &[1, 2])?;
        assert!(last_id.is_none_or(|previous| id > previous));
        let bind = library.upload(&device, &queue, &image, AddressMode::Repeat)?;
        library.remaining_pixels -= 1;
        library.cache.insert(
            (
                id,
                0,
                [0, 0],
                AddressMode::Repeat,
                palette_morph::LiveParameters::default(),
                Vec::new(),
                library.filtering,
            ),
            bind,
        );
        assert_eq!(bind, 1);
        let mut staged = library.clone();
        staged.retain_packages(&std::collections::BTreeSet::new());
        assert!(
            library.bind(bind).is_some(),
            "staging must preserve the old layout"
        );
        assert_eq!(staged.binds.len(), 1);
        assert_eq!(staged.remaining_pixels, 64);
        assert!(staged.identity(id).is_none());
        assert!(staged.cache.is_empty());
        library = staged;
        last_id = Some(id);
    }
    Ok(())
}

fn geometry(colours: Option<Vec<[u8; 4]>>) -> Geometry {
    Geometry {
        record_offset: 0,
        positions: vec![[0.0; 3], [1.0; 3]],
        triangles: Vec::new(),
        colours,
        normals: None,
        uvs: None,
    }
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

/// The shadow view of the same rows: candidates keep the manager identity,
/// the weight is the row rate times the authored scale, and the projection
/// light is the cached one for the record's kind.
#[test]
fn shadow_candidates_follow_the_accepted_rows() -> io::Result<()> {
    let bindings = bindings()?;
    let object = bindings.object_state(3, [0.0; 3])?;
    let candidates = bindings.shadow_candidates(&object.rows)?;
    assert_eq!(candidates.len(), 2);
    for (candidate, row) in candidates.iter().zip(&object.rows) {
        assert!(candidate.casts_shadow);
        assert!(!candidate.require_above);
        assert_eq!(candidate.world_y, 10.0);
        assert_eq!(candidate.weight, row.shadow_weight);
        // rate 1.0 times the authored +0xB8 scale of 70.
        assert_eq!(candidate.weight, 70.0);
    }
    assert!(matches!(
        bindings.shadow_light(&object.rows[0])?,
        lycoris_assets::shadow::Light::Directional([0.0, 1.0, 0.0])
    ));
    assert!(bindings.summary().contains("2 authored lights from test"));
    Ok(())
}

/// A package with no light node produces no bindings at all, rather than an
/// empty manager that would silently shade everything to nothing.
#[test]
fn a_package_without_lights_binds_nothing() -> io::Result<()> {
    assert!(LightBindings::from_packages("empty", &[])?.is_none());
    Ok(())
}

#[test]
fn an_effect_tree_appends_its_light_nodes_to_the_manager_list() -> io::Result<()> {
    use lycoris_formats::{
        source::{DEFAULT_READ_LIMIT, open_source},
        vfs,
    };
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        println!("skipped: LYCORIS_GAME_PATH unset");
        return Ok(());
    };
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let mut files = vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let effect = files.read(&"2354#0.1/1~0".parse().map_err(io::Error::other)?)?;
    let jack = files.read(&"1207#0.1/1~0".parse().map_err(io::Error::other)?)?;
    let mut bindings = LightBindings::empty("test".to_owned());
    let root = lycoris_assets::transform::NodeMatrices {
        base: IDENTITY,
        world: IDENTITY,
    };
    // A character package with no light node contributes no row, so the
    // picture path can retire it after one look.
    assert!(
        bindings
            .extend_from_tree("jack", &jack, root, &[])?
            .is_empty()
    );
    assert!(bindings.lights.is_empty());

    // The clip's own light channels, as `2354#5.1/2` (ids 50, float) and
    // `2354#6.1/2` (id 53, vector) carry them.
    let drives = vec![
        lycoris_render::lighting::TreeLightDrive {
            name: "Light_Map".to_owned(),
            intensity: Some(0.454_715_6),
            colour: [Some(0.509_864_1), Some(0.768_780_8), Some(0.877_916_2)],
        },
        lycoris_render::lighting::TreeLightDrive {
            name: "Light_chr".to_owned(),
            intensity: Some(0.181_886_3),
            colour: [Some(0.509_864_1), Some(0.768_780_8), Some(0.877_916_2)],
        },
    ];
    let notes = bindings.extend_from_tree("effect 4228", &effect, root, &drives)?;
    assert_eq!(notes.len(), 2, "two light nodes, two rows: {notes:?}");
    assert!(
        notes
            .iter()
            .all(|(identity, note)| !identity.is_empty() && !note.is_empty())
    );
    assert_eq!(bindings.lights.len(), 2);
    assert_eq!(bindings.prepared.len(), 2);
    assert_eq!(bindings.shading.len(), 2);
    let names: Vec<&str> = bindings
        .lights
        .iter()
        .filter_map(|light| light.name.as_deref())
        .collect();
    assert_eq!(names, ["Light_Map", "Light_chr"]);

    let map_light = &bindings.lights[0];
    for (value, expected) in map_light
        .base
        .position
        .iter()
        .take(3)
        .zip([2172.42, -3352.181, 14454.265])
    {
        assert!((value - expected).abs() < 0.01, "{value} vs {expected}");
    }
    for (value, expected) in
        map_light
            .base
            .direction
            .iter()
            .take(3)
            .zip([0.030_849_7, 0.217_131, -0.975_654_8])
    {
        assert!((value - expected).abs() < 1e-5, "{value} vs {expected}");
    }

    assert_eq!(map_light.record.kind, 0);
    assert_eq!(map_light.record.group_mask, 2);
    assert_eq!(bindings.lights[1].record.group_mask, 1);
    assert!(bindings.prepared.iter().all(|light| light.guaranteed));

    assert!(
        (bindings.prepared[0].intensity - 0.454_715_6).abs() < 1e-6,
        "{}",
        bindings.prepared[0].intensity
    );
    assert!(bindings.prepared[0].eligibility.active);
    assert!(bindings.prepared[1].eligibility.active);

    let character = bindings.object_state(1, [2172.0, -3000.0, 14000.0])?;
    assert_eq!(character.rows.len(), 1);
    assert_eq!(character.rows[0].index, 1);
    let map_object = bindings.object_state(2, [2172.0, -3000.0, 14000.0])?;
    assert_eq!(map_object.rows.len(), 1);
    assert_eq!(map_object.rows[0].index, 0);
    assert!(bindings.object_state(4, [0.0; 3])?.rows.is_empty());

    let mut authored = LightBindings::empty("test".to_owned());
    authored.extend_from_tree("effect 4228", &effect, root, &[])?;
    assert!(
        (authored.prepared[0].intensity - 0.000_560_145_9).abs() < 1e-9,
        "{}",
        authored.prepared[0].intensity
    );
    assert!(authored.prepared[0].intensity < bindings.prepared[0].intensity / 800.0);
    Ok(())
}

#[test]
fn posed_actor_light_world_reaches_real_tree_and_shading_key() -> io::Result<()> {
    use lycoris_engine::{
        actors::ActorId,
        animation_driver::{TRACK_NAME_BYTES, TrackPose},
        session::{ActorPosePresentation, PosePage, PublishedTrack},
    };
    use lycoris_formats::{
        chain,
        source::{DEFAULT_READ_LIMIT, open_source},
        ssf, vfs,
    };
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        println!("skipped: LYCORIS_GAME_PATH unset");
        return Ok(());
    };
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let mut files = vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let effect = files.read(&"2354#0.1/1~0".parse().map_err(io::Error::other)?)?;
    let segments = chain::segments(&effect, 65536)?;
    let segment = segments
        .iter()
        .find(|segment| segment.magic == *b"FSS\0")
        .ok_or_else(|| io::Error::other("effect FSS absent"))?;
    let tree = ssf::parse(segment, 65536, 65536)?;
    let light = lycoris_assets::lights::bind(&tree, &segments, 65536)?
        .into_iter()
        .find(|light| {
            light
                .name
                .is_some_and(|name| name.starts_with(b"Light_Map"))
        })
        .ok_or_else(|| io::Error::other("Light_Map absent"))?;
    assert!(
        light.target_node.is_some(),
        "test requires a targeted light"
    );
    let root = lycoris_assets::transform::NodeMatrices {
        base: IDENTITY,
        world: IDENTITY,
    };
    let posed =
        |roll: Option<f32>, retained: Option<f32>| -> io::Result<lycoris_render::pose::ScenePose> {
            let mut name = [0; TRACK_NAME_BYTES];
            name[..9].copy_from_slice(b"Light_Map");
            let publication = ActorPosePresentation {
                actor: ActorId {
                    index: 0,
                    generation: 1,
                },
                clip: None,
                frame: 0.0,
                blend: 0.0,
                refusals: 0,
                blended_channels: 0,
                unbound_channels: 0,
                cut_channels: 0,
                tracks: PosePage::shared(vec![PublishedTrack {
                    name,
                    pose: TrackPose {
                        position: Some([2000.0, -3352.181, 14454.265]),
                        target_roll: roll,
                        ..TrackPose::default()
                    },
                }]),
                billboards: Vec::new(),
                object_colours: None,
                link_parents: Vec::new(),
                target_rolls: retained
                    .map(|value| {
                        vec![lycoris_engine::session::PublishedTargetRoll {
                            object: lycoris_engine::animation_colour::ColourObjectId {
                                tree_offset: segment.offset,
                                node: light.node_index,
                            },
                            name,
                            value,
                        }]
                    })
                    .unwrap_or_default(),
                dynamics: Vec::new(),
                truncated: 0,
            };
            let (pose, stats) = lycoris_render::pose::ScenePose::from_published(
                &tree,
                segment.offset,
                &lycoris_render::published::PublishedActor::from_pose(&publication),
            )?;
            assert_eq!(stats.bound, 1);
            Ok(pose)
        };
    let mut authored = LightBindings::empty("test".into());
    authored.extend_from_tree("effect", &effect, root, &[])?;
    let mut zero = LightBindings::empty("test".into());
    zero.extend_from_tree_posed("effect", &effect, root, &[], Some(&posed(Some(0.0), None)?))?;
    let mut rolled = LightBindings::empty("test".into());
    rolled.extend_from_tree_posed("effect", &effect, root, &[], Some(&posed(Some(0.5), None)?))?;
    let index = authored
        .lights
        .iter()
        .position(|row| row.name.as_deref() == Some("Light_Map"))
        .ok_or_else(|| io::Error::other("Light_Map manager row absent"))?;
    assert_ne!(
        authored.lights[index].base.position,
        zero.lights[index].base.position
    );
    assert_ne!(
        zero.lights[index].base.direction,
        rolled.lights[index].base.direction
    );
    assert_ne!(
        zero.shading[index].cached_direction,
        rolled.shading[index].cached_direction
    );
    assert_ne!(zero.shading_digest(), rolled.shading_digest());
    let mut retained = LightBindings::empty("test".into());
    retained.extend_from_tree_posed(
        "effect",
        &effect,
        root,
        &[],
        Some(&posed(None, Some(0.5))?),
    )?;
    assert_eq!(
        retained.shading_digest(),
        rolled.shading_digest(),
        "a no-roll clip must keep the applied object+0x214 value"
    );
    Ok(())
}
#[test]
fn actor_light_drive_reaches_real_tree_record_and_shading() -> io::Result<()> {
    use lycoris_formats::{
        source::{DEFAULT_READ_LIMIT, open_source},
        vfs,
    };
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        println!("skipped: LYCORIS_GAME_PATH unset");
        return Ok(());
    };
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let mut files = vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let effect = files.read(&"2354#0.1/1~0".parse().map_err(io::Error::other)?)?;
    let root = lycoris_assets::transform::NodeMatrices {
        base: IDENTITY,
        world: IDENTITY,
    };
    let mut authored = LightBindings::empty("test".to_owned());
    authored.extend_from_tree("effect 4228", &effect, root, &[])?;
    let authored_colour = authored.lights[0].record.colour;
    let mut driven = LightBindings::empty("test".to_owned());
    driven.extend_from_tree(
        "effect 4228",
        &effect,
        root,
        &[lycoris_render::lighting::TreeLightDrive {
            name: "Light_Map".to_owned(),
            intensity: Some(0.454_715_6),
            colour: [Some(0.1), Some(0.0), Some(0.3)],
        }],
    )?;
    assert_eq!(driven.lights[0].record.colour, [0.1, 0.0, 0.3]);
    assert_eq!(driven.shading[0].colour, [0.1, 0.0, 0.3]);
    assert!(driven.prepared[0].eligibility.active);
    let mut nonzero = driven.clone();
    nonzero.shading[0].colour[1] = 0.2;
    assert_ne!(
        driven.shading_digest(),
        nonzero.shading_digest(),
        "an explicit zero light lane changes ScenePass's light key"
    );
    let mut partial = LightBindings::empty("test".to_owned());
    partial.extend_from_tree(
        "effect 4228",
        &effect,
        root,
        &[lycoris_render::lighting::TreeLightDrive {
            name: "Light_Map".to_owned(),
            intensity: Some(0.454_715_6),
            colour: [None, Some(0.0), None],
        }],
    )?;
    assert_eq!(
        partial.lights[0].record.colour,
        [authored_colour[0], 0.0, authored_colour[2]]
    );
    assert_ne!(
        partial.shading_digest(),
        driven.shading_digest(),
        "partial and whole writes with the same intensity must re-shade"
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
            && note.contains("light+0x22C")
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
fn the_uncovered_quantisation_is_the_stored_byte() {
    for byte in 0..=u8::MAX {
        assert_eq!(
            quantise_stored_colour([byte, byte, byte, byte], None),
            [byte; 4],
            "stored byte {byte}"
        );
    }
    assert_eq!(VERTEX_COLOUR_CLAMP, 255.0);
}

#[test]
fn the_shading_digest_moves_with_the_live_rate_and_with_the_ambient() -> io::Result<()> {
    use lycoris_render::lighting::{LightAnimationClock, LiveLightRate, LiveLightRates};
    let base = bindings()?;
    let before = base.shading_digest();
    assert_eq!(
        before,
        bindings()?.shading_digest(),
        "it is a pure function"
    );

    let rate = |intensity: f32| LiveLightRates {
        day_frame: 34.2952,
        map_animation_frame: Some(407.0),
        lights: vec![LiveLightRate {
            name: "group-one".to_owned(),
            clock: LightAnimationClock::MapAnimation,
            frame: 407.0,
            intensity: Some(intensity),
            colour: None,
            colour_lanes: [None; 3],
            refusals: Vec::new(),
        }],
    };
    let mut moved = base.clone();
    moved.apply_live_light_rates(rate(0.25))?;
    assert_ne!(moved.shading_digest(), before, "a moved intensity re-keys");

    // The console's own step: one tick of the map animation clock on map 6
    // moves `Omni_c01` by about 1%, and a digest that only noticed large
    // changes would drop it.
    let mut nudged = base.clone();
    nudged.apply_live_light_rates(rate(1.0 - f32::EPSILON))?;
    assert_ne!(nudged.shading_digest(), before, "one ulp still re-keys");

    // The ambient is the other manager-wide input a record's colour reads.
    let mut ambient = base.clone();
    ambient.ambient = [0.8190716, 0.80970204, 0.7365365, 1.0];
    assert_ne!(ambient.shading_digest(), before);

    // A field no rewrite reads must not re-key: the source label is a
    // report string.
    let mut relabelled = base.clone();
    relabelled.source = "another address".to_owned();
    assert_eq!(relabelled.shading_digest(), before);

    let mut positioned = base.clone();
    positioned.prepared[0].base.position[0] += 1.0;
    assert_ne!(positioned.shading_digest(), before);
    let mut directed = base.clone();
    directed.prepared[0].base.direction[0] += 1.0;
    assert_ne!(directed.shading_digest(), before);
    Ok(())
}

#[test]
fn saf_light_pose_reaches_every_manager_list() -> io::Result<()> {
    use lycoris_formats::{
        source::{DEFAULT_READ_LIMIT, open_source},
        vfs,
    };
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        println!("skipped: LYCORIS_GAME_PATH unset");
        return Ok(());
    };
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let mut files = vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let scene = files.read(&"212/3~0".parse().map_err(io::Error::other)?)?;
    let animation = files.read(&"212/4~0".parse().map_err(io::Error::other)?)?;
    let mut bindings = LightBindings::from_packages("map 6", &[&scene])?
        .ok_or_else(|| io::Error::other("no map lights"))?;
    let before = bindings.shading_digest();
    let pose = lycoris_render::map_pose::sample_map_pose(
        &scene,
        Some(&animation),
        65536,
        lycoris_formats::fas::Limits::default(),
        34.29516,
        Some(407.0),
    )?
    .ok_or_else(|| io::Error::other("no map pose"))?;
    bindings.apply_map_pose(&pose)?;
    assert_ne!(before, bindings.shading_digest());
    for (index, light) in bindings.lights.iter().enumerate() {
        let expected = pose
            .matrices
            .get(light.node_index)
            .and_then(Option::as_ref)
            .ok_or_else(|| io::Error::other("no light matrix"))?;
        let base = lycoris_assets::lights::BaseParameters::from_world(&expected.world)?;
        assert_eq!(light.base.position, base.position);
        assert_eq!(bindings.prepared[index].base.position, base.position);
        assert_eq!(bindings.prepared[index].base.direction, base.direction);
        assert_eq!(
            bindings.shading[index].world_position,
            [base.position[0], base.position[1], base.position[2]]
        );
        assert_eq!(
            bindings.shading[index].cached_direction,
            [base.direction[0], base.direction[1], base.direction[2]]
        );
    }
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
fn a_record_without_a_colour_packet_is_neutral_white_at_128() -> io::Result<()> {
    let colours = record_colours(&geometry(None), 0, None)?;
    assert_eq!(colours, vec![[128; 4]; 2]);
    Ok(())
}

#[test]
fn the_stored_byte_survives_unchanged_without_a_modifier() -> io::Result<()> {
    let stored = vec![[255, 0, 200, 128], [1, 2, 3, 4]];
    let colours = record_colours(&geometry(Some(stored.clone())), 0, None)?;
    assert_eq!(colours, stored);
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
fn the_scale_flag_resolution_is_the_packages_own_record() -> io::Result<()> {
    use lycoris_assets::transform::ScaleFlagMode;
    use lycoris_render::map_scene::ScaleFlagPolicy;
    let package = |kind_word: Option<u32>| -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(&2u32.to_le_bytes()); // tree header
        body.extend_from_slice(&0u32.to_le_bytes()); // flags: no names
        body.extend_from_slice(&0u32.to_le_bytes()); // node count
        if let Some(word) = kind_word {
            body.extend_from_slice(&lycoris_render::ambient::OPCODE.to_le_bytes());
            let mut record = vec![0u8; lycoris_render::ambient::RECORD_BYTES];
            record[0x1c..0x20].copy_from_slice(&word.to_le_bytes());
            body.extend_from_slice(&record);
        }
        body.extend_from_slice(&1u32.to_le_bytes()); // end of stream
        let mut out = Vec::new();
        out.extend_from_slice(b"FSS\0");
        out.extend_from_slice(&u32::try_from(body.len()).unwrap_or(0).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&body);
        out
    };
    let mode = |bytes: &[u8], policy| -> io::Result<ScaleFlagMode> {
        let segments = lycoris_formats::chain::segments(bytes, 16)?;
        package_scale_flag_mode(&segments, policy)
    };
    // No record at all: every character package before the correction.
    assert_eq!(
        mode(&package(None), ScaleFlagPolicy::Archive)?,
        ScaleFlagMode::ForceInherit
    );
    // `+0x1D == 0`: the record exists and leaves the byte clear.
    assert_eq!(
        mode(&package(Some(0x0000_000b)), ScaleFlagPolicy::Archive)?,
        ScaleFlagMode::ForceInherit
    );

    assert_eq!(
        mode(&package(Some(0x0000_010b)), ScaleFlagPolicy::Archive)?,
        ScaleFlagMode::Authored
    );
    // The switch is a switch: it pins every package to the second reading.
    assert_eq!(
        mode(&package(Some(0x0000_010b)), ScaleFlagPolicy::ForceInherit)?,
        ScaleFlagMode::ForceInherit
    );
    // A package with no lights has no light state of its own, whichever
    // reading composed it.
    assert!(LightBindings::from_packages("empty", &[])?.is_none());
    assert!(
        LightBindings::from_packages_with_policy(
            "no lights",
            &[&package(Some(0x0000_010b))],
            ScaleFlagPolicy::Archive,
        )?
        .is_none()
    );
    Ok(())
}

/// Real assets. Map 6's light bindings must be **identical** under both
/// readings 窶・every parented node of every shipped US map archive already
/// carries at least one `0x1C0` bit, so `ori 0x1C0` was a no-op on map
/// geometry 窶・while the character package `1209#0.1/1~0` carries its own
/// opcode-4 record and therefore composes with authored flags, which does
/// move nodes. Skips with a printed reason without `LYCORIS_GAME_PATH`.
#[test]
fn map_six_light_bindings_are_unchanged_by_the_per_package_rule() -> io::Result<()> {
    use lycoris_assets::transform::{self, ScaleFlagMode};
    use lycoris_formats::{
        source::{DEFAULT_READ_LIMIT, open_source},
        vfs::{Address, Vfs},
    };
    use lycoris_render::map_scene::ScaleFlagPolicy;
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH").map(std::path::PathBuf::from) else {
        println!("skipped: LYCORIS_GAME_PATH is not set");
        return Ok(());
    };
    if !path.exists() {
        println!("skipped: LYCORIS_GAME_PATH {} is absent", path.display());
        return Ok(());
    }
    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    let limit = DEFAULT_READ_LIMIT as usize;
    let mut vfs = Vfs::new(source.as_ref(), limit);
    let read = |vfs: &mut Vfs<'_>, address: &str| -> io::Result<Vec<u8>> {
        let parsed: Address = address
            .parse()
            .map_err(|_| io::Error::other("bad VFS address"))?;
        vfs.read(&parsed)
    };

    // Map 6 (`212/3~0`), the capture's lighting package and receiver.
    let map = read(&mut vfs, "212/3~0")?;
    let segments = lycoris_formats::chain::segments(&map, 65536)?;
    assert_eq!(
        package_scale_flag_mode(&segments, ScaleFlagPolicy::Archive)?,
        ScaleFlagMode::Authored,
        "map 6 sets scene asset handler+0x9E"
    );
    let archive =
        LightBindings::from_packages_with_policy("212/3~0", &[&map], ScaleFlagPolicy::Archive)?
            .ok_or_else(|| io::Error::other("map 6 has no authored lights"))?;
    let forced = LightBindings::from_packages_with_policy(
        "212/3~0",
        &[&map],
        ScaleFlagPolicy::ForceInherit,
    )?
    .ok_or_else(|| io::Error::other("map 6 has no authored lights"))?;
    assert_eq!(archive.lights.len(), forced.lights.len());
    for (a, f) in archive.lights.iter().zip(&forced.lights) {
        assert_eq!(a.node_index, f.node_index);
        assert_eq!(a.name, f.name);

        assert_eq!(
            a.base, f.base,
            "map 6 light {:?} moved under the per-package rule",
            a.name
        );
    }

    // The character package sets the byte too, and there the rule bites:
    // some of its parented nodes have all three `0x1C0` bits clear.
    let character = read(&mut vfs, "1209#0.1/1~0")?;
    let segments = lycoris_formats::chain::segments(&character, 65536)?;
    assert_eq!(
        package_scale_flag_mode(&segments, ScaleFlagPolicy::Archive)?,
        ScaleFlagMode::Authored,
        "1209 carries its own opcode-4 record"
    );
    assert!(
        LightBindings::from_packages_with_policy(
            "1209#0.1/1~0",
            &[&character],
            ScaleFlagPolicy::Archive,
        )?
        .is_none(),
        "a character package has no light state of its own"
    );
    let root = transform::translated_root([0.; 3])?;
    let mut moved = 0usize;
    for segment in segments.iter().filter(|s| s.magic == *b"FSS\0") {
        let tree = lycoris_formats::ssf::parse(segment, 65536, 65536)?;
        let authored = transform::evaluate_tree(&tree, root, ScaleFlagMode::Authored, 65536)?;
        let inherit = transform::evaluate_tree(&tree, root, ScaleFlagMode::ForceInherit, 65536)?;
        for (a, f) in authored.iter().zip(&inherit) {
            if let (Some(a), Some(f)) = (a, f)
                && a.world != f.world
            {
                moved += 1;
            }
        }
    }
    println!("1209 nodes moved by the authored reading: {moved}");
    assert!(
        moved > 0,
        "1209's authored flags must differ from the forced ones"
    );
    Ok(())
}

/// The digest is FNV-1a 64 and is stated as such, so it is checked against
/// the function's own published vectors rather than against itself.
#[test]
fn the_content_digest_is_fnv_1a_64() {
    assert_eq!(content_digest(b""), 0xcbf2_9ce4_8422_2325);
    assert_eq!(content_digest(b"a"), 0xaf63_dc4c_8601_ec8c);
    assert_eq!(content_digest(b"foobar"), 0x8594_4171_f739_67e8);
    assert_ne!(content_digest(b"1209"), content_digest(b"1585"));
}

/// A GPU device for the resolve test, or `None` with a printed reason.
///
/// `PRIMARY` rather than a named backend: this test measures a cache key,
/// not a backend, and every capture states its own adapter separately.
fn test_device() -> Option<(wgpu::Device, wgpu::Queue)> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    match pollster::block_on(instance.request_adapter(&Default::default())) {
        Ok(adapter) => match pollster::block_on(adapter.request_device(&Default::default())) {
            Ok(pair) => Some(pair),
            Err(error) => {
                println!("skipped: no GPU device ({error})");
                None
            }
        },
        Err(error) => {
            println!("skipped: no GPU adapter ({error})");
            None
        }
    }
}

/// One `(package-local segment index, texture id, address mode)` a
/// package's FPS chain offers 窶・the triple the old cache key was.
type LocalSlot = (usize, u32, AddressMode);

/// One package loaded for the collision search: its address, its bytes and
/// every slot it offers.
type LoadedPackage<'a> = (&'a str, Vec<u8>, Vec<LocalSlot>);

/// Every [`LocalSlot`] one package's FPS chain offers, in chain order.
fn local_slots(package: &[u8]) -> io::Result<Vec<LocalSlot>> {
    let segments = lycoris_formats::chain::segments(package, 65536)?;
    let mut slots = Vec::new();
    for (segment_index, segment) in segments.iter().enumerate() {
        if segment.magic != *b"FPS\0" {
            continue;
        }
        let address = address_mode(segment);
        for entry in texture::entries(package, segment, 65536)? {
            let Ok(id) = u32::try_from(entry.id) else {
                continue;
            };
            slots.try_reserve(1).map_err(io::Error::other)?;
            slots.push((segment_index, id, address));
        }
    }
    Ok(slots)
}

/// Resolve one `(segment, id, address)` slot of one package, under a fresh
/// package identity.
fn resolve_slot(
    library: &mut MaterialLibrary,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    package: &[u8],
    slot: LocalSlot,
) -> io::Result<usize> {
    let (segment_index, id, address) = slot;
    let owner = library.register_package(label, package)?;
    let segments = lycoris_formats::chain::segments(package, 65536)?;
    let segment = segments
        .get(segment_index)
        .ok_or_else(|| io::Error::other("shared slot names no segment"))?;
    let entries = texture::entries(package, segment, 65536)?;
    library.resolve(
        device,
        queue,
        package,
        SlotRequest {
            package: owner,
            segment_index,
            segment,
            entries: &entries,
            slot: 0,
            reference: [id, 0],
            address,
            palette_morph: palette_morph::LiveParameters::default(),
            palette_records: &[],
        },
    )
}

#[test]
fn two_packages_sharing_a_local_slot_resolve_to_distinct_textures() -> io::Result<()> {
    use lycoris_formats::{
        source::{DEFAULT_READ_LIMIT, open_source},
        vfs::{Address, Vfs},
    };
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH").map(std::path::PathBuf::from) else {
        println!("skipped: LYCORIS_GAME_PATH is not set");
        return Ok(());
    };
    if !path.exists() {
        println!("skipped: LYCORIS_GAME_PATH {} is absent", path.display());
        return Ok(());
    }
    let Some((device, queue)) = test_device() else {
        return Ok(());
    };
    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    let mut vfs = Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    // Map 312's scene chain and the four characters wave 3 draws in it,
    // then the two inspected model packages.
    let addresses = [
        "518/3~0",
        "1207#0.1/1~0",
        "1540#0.1/1~0",
        "1541#0.1/1~0",
        "1567#0.1/1~0",
        "1209#0.1/1~0",
        "1585#0.1/1~0",
    ];
    let mut loaded: Vec<LoadedPackage<'_>> = Vec::new();
    loaded
        .try_reserve(addresses.len())
        .map_err(io::Error::other)?;
    for address in addresses {
        let parsed: Address = address
            .parse()
            .map_err(|_| io::Error::other("bad VFS address"))?;
        let bytes = vfs.read(&parsed)?;
        let slots = local_slots(&bytes)?;
        loaded.push((address, bytes, slots));
    }

    let mut measured = None;
    'pairs: for (index, (first_address, first, first_slots)) in loaded.iter().enumerate() {
        for (second_address, second, second_slots) in loaded.iter().skip(index + 1) {
            assert_ne!(
                content_digest(first),
                content_digest(second),
                "{first_address} and {second_address} are the same bytes"
            );
            for &slot in first_slots.iter().filter(|s| second_slots.contains(s)) {
                // A slot naming a runtime `FilterTexture` target resolves
                // neutral in one package or both, which would measure the
                // unresolved path instead of the cache key: stepped over,
                // not asserted on.
                let mut library = MaterialLibrary::new(&device, &queue, 16 * 1024 * 1024)?;
                let a = resolve_slot(&mut library, &device, &queue, first_address, first, slot)?;
                let b = resolve_slot(&mut library, &device, &queue, second_address, second, slot)?;
                if a == 0 || b == 0 {
                    continue;
                }
                let (segment_index, id, address) = slot;
                assert_ne!(
                    a, b,
                    "segment {segment_index} id {id} {address:?} resolved to one bind index in \
                     both {first_address} and {second_address}: the caches still share a key"
                );
                assert_eq!(
                    library.decoded(),
                    2,
                    "two packages sharing one local slot must decode two images"
                );
                assert!(
                    library.unresolved().is_empty(),
                    "a measured pair must resolve: {:?}",
                    library
                        .unresolved()
                        .iter()
                        .map(UnresolvedReference::summary)
                        .collect::<Vec<_>>()
                );
                println!(
                    "{first_address} and {second_address} both name segment {segment_index} id \
                     {id} {address:?}; they resolved to bind {a} and bind {b}"
                );
                measured = Some((*second_address, second.clone(), slot));
                break 'pairs;
            }
        }
    }
    let Some((second_address, second, (segment_index, id, address))) = measured else {
        return Err(io::Error::other(
            "no two of the loaded packages share a (segment, id, address mode) triple that \
             both decode, so this fixture set cannot exercise the collision",
        ));
    };

    // The reporting half: an unresolvable reference names the package it
    // came from and that package's own segment index, not one namespaced
    // across packages.
    let mut library = MaterialLibrary::new(&device, &queue, 16 * 1024 * 1024)?;
    let empty_id = library.register_package("empty", &[])?;
    let second_id = library.register_package(second_address, &second)?;
    assert_ne!(empty_id, second_id);
    let segments = lycoris_formats::chain::segments(&second, 65536)?;
    let segment = segments
        .get(segment_index)
        .ok_or_else(|| io::Error::other("shared slot names no segment"))?;
    let entries = texture::entries(&second, segment, 65536)?;
    // An id no local list stores, so the reference cannot resolve.
    let missing = library.resolve(
        &device,
        &queue,
        &second,
        SlotRequest {
            package: second_id,
            segment_index,
            segment,
            entries: &entries,
            slot: 1,
            reference: [0xFFFF, 0],
            address,
            palette_morph: palette_morph::LiveParameters::default(),
            palette_records: &[],
        },
    )?;
    assert_eq!(missing, 0, "an unresolvable reference draws neutral");
    let reported = library
        .unresolved()
        .first()
        .ok_or_else(|| io::Error::other("an unresolvable reference must be reported"))?;
    assert_eq!(reported.package.id, second_id);
    assert_eq!(reported.package.address, second_address);
    assert_eq!(reported.package.content_digest, content_digest(&second));
    assert_eq!(
        reported.segment_index, segment_index,
        "the reported segment index is the package's own, not a namespaced one"
    );
    assert!(reported.summary().contains(second_address));
    println!("unresolved report: {}", reported.summary());

    // A package id must not accept another package's bytes: the empty
    // registration is a different length than any real package.
    assert!(
        library
            .resolve(
                &device,
                &queue,
                &second,
                SlotRequest {
                    package: empty_id,
                    segment_index,
                    segment,
                    entries: &entries,
                    slot: 0,
                    reference: [id, 0],
                    address,
                    palette_morph: palette_morph::LiveParameters::default(),
                    palette_records: &[],
                },
            )
            .is_err(),
        "a package id must not accept another package's bytes"
    );
    Ok(())
}
