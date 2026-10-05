use super::*;
use crate::{
    character_files::{FileStatus, SourceSpan},
    checkpoint::WorldState,
};

fn empty_interpreter() -> crate::interpreter::Interpreter {
    crate::interpreter::Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(1),
    )
}

fn remove(world: &mut World, id: ActorId) -> io::Result<bool> {
    world.remove_actor_with_scripts(&mut NoAssets, Some(&mut empty_interpreter()), id)
}

fn action_file(tag: u8) -> Arc<[u8]> {
    let mut bytes = b"Kods".to_vec();
    for word in [2u32, 0, 4] {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    bytes.extend_from_slice(b"EVD\x01");
    bytes.extend_from_slice(&[tag; 8]);
    bytes.into()
}
fn packed(key: CharacterFileKey, bytes: &[u8]) -> Arc<[u8]> {
    let mut output = b"Kods".to_vec();
    for word in [
        0x2000_0002u32,
        0,
        bytes.len() as u32,
        (u32::from(key.kind) << 28) | (u32::from(key.list as u8) << 16) | u32::from(key.character),
        0,
    ] {
        output.extend_from_slice(&word.to_le_bytes());
    }
    output.extend_from_slice(bytes);
    output.into()
}
fn install_pack(world: &mut World, file: u16, bytes: Arc<[u8]>) -> io::Result<()> {
    world
        .packing_files
        .load(0, file, Some(bytes.len() as u64), true);
    let (_, _, _, generation) = world.packing_files.pending().next().unwrap();
    world.packing_files.complete(0, generation, bytes)?;
    Ok(())
}
struct Assets {
    file: Arc<[u8]>,
    metadata: bool,
    reads: usize,
    lookups: usize,
}
impl EventAssets for Assets {
    fn character_file_source_owned(&self) -> bool {
        true
    }
    fn character_file_span(&mut self, _: u16, _: u8, list: u16) -> io::Result<Option<SourceSpan>> {
        self.lookups += 1;
        Ok((self.metadata && list == 3).then_some(SourceSpan {
            disk: 1207,
            offset: 64,
            length: self.file.len() as u64,
        }))
    }
    fn prepare_character_file(&mut self, span: SourceSpan) -> io::Result<Option<Arc<[u8]>>> {
        assert_eq!((span.disk, span.offset), (1207, 64));
        self.reads += 1;
        Ok(Some(self.file.clone()))
    }
}
fn setup() -> io::Result<(World, Assets, ActorId, ActorId)> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.actors.create(7, 0, None, 0)?;
    world.actors.create(7, 1, None, 0)?;
    let a = world.actors.find(7, 0).unwrap();
    let b = world.actors.find(7, 1).unwrap();
    Ok((
        world,
        Assets {
            file: action_file(1),
            metadata: true,
            reads: 0,
            lookups: 0,
        },
        a,
        b,
    ))
}
#[test]
fn pending_share_and_native_loadcheck_survive_checkpoint() -> io::Result<()> {
    let (mut world, mut assets, a, b) = setup()?;
    assert!(world.load_actor_action(&mut assets, a, 3)?);
    assert!(world.load_actor_action(&mut assets, b, 3)?);
    assert_eq!(assets.lookups, 1);
    let key = CharacterFileKey::action(7, 3);
    assert_eq!(world.character_files.node(key).unwrap().references, 2);
    let pending = WorldState::capture(&world);
    world.prepare_pending_script_resources(&mut assets)?;
    assert_eq!(assets.reads, 1);
    assert!(
        world.action_files_loading(),
        "file completion does not clear actor load-check bit"
    );
    let first = world.resident_action_member(a, 1)?.unwrap();
    assert!(Arc::ptr_eq(
        &first,
        &world.resident_action_member(b, 1)?.unwrap()
    ));
    world.action_load_check_stage()?;
    assert!(!world.action_files_loading());
    let ready = WorldState::capture(&world);
    remove(&mut world, a)?;
    remove(&mut world, b)?;
    assert!(!world.character_files.contains(key));
    ready.restore(&mut world)?;
    assert!(Arc::ptr_eq(
        &first,
        &world.resident_action_member(a, 1)?.unwrap()
    ));
    pending.restore(&mut world)?;
    assert!(world.action_files_loading());
    assert!(world.resident_action_member(a, 1)?.is_none());
    world.prepare_pending_script_resources(&mut assets)?;
    assert!(!Arc::ptr_eq(
        &first,
        &world.resident_action_member(a, 1)?.unwrap()
    ));
    Ok(())
}
#[test]
fn retained_packed_action_ignores_row_replacement_until_final_release() -> io::Result<()> {
    let (mut world, mut assets, a, b) = setup()?;
    let key = CharacterFileKey::action(7, 3);
    install_pack(&mut world, 1, packed(key, &action_file(11)))?;
    world.load_actor_action(&mut assets, a, 3)?;
    let first = world.resident_action_member(a, 1)?.unwrap();
    assert_eq!(first[0], 11);
    install_pack(&mut world, 2, packed(key, &action_file(22)))?;
    assets.metadata = false;
    world.load_actor_action(&mut assets, b, 3)?;
    assert_eq!(
        assets.lookups, 1,
        "native joins resident node before consulting new metadata"
    );
    assert!(Arc::ptr_eq(
        &first,
        &world.resident_action_member(b, 1)?.unwrap()
    ));
    world.detach_actor_action(a);
    world.detach_actor_action(b);
    assets.metadata = true;
    world.load_actor_action(&mut assets, a, 3)?;
    let second = world.resident_action_member(a, 1)?.unwrap();
    assert_eq!(second[0], 22);
    assert!(!Arc::ptr_eq(&first, &second));
    assert_eq!(assets.reads, 0);
    Ok(())
}
#[test]
fn failed_replacement_detaches_old_and_metadata_miss_beats_packing() -> io::Result<()> {
    let (mut world, mut assets, a, _) = setup()?;
    let key = CharacterFileKey::action(7, 3);
    world.load_actor_action(&mut assets, a, 3)?;
    assert!(!world.load_actor_action(&mut assets, a, 4)?);
    assert_eq!(world.actors.get(a).unwrap().action, None);
    assert!(!world.character_files.contains(key));
    assets.metadata = false;
    install_pack(&mut world, 1, packed(key, &action_file(11)))?;
    assert!(!world.load_actor_action(&mut assets, a, 3)?);
    assert!(!world.character_files.contains(key));
    Ok(())
}
#[test]
fn failed_decode_keeps_selector_and_equal_list_does_not_reload() -> io::Result<()> {
    let (mut world, mut assets, a, _) = setup()?;
    assets.file = Arc::from(&b"SLZbroken"[..]);
    world.load_actor_action(&mut assets, a, 3)?;
    let binding = world.action_bindings[&a];
    let incarnation = world.character_files.incarnation(binding.key).unwrap();
    // VIB member discovery develops this same retained action archive at the
    // outside-Run preparation boundary, before the actor LoadCheck stage.
    let error = world
        .prepare_pending_script_resources(&mut assets)
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert_eq!(
        world.character_files.status(binding.key, incarnation),
        FileStatus::Missing
    );
    assert_eq!(world.actors.get(a).unwrap().action, Some(3));
    assets.file = action_file(4);
    assert!(world.load_actor_action(&mut assets, a, 3)?);
    assert_eq!(assets.lookups, 1);
    assert!(world.resident_action_member(a, 1)?.is_none());
    assert_eq!(world.actors.get(a).unwrap().action, Some(3));
    world.action_load_check_stage()?;
    assert!(!world.action_files_loading());
    world.detach_actor_action(a);
    assert!(world.load_actor_action(&mut assets, a, 3)?);
    assert_eq!(assets.lookups, 2);
    Ok(())
}
#[test]
fn malformed_packed_action_admits_selector_before_development_failure() -> io::Result<()> {
    let (mut world, mut assets, a, _) = setup()?;
    let key = CharacterFileKey::action(7, 3);
    install_pack(&mut world, 1, packed(key, b"SLZbroken"))?;
    assert!(world.load_actor_action(&mut assets, a, 3)?);
    assert_eq!(world.actors.get(a).unwrap().action, Some(3));
    let saved = WorldState::capture(&world);
    assert!(world.action_load_check_stage().is_err());
    assert_eq!(world.actors.get(a).unwrap().action, Some(3));
    assert!(!world.character_files.contains(key));
    assert!(world.load_actor_action(&mut assets, a, 3)?);
    assert!(!world.character_files.contains(key));
    saved.restore(&mut world)?;
    assert!(world.resident_action_member(a, 1).is_err());
    assert_eq!(world.actors.get(a).unwrap().action, Some(3));
    Ok(())
}

