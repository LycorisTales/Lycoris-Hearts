use super::*;

fn binding() -> Binding {
    Binding {
        height_grids: crate::dnal_height::HeightGrids::default(),
        nodes: vec![
            Node {
                name: b"wall02".to_vec(),
                parent: None,
                accepts_visibility: true,
            },
            Node {
                name: b"RLF_Normal02".to_vec(),
                parent: Some(0),
                accepts_visibility: true,
            },
        ]
        .into(),
        attachments: vec![Some(1)].into(),
        authored: vec![landscape::GroupState {
            flags: 0x70,
            origin: [10.0, 20.0, 30.0],
        }]
        .into(),
        group_ids: vec![2].into(),
        static_positions: vec![None, Some([40.0, 50.0, 60.0])].into(),
        animation: None,
        sampler: None,
        locals: Vec::new(),
        euler: [0.0; 3],
    }
}

#[test]
fn passive_clone_resets_channels_but_runtime_import_keeps_halted_axis_bits() -> io::Result<()> {
    let mut binding = binding();
    binding.locals = vec![
        ssf::TransformChannels {
            rotation: [0.0, -0.0, 3.0, 1.0],
            position: [19.0, 27.0, 4.0],
            scale: [1.0; 3]
        };
        2
    ];
    binding.euler = [-0.0, 6.0, 7.0];
    let mut saved =
        lycoris_engine::world::field_landscape::Runtime::new(lycoris_engine::world::MapResource {
            map: 1,
            serial: 1,
            disk: None,
        });
    binding.capture_runtime(&mut saved);
    let mut passive = binding.clone();
    assert!(passive.locals.is_empty());
    passive.validate_runtime(&saved)?;
    passive.restore_runtime(&saved);
    assert_eq!(passive.locals[1].position, [19.0, 27.0, 4.0]);
    assert_eq!(passive.locals[0].rotation[1].to_bits(), (-0.0f32).to_bits());
    assert_eq!(passive.euler[0].to_bits(), (-0.0f32).to_bits());
    Ok(())
}

#[test]
fn attachment_refresh_uses_world_translation_and_explicit_group_hide() -> io::Result<()> {
    let mut binding = binding();
    let mut states = binding.authored.to_vec();
    let visibility = background::BackgroundVisibility::default();
    let mut groups = background::LandscapeVisibility::default();
    binding.update(&mut states, None, 0.0, &[], &visibility, &groups)?;
    assert_eq!(states[0].origin, [40.0, 50.0, 60.0]);
    groups.push(
        background::LandscapeVisibilityRequest {
            slot: 0,
            kind: 0,
            id: 2,
            hidden: true,
        },
        8,
    )?;
    binding.update(&mut states, None, 0.0, &[], &visibility, &groups)?;
    assert_ne!(states[0].flags & 0x8000, 0);
    Ok(())
}

#[test]
fn recursive_named_visibility_hides_attached_descendant() -> io::Result<()> {
    let mut binding = binding();
    let mut states = binding.authored.to_vec();
    let mut visibility = background::BackgroundVisibility::default();
    let mut name = [0; 16];
    name[..6].copy_from_slice(b"wall02");
    visibility.push(
        background::VisibilityRequest {
            slot: 0,
            target: background::VisibilityTarget::Named,
            value: 0.0,
            with_children: true,
            light_shadow_mode: None,
            name,
            name_len: 6,
        },
        8,
    )?;
    binding.update(
        &mut states,
        None,
        0.0,
        &[],
        &visibility,
        &background::LandscapeVisibility::default(),
    )?;
    assert_ne!(states[0].flags & 0x8000, 0);
    assert_eq!(states[0].origin, [10.0, 20.0, 30.0]);
    Ok(())
}

