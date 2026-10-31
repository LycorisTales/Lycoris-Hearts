use super::*;
use crate::{
    actors::CreateOutcome,
    animation_colour::{
        ColourDestination, ColourModelLayout, ColourModelNode, ColourObjectId, ModelColourState,
    },
    animation_texture_modifier::{
        TextureModifierLayout, TextureModifierOwner, TextureModifierRuntimeState,
        TextureModifierValue,
    },
    world::object_registration::ObjectRegistration,
};

#[test]
fn actor_snapshot_reads_live_visibility_instead_of_pending_rate_start() -> io::Result<()> {
    let mut store = ActorStore::new();
    let CreateOutcome::Created(id) = store.create(7, 0, None, 0)? else {
        unreachable!()
    };
    let object = ColourObjectId {
        tree_offset: 16,
        node: 0,
    };
    let actor = store.get_mut(id).unwrap();
    actor.animation.colours = Some(ModelColourState::new(Arc::new(ColourModelLayout {
        nodes: vec![ColourModelNode {
            source_node_type: 1,
            source_group_shadow_volume: false,
            render_flags: 0,
            name: [0; 16],
            name_hash: 0,
            object,
            destination: ColourDestination::Mesh(object),
        }],
    }))?);
    actor.animation.applied.prepare_nodes(
        &[[0; 16]],
        &[crate::dynamics::NodeChannels {
            position: [0.; 3],
            rotation: [0., 0., 0., 1.],
            scale: [1.; 3],
            pivot: crate::dynamics::IDENTITY,
            runtime_root: false,
        }],
    )?;
    actor.animation.applied.write_visibility_for_node(
        actor.animation.colours.as_ref().unwrap(),
        0,
        0.6,
    )?;
    actor
        .auto_rate
        .play_visibility(0, &[0], 4.0, Some(0.0), 1.0);
    assert_eq!(
        presentation(&store, &ObjectRegistration::default())[0].node_visibility[0].value,
        0.6
    );
    let actor = store.get_mut(id).unwrap();
    actor.animation.applied.write_visibility_for_node(
        actor.animation.colours.as_ref().unwrap(),
        0,
        0.7,
    )?;
    assert_eq!(
        presentation(&store, &ObjectRegistration::default())[0].node_visibility[0].value,
        0.7,
        "later SAF object writes must not be hidden by the rate cache"
    );
    Ok(())
}

#[test]
fn actor_snapshot_uses_shared_per_record_palette_owner() -> io::Result<()> {
    let mut store = ActorStore::new();
    let CreateOutcome::Created(id) = store.create(7, 0, None, 0)? else {
        return Err(io::Error::other("actor refused"));
    };
    let mesh = ColourObjectId {
        tree_offset: 16,
        node: 0,
    };
    let mut name = [0; 16];
    name[..4].copy_from_slice(b"mesh");
    let actor = store.get_mut(id).unwrap();
    actor.animation.colours = Some(ModelColourState::new(Arc::new(ColourModelLayout {
        nodes: vec![ColourModelNode {
            source_node_type: 1,
            source_group_shadow_volume: false,
            render_flags: 0,
            name_hash: 429,
            name,
            object: mesh,
            destination: ColourDestination::Mesh(mesh),
        }],
    }))?);
    actor.animation.texture_modifiers =
        TextureModifierRuntimeState::from_layout(TextureModifierLayout {
            owners: vec![TextureModifierOwner {
                mesh,
                segment_offset: 128,
                record_offset: 0x104,
                slot: 5,
                id: 7,
                name: [0; 2],
                value: TextureModifierValue::Palette {
                    parameter_bits: 0.0f32.to_bits(),
                    variant: 2,
                },
                scroll_record: None,
            }],
            unresolved_names: Vec::new(),
        })?;
    actor
        .animation
        .texture_modifiers
        .set_palette_value(mesh, 7, 0.75)
        .map_err(io::Error::other)?;
    actor.auto_rate.play_palette_morph(0, 7, 0.0, None, 0.25);
    let published = presentation(&store, &ObjectRegistration::default());
    let row = &published[0];
    assert!(
        row.palette_morph.is_empty(),
        "global ID cache must not repaint all SPF records"
    );
    assert_eq!(
        row.node_palette_morphs,
        vec![NodePaletteMorphPresentation {
            mesh,
            segment_offset: 128,
            record_offset: 0x104,
            slot: 5,
            id: 7,
            variant: 2,
            value: 0.75,
        }]
    );
    assert_eq!(
        row.texture_modifiers,
        vec![NodeTextureModifierPresentation {
            mesh,
            segment_offset: 128,
            record_offset: 0x104,
            slot: 5,
            id: 7,
            name: [0; 2],
            initial: TextureModifierValue::Palette {
                parameter_bits: 0.0f32.to_bits(),
                variant: 2,
            },
            value: TextureModifierValue::Palette {
                parameter_bits: 0.75f32.to_bits(),
                variant: 2,
            },
        }]
    );
    Ok(())
}