#[test]
fn actor_selector_observes_recreated_node_and_detaches_current_key() -> io::Result<()> {
    let (mut world, mut assets, a, _) = setup()?;
    world.load_actor_action(&mut assets, a, 3)?;
    world.prepare_pending_script_resources(&mut assets)?;
    let old = world.resident_action_member(a, 1)?.unwrap();
    let key = CharacterFileKey::action(7, 3);
    world.character_files.release_selection(key, u32::MAX);
    assert!(world.resident_action_member(a, 1)?.is_none());
    assets.file = action_file(9);
    world.admit_character_file(&mut assets, key, 1)?;
    world.prepare_pending_script_resources(&mut assets)?;
    let current = world.resident_action_member(a, 1)?.unwrap();
    assert_eq!(current[0], 9);
    assert!(!Arc::ptr_eq(&old, &current));
    // Equal-selector load is still the native no-reload/no-addref branch.
    world.load_actor_action(&mut assets, a, 3)?;
    assert_eq!(world.character_files.node(key).unwrap().references, 1);
    world.detach_actor_action(a);
    assert!(!world.character_files.contains(key));
    Ok(())
}

#[test]
fn model_clone_owns_no_action_reference_or_selector() -> io::Result<()> {
    let (mut world, mut assets, source, _) = setup()?;
    world.load_actor_action(&mut assets, source, 3)?;
    world.actors.get_mut(source).unwrap().data_attached = true;
    let crate::actors::CloneOutcome::Created(clone) =
        world.actors.create_clone(source, 0, 100, 0)?
    else {
        panic!("clone refused")
    };
    assert_eq!(world.actors.get(clone).unwrap().action, None);
    assert!(!world.action_bindings.contains_key(&clone));
    remove(&mut world, clone)?;
    assert_eq!(
        world
            .character_files
            .node(CharacterFileKey::action(7, 3))
            .unwrap()
            .references,
        1
    );
    Ok(())
}

