use super::*;
use crate::background_nodes::visibility_tree_tests::{Entry, animation, scene, terrain};

const MAP: u32 = 733;

fn view<'a>(
    requests: &'a background::BackgroundVisibility,
    landscape: &'a background::LandscapeVisibility,
    objects: &'a background::ObjectVisibility,
) -> background::ObjectVisibilityView<'a> {
    background::ObjectVisibilityView {
        requests,
        landscape,
        objects,
        rates: &[],
    }
}

fn binding() -> Binding {
    Binding {
        height_grids: crate::dnal_height::HeightGrids::default(),
        nodes: vec![
            Node {
                name: b"wall02".to_vec(),
                parent: None,
                class: (0, 1),
            },
            Node {
                name: b"RLF_Normal02".to_vec(),
                parent: Some(0),
                class: (0, 1),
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
        first: vec![true].into(),
        static_positions: vec![None, Some([40.0, 50.0, 60.0])].into(),
        animation: None,
        visibility: None,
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
fn query_refresh_preserves_live_origin_when_hidden_attachment_skips_matrix_read() -> io::Result<()>
{
    let mut binding = binding();
    let mut states = binding.authored.to_vec();
    states[0].origin = [-0.0, 81.0, 27.0];
    let mut visibility = background::BackgroundVisibility::default();
    let (landscape, objects) = Default::default();
    visibility.set_display(0, false);
    let hidden = view(&visibility, &landscape, &objects);
    binding.update_query_targets(&mut states, None, 0.0, &[], MAP, hidden)?;
    assert_ne!(states[0].flags & 0x8000, 0);
    assert_eq!(
        states[0].origin.map(f32::to_bits),
        [(-0.0f32).to_bits(), 81.0f32.to_bits(), 27.0f32.to_bits()]
    );
    visibility.set_display(0, true);
    let shown = view(&visibility, &landscape, &objects);
    binding.update_query_targets(&mut states, None, 0.0, &[], MAP, shown)?;
    assert_eq!(states[0].flags & 0x8000, 0);
    assert_eq!(states[0].origin, [40.0, 50.0, 60.0]);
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
            selectable: crate::SelectableGroups::default(),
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
    let (landscape, objects) = Default::default();
    visibility.set_display(0, false);
    let hidden = view(&visibility, &landscape, &objects);
    assets.update_field_landscape(resource.map, None, 0.0, &[], hidden)?;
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
    let shown = view(&visibility, &landscape, &objects);
    assets.update_field_landscape(resource.map, None, 0.0, &[], shown)?;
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

/// A Root and one RLF_Normal02 dummy under it, attached by group (0, 2).
fn attached_scene(gated: bool) -> Vec<u8> {
    let mut object = Entry::new("RLF_Normal02", 0, 9, 0);
    object.attributes = if gated { 8 } else { 0 };
    scene(&[Entry::new("Root", 3, 0, -1), object])
}

/// The binding the map preparation builds, with its visibility tree.
fn prepared_binding(
    scene: &[u8],
    groups: &[(u16, u8)],
    saf: Option<Vec<u8>>,
) -> io::Result<(Binding, Arc<background::VisibilityTree>)> {
    let terrain = terrain(groups);
    let tree = crate::background_nodes::visibility_tree(scene, Some(&terrain))?
        .ok_or_else(|| io::Error::other("the scene has no tree"))?;
    let tree = Arc::clone(tree.tree());
    let landscape = rlf::parse(&terrain, 8, 8)?;
    let binding = Binding::prepare(&landscape, scene, saf, Some(Arc::clone(&tree)))?;
    Ok((binding, tree))
}

fn hidden_after(
    binding: &mut Binding,
    frame: Option<f32>,
    view: background::ObjectVisibilityView<'_>,
) -> io::Result<Vec<bool>> {
    let mut states = binding.authored.to_vec();
    binding.update(&mut states, frame, 0.0, &[], MAP, view)?;
    Ok(states
        .iter()
        .map(|state| state.flags & 0x8000 != 0)
        .collect())
}

#[test]
fn an_ungated_attached_object_ignores_a_sampled_hide() -> io::Result<()> {
    let (requests, landscape, objects) = Default::default();
    let quiet = view(&requests, &landscape, &objects);
    for (gated, hidden) in [(false, false), (true, true)] {
        let scene = attached_scene(gated);
        let saf = animation("RLF_Normal02", &[(23, 0.0)], None);
        let (mut binding, _) = prepared_binding(&scene, &[(0, 2)], Some(saf))?;
        assert_eq!(binding.attachments.as_ref(), [Some(1)]);
        assert_eq!(hidden_after(&mut binding, Some(0.0), quiet)?, [hidden]);
    }
    Ok(())
}

#[test]
fn a_named_hide_written_to_the_tree_hides_the_attached_group() -> io::Result<()> {
    let (mut binding, tree) = prepared_binding(&attached_scene(false), &[(0, 2)], None)?;
    let (requests, landscape) = Default::default();
    let mut objects = background::ObjectVisibility::default();
    assert_eq!(
        hidden_after(&mut binding, None, view(&requests, &landscape, &objects))?,
        [false]
    );
    let inputs = background::VisibilityInputs::default();
    let mut name = [0u8; background::VISIBILITY_NAME_BYTES];
    name[..12].copy_from_slice(b"RLF_Normal02");
    let request = background::VisibilityRequest {
        slot: 0,
        target: background::VisibilityTarget::Named,
        value: 0.0,
        with_children: false,
        light_shadow_mode: None,
        name,
        name_len: 12,
    };
    tree.resolve_named(&request, &inputs, MAP, &mut objects)?;
    assert_eq!(
        hidden_after(&mut binding, None, view(&requests, &landscape, &objects))?,
        [true]
    );
    // Writes on another map's tree are not this binding's.
    let mut other = background::ObjectVisibility::default();
    tree.resolve_named(&request, &inputs, MAP + 1, &mut other)?;
    assert_eq!(
        hidden_after(&mut binding, None, view(&requests, &landscape, &other))?,
        [false]
    );
    Ok(())
}

#[test]
fn a_landscape_show_after_a_named_hide_shows_the_group() -> io::Result<()> {
    let (mut binding, tree) = prepared_binding(&attached_scene(false), &[(0, 2)], None)?;
    let requests = background::BackgroundVisibility::default();
    let mut landscape = background::LandscapeVisibility::default();
    let mut objects = background::ObjectVisibility::default();
    let inputs = background::VisibilityInputs::default();
    objects.record(MAP, 1, false, 0.0, true)?;
    let shown = background::LandscapeVisibilityRequest {
        slot: 0,
        kind: 0,
        id: 2,
        hidden: false,
    };
    landscape.push(shown, 8)?;
    let node = tree
        .attached_node(shown.kind, shown.id)
        .ok_or_else(|| io::Error::other("group 2 attached nothing"))?;
    tree.write_attached(node, shown.hidden, &inputs, MAP, &mut objects)?;
    assert_eq!(
        hidden_after(&mut binding, None, view(&requests, &landscape, &objects))?,
        [false]
    );
    Ok(())
}

#[test]
fn group_lookups_use_the_kind_low_two_bits() -> io::Result<()> {
    let scene = scene(&[Entry::new("Root", 3, 0, -1)]);
    let groups = [(5, 4), (1, 3), (1, 3)];
    let (mut binding, _) = prepared_binding(&scene, &groups, None)?;
    let (requests, objects) = Default::default();
    let mut landscape = background::LandscapeVisibility::default();
    for (kind, id) in [(1, 4), (1, 3)] {
        let hide = background::LandscapeVisibilityRequest {
            slot: 0,
            kind,
            id,
            hidden: true,
        };
        landscape.push(hide, 8)?;
    }
    let moved = background::LandscapePositionRequest {
        slot: 0,
        kind: 1,
        id: 4,
        position_bits: [1.0f32.to_bits(), 2.0f32.to_bits(), 3.0f32.to_bits()],
    };
    landscape.push_position(moved, 8)?;
    let mut states = binding.authored.to_vec();
    binding.update(
        &mut states,
        None,
        0.0,
        &[],
        MAP,
        view(&requests, &landscape, &objects),
    )?;
    let hidden: Vec<bool> = states
        .iter()
        .map(|state| state.flags & 0x8000 != 0)
        .collect();
    // Kind 5 answers to kind 1; only the first group of a kind and id is found.
    assert_eq!(hidden, [true, true, false]);
    assert_eq!(states[0].origin, [1.0, 2.0, 3.0]);
    Ok(())
}

/// The eight-byte image terrain providers are built on; nothing reads it after.
struct Kods;

impl lycoris_formats::source::AssetSource for Kods {
    fn indices(&self) -> Vec<lycoris_core::DiskIndex> {
        vec![lycoris_core::DiskIndex(5)]
    }
    fn size(&self, disk: lycoris_core::DiskIndex) -> io::Result<u64> {
        if disk == lycoris_core::DiskIndex(5) {
            Ok(8)
        } else {
            Err(io::ErrorKind::NotFound.into())
        }
    }
    fn read_range(
        &self,
        disk: lycoris_core::DiskIndex,
        offset: u64,
        length: u64,
    ) -> io::Result<Vec<u8>> {
        if disk != lycoris_core::DiskIndex(5) {
            return Err(io::ErrorKind::NotFound.into());
        }
        b"Kods\0\0\0\0"
            .get(offset as usize..(offset + length) as usize)
            .map(<[u8]>::to_vec)
            .ok_or(io::ErrorKind::UnexpectedEof.into())
    }
}

fn selected() -> lycoris_engine::world::MapResource {
    lycoris_engine::world::MapResource {
        map: MAP,
        serial: 3,
        disk: None,
    }
}

/// A provider holding one prepared landscape of `groups` for `MAP`, selected.
fn selectable_assets(
    groups: &[(u16, u8)],
    binding: Option<Binding>,
) -> io::Result<crate::SourceAssets> {
    use lycoris_engine::world::EventAssets;
    let bytes = terrain(groups);
    let parsed = rlf::parse(&bytes, crate::LANDSCAPE_GROUPS, crate::LANDSCAPE_TRIANGLES)?;
    let states = parsed
        .groups
        .iter()
        .map(landscape::GroupState::from_authored)
        .collect::<io::Result<Vec<_>>>()?;
    let selectable = crate::SelectableGroups::find(&parsed.groups);
    let mut assets = crate::SourceAssets::new(Box::new(Kods), lycoris_core::GameBuild::Unknown)?;
    assets.landscapes.insert(
        MAP,
        Some(crate::LandscapeCache {
            geometry_digest: crate::fall_ground::hash_bytes(&bytes),
            bytes: Arc::new(bytes),
            exit_contacts: 0,
            authored: states.clone().into(),
            states,
            field_binding: binding.map(Ok),
            field_prepared: true,
            runtime_owner: None,
            selectable,
        }),
    );
    assets.select_field_landscape(selected(), None)?;
    Ok(assets)
}

fn cache(assets: &mut crate::SourceAssets) -> io::Result<&mut crate::LandscapeCache> {
    assets
        .landscapes
        .get_mut(&MAP)
        .and_then(Option::as_mut)
        .ok_or_else(|| io::Error::other("the landscape is not cached"))
}

fn hidden_states(assets: &mut crate::SourceAssets) -> io::Result<Vec<bool>> {
    Ok(cache(assets)?
        .states
        .iter()
        .map(|state| state.flags & 0x8000 != 0)
        .collect())
}

fn apply(
    assets: &mut crate::SourceAssets,
    writes: &background::LandscapeVisibility,
    objects: &background::ObjectVisibility,
) -> io::Result<Option<bool>> {
    use lycoris_engine::world::EventAssets;
    let requests = background::BackgroundVisibility::default();
    let visible = view(&requests, writes, objects);
    assets.apply_landscape_enable(selected(), None, 0.0, &[], visible)
}

#[test]
fn selectable_headers_follow_the_group_lookup() -> io::Result<()> {
    use lycoris_engine::world::EventAssets;
    let groups = [(0, 0x5a), (1, 0x5b), (0x8000, 0x5d), (0, 0x5a)];
    let mut assets = selectable_assets(&groups, None)?;
    assert_eq!(
        cache(&mut assets)?.selectable.headers,
        [Some(0), None, None, Some(2)]
    );
    assert_eq!(assets.landscape_enable_groups(MAP)?, Some(0b1001));
    assert_eq!(assets.landscape_enable_groups(MAP + 1)?, None);
    assets.landscapes.insert(MAP + 2, None);
    assert_eq!(assets.landscape_enable_groups(MAP + 2)?, Some(0));
    Ok(())
}

#[test]
fn apply_writes_the_first_header_without_a_scene_binding() -> io::Result<()> {
    use lycoris_engine::world::EventAssets;
    let groups = [(0, 0x5a), (1, 0x5b), (0x8000, 0x5d), (0, 0x5a)];
    let mut assets = selectable_assets(&groups, None)?;
    let objects = background::ObjectVisibility::default();
    let mut writes = background::LandscapeVisibility::default();
    // 0x5A closes and 0x5D opens.
    for index in [0, 3] {
        writes.push(background::landscape_enable_request(index, 0b1000), 8)?;
    }
    assert_eq!(apply(&mut assets, &writes, &objects)?, Some(true));
    assert_eq!(hidden_states(&mut assets)?, [true, false, false, false]);
    assert_eq!(apply(&mut assets, &writes, &objects)?, Some(false));
    // A reset takes the authored words, and the next apply writes again.
    cache(&mut assets)?.reset_runtime();
    assert_eq!(apply(&mut assets, &writes, &objects)?, None);
    assets.select_field_landscape(selected(), None)?;
    assert_eq!(hidden_states(&mut assets)?, [false, false, true, false]);
    assert_eq!(apply(&mut assets, &writes, &objects)?, Some(true));
    assert_eq!(hidden_states(&mut assets)?, [true, false, false, false]);
    Ok(())
}

#[test]
fn the_bindingless_update_applies_command_48_and_49() -> io::Result<()> {
    use lycoris_engine::world::EventAssets;
    let groups = [(1, 4), (0, 0x5a), (5, 4)];
    let mut assets = selectable_assets(&groups, None)?;
    let (requests, objects) = Default::default();
    let mut writes = background::LandscapeVisibility::default();
    writes.push(
        background::LandscapeVisibilityRequest {
            slot: 0,
            kind: 1,
            id: 4,
            hidden: true,
        },
        8,
    )?;
    writes.push_position(
        background::LandscapePositionRequest {
            slot: 0,
            kind: 1,
            id: 4,
            position_bits: [1.0f32.to_bits(), 2.0f32.to_bits(), 3.0f32.to_bits()],
        },
        8,
    )?;
    writes.push(background::landscape_enable_request(0, 0), 8)?;
    assets.update_field_landscape(MAP, None, 0.0, &[], view(&requests, &writes, &objects))?;
    assert_eq!(hidden_states(&mut assets)?, [true, true, false]);
    let states = cache(&mut assets)?.states.clone();
    assert_eq!(states[0].origin, [1.0, 2.0, 3.0]);
    assert_eq!(states[2].origin, [0.0; 3]);
    // The update took the selection: applying it again changes nothing.
    assert_eq!(apply(&mut assets, &writes, &objects)?, Some(false));
    Ok(())
}

#[test]
fn an_attached_selectable_group_takes_the_full_update() -> io::Result<()> {
    let scene = scene(&[
        Entry::new("Root", 3, 0, -1),
        Entry::new("RLF_Normal90", 0, 9, 0),
    ]);
    let (binding, tree) = prepared_binding(&scene, &[(0, 0x5a)], None)?;
    assert!(binding.attaches(0));
    let shown = binding.static_positions[1]
        .ok_or_else(|| io::Error::other("the attached object has no matrix"))?;
    let mut assets = selectable_assets(&[(0, 0x5a)], Some(binding))?;
    let prior = [5.0, 6.0, 7.0];
    cache(&mut assets)?.states[0].origin = prior;
    let node = tree
        .attached_node(0, 0x5a)
        .ok_or_else(|| io::Error::other("group 0x5A attached nothing"))?;
    let inputs = background::VisibilityInputs::default();
    let mut writes = background::LandscapeVisibility::default();
    let mut objects = background::ObjectVisibility::default();
    // The engine writes the group, then the object it attached.
    let closed = background::landscape_enable_request(0, 0);
    writes.push(closed, 8)?;
    tree.write_attached(node, closed.hidden, &inputs, MAP, &mut objects)?;
    assert_eq!(apply(&mut assets, &writes, &objects)?, Some(true));
    let state = cache(&mut assets)?.states[0];
    // A hidden group keeps its previous origin.
    assert_ne!(state.flags & 0x8000, 0);
    assert_eq!(state.origin, prior);
    let opened = background::landscape_enable_request(0, 1);
    writes.push(opened, 8)?;
    tree.write_attached(node, opened.hidden, &inputs, MAP, &mut objects)?;
    assert_eq!(apply(&mut assets, &writes, &objects)?, Some(true));
    let state = cache(&mut assets)?.states[0];
    // A shown group publishes its object.
    assert_eq!(state.flags & 0x8000, 0);
    assert_eq!(state.origin, shown);
    assert_eq!(apply(&mut assets, &writes, &objects)?, Some(false));
    Ok(())
}
