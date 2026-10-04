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