#[test]
fn final_release_cancels_pending_and_slot_reuse_has_no_old_binding() -> io::Result<()> {
    let (mut world, mut assets, a, _) = setup()?;
    world.load_actor_action(&mut assets, a, 3)?;
    let binding = world.action_bindings[&a];
    let incarnation = world.character_files.incarnation(binding.key).unwrap();
    remove(&mut world, a)?;
    world.prepare_pending_script_resources(&mut assets)?;
    assert_eq!(assets.reads, 0);
    world.actors.create(7, 0, None, 1)?;
    let replacement = world.actors.find(7, 0).unwrap();
    assert_ne!(a, replacement);
    assert!(!world.action_bindings.contains_key(&replacement));
    world.load_actor_action(&mut assets, replacement, 3)?;
    assert_ne!(
        world
            .character_files
            .incarnation(world.action_bindings[&replacement].key),
        Some(incarnation)
    );
    Ok(())
}

#[test]
fn source_command_delete_retires_clone_tail_without_double_releasing_shared_action()
-> io::Result<()> {
    use crate::commands::{
        DecodedCommand,
        request::{ActorCommand, EngineRequest, RequestOrigin},
    };
    let (mut world, mut assets, source, other) = setup()?;
    world.load_actor_action(&mut assets, source, 3)?;
    world.load_actor_action(&mut assets, other, 3)?;
    world.actors.get_mut(source).unwrap().data_attached = true;
    let crate::actors::CloneOutcome::Created(oldest) =
        world.actors.create_clone(source, 0, 100, 0)?
    else {
        panic!("clone");
    };
    let crate::actors::CloneOutcome::Created(newest) =
        world.actors.create_clone(source, 0, 100, 1)?
    else {
        panic!("clone");
    };
    assert_eq!(
        world.actors.clone_deletion_order(source),
        [oldest, newest, source]
    );
    world.slot_defaults = (7, 0);
    let saved = WorldState::capture(&world);
    let before = world.seeded_digest("delete".into());
    let command = EngineRequest::Actor(ActorCommand {
        origin: RequestOrigin {
            tick: 0,
            slot: 0,
            mode: 0,
            script: 1,
        },
        command: DecodedCommand {
            offset: 12,
            header: 0x121,
            opcode: 0x21,
            argument: 0,
            operand_count: 1,
            keep_going: false,
            operands: vec![1],
        },
    });
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
            assert_eq!(world.seeded_digest("delete".into()), before);
        }
        let mut interpreter = empty_interpreter();
        interpreter.slot_mut(0).unwrap().defaults.character = 7;
        let mut host = WorldHost {
            world: &mut world,
            assets: &mut assets,
        };
        assert!(crate::interpreter::ScriptHost::prepare_script_request(
            &mut host,
            &command,
            &mut interpreter,
        )?);
        for id in [source, oldest, newest] {
            assert!(world.actors.get(id).is_none());
            assert!(!world.action_bindings.contains_key(&id));
        }
        assert!(world.actors.get(other).is_some());
        assert_eq!(
            world
                .character_files
                .node(CharacterFileKey::action(7, 3))
                .unwrap()
                .references,
            1
        );
        assert!(
            !remove(&mut world, source)?,
            "repeated stale deletion is inert"
        );
    }
    remove(&mut world, other)?;
    assert!(
        !world
            .character_files
            .contains(CharacterFileKey::action(7, 3))
    );
    Ok(())
}