#[test]
fn query_refresh_preserves_live_origin_when_hidden_attachment_skips_matrix_read() -> io::Result<()>
{
    let mut binding = binding();
    let mut states = binding.authored.to_vec();
    states[0].origin = [-0.0, 81.0, 27.0];
    let mut visibility = background::BackgroundVisibility::default();
    visibility.set_display(0, false);
    binding.update_query_targets(
        &mut states,
        None,
        0.0,
        &[],
        &visibility,
        &Default::default(),
    )?;
    assert_ne!(states[0].flags & 0x8000, 0);
    assert_eq!(
        states[0].origin.map(f32::to_bits),
        [(-0.0f32).to_bits(), 81.0f32.to_bits(), 27.0f32.to_bits()]
    );
    visibility.set_display(0, true);
    binding.update_query_targets(
        &mut states,
        None,
        0.0,
        &[],
        &visibility,
        &Default::default(),
    )?;
    assert_eq!(states[0].flags & 0x8000, 0);
    assert_eq!(states[0].origin, [40.0, 50.0, 60.0]);
    Ok(())
}

#[test]
fn water_surface_uses_immediate_parent_only_with_another_parent() -> io::Result<()> {
    let mut binding = binding();
    assert_eq!(binding.water_surface_height(0, None, 0.0, &[])?, None);
    binding.nodes = vec![
        Node {
            name: b"Root".to_vec(),
            parent: None,
            accepts_visibility: true,
        },
        Node {
            name: b"water".to_vec(),
            parent: Some(0),
            accepts_visibility: true,
        },
        Node {
            name: b"RLF_Normal02".to_vec(),
            parent: Some(1),
            accepts_visibility: true,
        },
    ]
    .into();
    binding.attachments = vec![Some(2)].into();
    binding.static_positions = vec![
        Some([0.0, 123.0, 0.0]),
        Some([0.0, 75.0, 0.0]),
        Some([0.0, 20.0, 0.0]),
    ]
    .into();
    assert_eq!(binding.water_surface_height(0, None, 0.0, &[])?, Some(75.0));
    assert_eq!(binding.water_surface_height(1, None, 0.0, &[])?, None);
    Ok(())
}