/// CPolygonObject2::Clone (USA 00307230) hands a clone the source's replace
/// CLUTs and no palette hooks of its own, so a bust-up clone draws the
/// source's live palettes: a cure on the source clears the clone too.
#[test]
fn clone_publishes_its_source_palettes() -> io::Result<()> {
    let mut store = ActorStore::new();
    let mut created = Vec::new();
    for number in [7, 8, 9] {
        let CreateOutcome::Created(id) = store.create(number, 0, None, 0)? else {
            return Err(io::Error::other("actor refused"));
        };
        created.push(id);
    }
    let [source, clone, plain] = created[..] else {
        unreachable!()
    };
    let mesh = ColourObjectId {
        tree_offset: 16,
        node: 0,
    };
    let colours = ModelColourState::new(Arc::new(ColourModelLayout {
        nodes: vec![ColourModelNode {
            source_node_type: 1,
            source_group_shadow_volume: false,
            render_flags: 0,
            name_hash: 0,
            name: [0; 16],
            object: mesh,
            destination: ColourDestination::Mesh(mesh),
        }],
    }))?;
    let modifiers = TextureModifierRuntimeState::from_layout(TextureModifierLayout {
        owners: vec![TextureModifierOwner {
            mesh,
            segment_offset: 128,
            record_offset: 0x104,
            slot: 5,
            id: 4,
            name: [0; 2],
            value: TextureModifierValue::Palette {
                parameter_bits: 0.0f32.to_bits(),
                variant: 2,
            },
            scroll_record: None,
        }],
        unresolved_names: Vec::new(),
    })?;
    for id in [source, clone] {
        let actor = store.get_mut(id).unwrap();
        actor.animation.colours = Some(colours.clone());
        actor.animation.texture_modifiers = modifiers.clone();
        actor
            .animation
            .texture_modifiers
            .set_palette_value(mesh, 4, 1.0)
            .map_err(io::Error::other)?;
    }
    store.get_mut(clone).unwrap().clone_of = Some(source);
    store
        .get_mut(source)
        .unwrap()
        .animation
        .texture_modifiers
        .set_palette_value(mesh, 4, 0.0)
        .map_err(io::Error::other)?;
    let published = presentation(&store, &ObjectRegistration::default());
    assert_eq!(published[1].node_palette_morphs[0].value, 0.0);

    // A model whose texture modifiers are not installed publishes its
    // AutoRate palette channels; a clone of it takes the source's channels.
    let plain_clone = {
        let CreateOutcome::Created(id) = store.create(10, 0, None, 0)? else {
            return Err(io::Error::other("actor refused"));
        };
        id
    };
    store.get_mut(plain_clone).unwrap().clone_of = Some(plain);
    store
        .get_mut(plain)
        .unwrap()
        .auto_rate
        .play_palette_morph(0, 4, 0.0, None, 1.0);
    let published = presentation(&store, &ObjectRegistration::default());
    assert_eq!(published[3].palette_morph.parameter(4), Some(1.0));
    Ok(())
}