#[test]
fn deleting_the_only_clone_restores_both_source_heads_before_slot_reuse() -> io::Result<()> {
    let (mut world, _, source, _) = setup()?;
    world.actors.get_mut(source).unwrap().data_attached = true;
    let crate::actors::CloneOutcome::Created(clone) =
        world.actors.create_clone(source, 0, 100, 0)?
    else {
        panic!("clone");
    };
    assert!(remove(&mut world, clone)?);
    let origin = world.actors.get(source).unwrap();
    assert!(origin.clone_next.is_none());
    assert!(origin.animation.clone_next.is_none());
    let crate::actors::CloneOutcome::Created(replacement) =
        world.actors.create_clone(source, 0, 100, 1)?
    else {
        panic!("clone");
    };
    assert_ne!(replacement, clone);
    assert_eq!(
        world.actors.clone_deletion_order(source),
        [replacement, source]
    );
    Ok(())
}

#[test]
fn model_detach_keeps_clone_slots_and_action_residency_but_drops_model_ownership() -> io::Result<()>
{
    use crate::commands::{
        DecodedCommand,
        request::{ActorCommand, EngineRequest, RequestOrigin},
    };
    let (mut world, mut assets, source, child) = setup()?;
    world.load_actor_action(&mut assets, source, 3)?;
    {
        let actor = world.actors.get_mut(source).unwrap();
        actor.data_attached = true;
        actor.modelling_selector = Some(3);
    }
    let crate::actors::CloneOutcome::Created(first) =
        world.actors.create_clone(source, 0, 100, 0)?
    else {
        panic!("clone");
    };
    let crate::actors::CloneOutcome::Created(second) =
        world.actors.create_clone(source, 0, 100, 1)?
    else {
        panic!("clone");
    };
    let local = crate::placement::Placement {
        position: crate::placement::Vector3::new(3.0, 4.0, 5.0),
        posture: Default::default(),
    };
    let actor = world.actors.get_mut(child).unwrap();
    actor.data_attached = true;
    actor.placement.position = crate::placement::Vector3::new(103.0, 4.0, 5.0);
    actor.attachment = Some(crate::placement::Attachment::CharacterBone {
        parent: source,
        bone: [0; 16],
        transform: crate::placement::AttachedTransform {
            local,
            ..Default::default()
        },
    });
    world.slot_defaults = (7, 0);
    let saved = WorldState::capture(&world);
    let live = world.actors.live();
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
        }
        world.execute(
            &mut assets,
            EngineRequest::Actor(ActorCommand {
                origin: RequestOrigin {
                    tick: 0,
                    slot: 0,
                    mode: 0,
                    script: 1,
                },
                command: DecodedCommand {
                    offset: 12,
                    header: 0x121,
                    opcode: 0x21,
                    argument: 0,
                    operand_count: 1,
                    keep_going: false,
                    operands: vec![2],
                },
            }),
        )?;
        assert_eq!(
            world.actors.live(),
            live,
            "model detach does not free actor slots"
        );
        for id in [source, first, second] {
            let actor = world.actors.get(id).unwrap();
            assert!(!actor.data_attached);
            assert!(actor.clone_of.is_none());
            assert!(actor.clone_next.is_none());
            assert!(actor.animation.colours.is_none());
        }
        assert_eq!(world.actors.get(source).unwrap().modelling_selector, None);
        assert_eq!(
            world.actors.get(first).unwrap().modelling_selector,
            Some(3),
            "recursive Character detach does not perform the manager's selector store"
        );
        assert_eq!(
            world.actors.get(first).unwrap().animation.clone_source,
            Some(source),
            "Character detach does not invent an animation callback"
        );
        let child_actor = world.actors.get(child).unwrap();
        assert!(
            child_actor.data_attached,
            "attached child keeps its own model"
        );
        assert!(child_actor.attachment.is_none());
        assert_eq!(
            child_actor.placement, local,
            "DetachParent(0) retains local coordinates"
        );
        assert_eq!(
            world
                .character_files
                .node(CharacterFileKey::action(7, 3))
                .unwrap()
                .references,
            1
        );
        assert!(world.action_bindings.contains_key(&source));
    }
    Ok(())
}