#[test]
fn ordinary_provider_refresh_preserves_hidden_origin_and_restores_real_height_queries()
-> io::Result<()> {
    use lycoris_core::{DiskIndex, GameBuild};
    use lycoris_engine::world::{EventAssets, MapResource, field_landscape::Runtime};
    use lycoris_formats::source::AssetSource;
    struct MinimumSource(bool);
    impl AssetSource for MinimumSource {
        fn indices(&self) -> Vec<DiskIndex> {
            assert!(self.0, "terrain refresh must not enumerate source");
            vec![DiskIndex(5)]
        }
        fn size(&self, disk: DiskIndex) -> io::Result<u64> {
            assert!(self.0, "terrain refresh must not query source size");
            if disk == DiskIndex(5) {
                Ok(8)
            } else {
                Err(io::ErrorKind::NotFound.into())
            }
        }
        fn read_range(&self, disk: DiskIndex, offset: u64, length: u64) -> io::Result<Vec<u8>> {
            assert!(self.0, "terrain refresh must not read source");
            if disk != DiskIndex(5) {
                return Err(io::ErrorKind::NotFound.into());
            }
            b"Kods\0\0\0\0"
                .get(offset as usize..(offset + length) as usize)
                .map(<[u8]>::to_vec)
                .ok_or(io::ErrorKind::UnexpectedEof.into())
        }
    }
    // One real RLF normal triangle with an attached group's local origin.
    let mut bytes = vec![0u8; 16 + 60 + 4 * 16];
    bytes[..4].copy_from_slice(b"RLF2");
    bytes[4] = 1;
    bytes[6..8].copy_from_slice(&4u16.to_le_bytes());
    bytes[8..12].copy_from_slice(&76u32.to_le_bytes());
    bytes[16..18].copy_from_slice(&0x70u16.to_le_bytes());
    bytes[18] = 2;
    bytes[20..22].copy_from_slice(&1u16.to_le_bytes());
    for (offset, value) in [
        (8, 10.0f32),
        (12, 20.0),
        (16, 30.0),
        (0x18, 0.0),
        (0x20, 0.0),
        (0x24, 10.0),
        (0x2c, 10.0),
    ] {
        bytes[16 + offset..20 + offset].copy_from_slice(&value.to_bits().to_le_bytes());
    }
    for lane in 0..4 {
        bytes[64 + lane * 2..66 + lane * 2].copy_from_slice(&(lane as u16).to_le_bytes());
    }
    bytes[72..76].copy_from_slice(&0x0100_0001u32.to_le_bytes());
    for (index, vertex) in [
        [0.0f32, 0.0, 0.0, 1.0],
        [10.0, 0.0, 0.0, 1.0],
        [0.0, 0.0, 10.0, 1.0],
        [-0.0, -1.0, 0.0, 1.0],
    ]
    .into_iter()
    .enumerate()
    {
        for (lane, value) in vertex.into_iter().enumerate() {
            let at = 76 + index * 16 + lane * 4;
            bytes[at..at + 4].copy_from_slice(&value.to_bits().to_le_bytes());
        }
    }
    let mut assets = crate::SourceAssets::new(Box::new(MinimumSource(true)), GameBuild::Unknown)?;
    let resource = MapResource {
        map: 733,
        serial: 12,
        disk: None,
    };
    let binding = binding();
    let authored = binding.authored.clone();
    let geometry_digest = crate::fall_ground::hash_bytes(&bytes);
    assets.landscapes.insert(
        resource.map,
        Some(crate::LandscapeCache {
            bytes: Arc::new(bytes),
            geometry_digest,
            exit_contacts: 1,
            states: authored.to_vec(),
            authored,
            field_binding: Some(Ok(binding)),
            field_prepared: true,
            runtime_owner: None,
        }),
    );
    assets.source = Box::new(MinimumSource(false));
    assets.select_field_landscape(resource, None)?;
    let mut saved = Runtime::new(resource);
    assert!(assets.capture_field_landscape(&mut saved)?);
    let prior_origin = [-0.0f32, 81.0, 27.0];
    saved.groups[0].origin = prior_origin;
    assets.select_field_landscape(resource, Some(&saved))?;
    let mut visibility = background::BackgroundVisibility::default();
    visibility.set_display(0, false);
    assets.update_field_landscape(
        resource.map,
        None,
        0.0,
        &[],
        &visibility,
        &Default::default(),
    )?;
    assert!(assets.capture_field_landscape(&mut saved)?);
    assert_eq!(saved.groups[0].flags & 0x8000, 0x8000);
    assert_eq!(
        saved.groups[0].origin.map(f32::to_bits),
        prior_origin.map(f32::to_bits)
    );
    let hidden = assets
        .native_ground_height(Some(resource.map), [42.0, 100.0, 62.0])?
        .unwrap();
    assert!(matches!(hidden.cache_write,
        lycoris_engine::world::fall_ground::BackgroundWrite::Replace(payload) if !payload.accepted()));
    // Reimport the hidden snapshot as session preparation does, then restore.
    assets.select_field_landscape(resource, Some(&saved))?;
    visibility.set_display(0, true);
    assets.update_field_landscape(
        resource.map,
        None,
        0.0,
        &[],
        &visibility,
        &Default::default(),
    )?;
    assert!(assets.capture_field_landscape(&mut saved)?);
    assert_eq!(saved.groups[0].flags & 0x8000, 0);
    assert_eq!(saved.groups[0].origin, [40.0, 50.0, 60.0]);
    let visible = assets
        .native_ground_height(Some(resource.map), [42.0, 100.0, 62.0])?
        .unwrap();
    assert_eq!(visible.height, 50.0);
    assert!(matches!(visible.cache_write,
        lycoris_engine::world::fall_ground::BackgroundWrite::Replace(payload) if payload.accepted()));
    Ok(())
}