#[test]
fn source_command_21_flag7_deletes_attached_tree_in_native_order_and_releases_scripts()
-> io::Result<()> {
    use crate::{
        commands::{
            DecodedCommand,
            request::{ActorCommand, EngineRequest, RequestOrigin},
        },
        placement::{AttachedTransform, Attachment},
    };
    let (mut world, mut assets, root, unrelated) = setup()?;
    let mut ids = vec![root];
    for variant in 2..=4 {
        world.actors.create(7, variant, None, 0)?;
        ids.push(world.actors.find(7, variant).unwrap());
    }
    let [_, older, grandchild, newer] = ids.as_slice() else {
        unreachable!()
    };
    for (child, parent) in [(*older, root), (*grandchild, *older), (*newer, root)] {
        world.actors.set_attachment_native(
            child,
            Some(Attachment::CharacterBone {
                parent,
                bone: *b"Weapon10\0\0\0\0\0\0\0\0",
                transform: AttachedTransform::default(),
            }),
        )?;
    }
    assert_eq!(world.actors.children_native(root), [*newer, *older]);
    for id in ids.iter().copied().chain([unrelated]) {
        world.load_actor_action(&mut assets, id, 3)?;
        world.actors.get_mut(id).unwrap().data_attached = true;
    }
    let saved = WorldState::capture(&world);
    let before = world.seeded_digest("delete-attached-tree".into());
    // Each actor's real StopScript cleanup appends its digit to global80.
    // The expected4321 proves sibling head order and descendants before root.
    let cleanup = |digit: u32| -> Arc<[u8]> {
        let mut words = vec![
            0x01445645u32,
            0,
            0,
            0xb00000f0,
            0x100000f0,
            0x700000f0,
            0x80000314,
            0xf13,
            80,
            10,
            0x80000314,
            0xf11,
            80,
            digit,
            0,
        ];
        words[2] = words.len() as u32;
        words.extend([3, 3, 4, 5]);
        words
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>()
            .into()
    };
    for flagged in [false, true, true] {
        saved.restore(&mut world)?;
        assert_eq!(world.seeded_digest("delete-attached-tree".into()), before);
        let mut interpreter = empty_interpreter();
        for (index, id) in ids.iter().copied().chain([unrelated]).enumerate() {
            let actor = world.actors.get(id).unwrap();
            let slot = interpreter.slot_mut(index).unwrap();
            slot.defaults.status = 2;
            slot.defaults.character = actor.number as u16;
            slot.defaults.variant = (actor.packed & 255) as u16;
            slot.script_number = 15;
            slot.cursor = crate::script::Cursor(Some(12));
            slot.payload = Some(cleanup(index as u32 + 1));
        }
        // Exact argument/header shape used by the retail Ridley/Elwen
        // Volty15 DeleteCharacter9953/9954 calls:80810221 / identity /1.
        let argument = if flagged { 0x81 } else { 1 };
        let command = EngineRequest::Actor(ActorCommand {
            origin: RequestOrigin {
                tick: 0,
                slot: 10,
                mode: 2,
                script: 15,
            },
            command: DecodedCommand {
                offset: 12,
                header: 0x80000221 | (u32::from(argument) << 16),
                opcode: 0x21,
                argument,
                operand_count: 2,
                keep_going: true,
                operands: vec![7, 1],
            },
        });
        assert!(crate::interpreter::ScriptHost::prepare_script_request(
            &mut WorldHost {
                world: &mut world,
                assets: &mut assets
            },
            &command,
            &mut interpreter,
        )?);
        assert!(world.actors.get(root).is_none());
        assert!(world.actors.get(unrelated).is_some());
        assert!(interpreter.slots()[4].live());
        assert_eq!(
            interpreter.values.global[80],
            if flagged { 4321 } else { 1 }
        );
        for (index, child) in ids.iter().copied().enumerate().skip(1) {
            assert_eq!(world.actors.get(child).is_none(), flagged);
            assert_eq!(!interpreter.slots()[index].live(), flagged);
            assert_eq!(!world.action_bindings.contains_key(&child), flagged);
        }
        if !flagged {
            assert!(world.actors.get(*older).unwrap().attachment.is_none());
            assert!(world.actors.get(*newer).unwrap().attachment.is_none());
            assert!(matches!(world.actors.get(*grandchild).unwrap().attachment,
                Some(Attachment::CharacterBone { parent, .. }) if parent == *older));
        }
        assert_eq!(
            world
                .character_files
                .node(CharacterFileKey::action(7, 3))
                .unwrap()
                .references,
            if flagged { 1 } else { 4 }
        );
    }
    Ok(())
}
