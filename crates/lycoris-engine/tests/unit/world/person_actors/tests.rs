use super::*;
use crate::{flags::EventFlags, interpreter::ScriptSlot, rng::EngineRandom, world::PlaybackPolicy};
use lycoris_core::GameBuild;
struct Assets;
impl EventAssets for Assets {
    fn character_file_source_owned(&self) -> bool {
        true
    }
    fn character_file_span(
        &mut self,
        _: u16,
        kind: u8,
        _: u16,
    ) -> io::Result<Option<crate::character_files::SourceSpan>> {
        Ok((kind == crate::character_files::ACTION_KIND).then_some(
            crate::character_files::SourceSpan {
                disk: 1213,
                offset: 0,
                length: 8,
            },
        ))
    }
    fn prepare_character_file(
        &mut self,
        _: crate::character_files::SourceSpan,
    ) -> io::Result<Option<std::sync::Arc<[u8]>>> {
        Ok(Some(std::sync::Arc::from(&b"Kods\0\0\0\0"[..])))
    }
}
fn setup() -> (World, Interpreter, Assets) {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.map.displayed = Some(101);
    let p = world.persons.get_mut(7).unwrap();
    p.map = 101;
    p.list = 4;
    p.model = 1;
    p.schedule = Some(ScriptSlot::empty(48));
    (
        world,
        Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(0)),
        Assets,
    )
}
#[test]
fn membership_preserves_identity_and_private_schedule_across_travel() -> io::Result<()> {
    let (mut world, mut interpreter, mut assets) = setup();
    world.run_person_map_membership(&mut assets, &mut interpreter, 7, 3)?;
    let first = world.actors.find(7, 0).unwrap();
    world.run_person_map_membership(&mut assets, &mut interpreter, 7, 3)?;
    assert_eq!(world.actors.find(7, 0), Some(first));
    assert_eq!(world.actors.iter().filter(|a| a.number == 7).count(), 1);
    world.map.displayed = Some(102);
    world.run_person_map_membership(&mut assets, &mut interpreter, 7, 3)?;
    assert!(world.actors.find(7, 0).is_none());
    assert!(world.persons.get(7).unwrap().schedule.is_some());
    world.map.displayed = Some(101);
    world.run_person_map_membership(&mut assets, &mut interpreter, 7, 3)?;
    assert!(world.actors.find(7, 0).is_some());
    assert_eq!(world.actors.iter().filter(|a| a.number == 7).count(), 1);
    Ok(())
}
#[test]
fn traversal_and_entry_flags_control_actor_creation() -> io::Result<()> {
    let (mut world, mut interpreter, mut assets) = setup();
    world.persons.get_mut(7).unwrap().flags[3] |= 1;
    world.run_person_map_membership(&mut assets, &mut interpreter, 7, 3)?;
    assert!(world.actors.find(7, 0).is_none());
    world.persons.get_mut(7).unwrap().flags[3] &= !1;
    world.run_person_map_membership(&mut assets, &mut interpreter, 7, 2)?;
    assert!(world.actors.find(7, 0).is_none());
    world.run_person_map_membership(&mut assets, &mut interpreter, 7, 1)?;
    assert!(world.actors.find(7, 0).is_some());
    Ok(())
}
#[test]
fn actor_entry_waits_for_actual_action_loadcheck_then_authored_attachment() -> io::Result<()> {
    let (mut world, mut interpreter, mut assets) = setup();
    world.policy.loading_wait_runs = 2;
    world.run_person_map_membership(&mut assets, &mut interpreter, 7, 3)?;
    world.run_person_actor_entry(&mut assets, &mut interpreter, 7)?;
    assert_eq!(world.persons.get(7).unwrap().phase, 1);
    world.set_tick(2);
    world.run_person_actor_entry(&mut assets, &mut interpreter, 7)?;
    assert_eq!(
        world.persons.get(7).unwrap().phase,
        1,
        "elapsed policy wait cannot finish a pending action file"
    );
    world.prepare_pending_script_resources(&mut assets)?;
    world.run_person_actor_entry(&mut assets, &mut interpreter, 7)?;
    assert_eq!(
        world.persons.get(7).unwrap().phase,
        1,
        "CharacterRun owns the actor pending bit"
    );
    // Native CharacterRun retires the action and missing optional model/
    // animation sources together, after outside-Run source preparation.
    world.shared_model_load_check_stage(&mut assets)?;
    world.run_person_actor_entry(&mut assets, &mut interpreter, 7)?;
    assert_eq!(world.persons.get(7).unwrap().phase, 3);
    world.run_person_actor_entry(&mut assets, &mut interpreter, 7)?;
    assert_eq!(world.persons.get(7).unwrap().phase, 3);
    let id = world.actors.find(7, 0).unwrap();
    world.actors.get_mut(id).unwrap().data_attached = true;
    world.run_person_actor_entry(&mut assets, &mut interpreter, 7)?;
    assert_eq!(world.persons.get(7).unwrap().phase, 16);
    Ok(())
}

fn archive(count: usize, members: &[(usize, &[u8])]) -> std::sync::Arc<[u8]> {
    let mut bytes = b"Kods".to_vec();
    bytes.extend_from_slice(&(count as u32).to_le_bytes());
    let header = 8 + count * 4;
    bytes.resize(header, 255);
    for &(member, data) in members {
        let offset = (bytes.len() - header) as u32;
        bytes[8 + member * 4..12 + member * 4].copy_from_slice(&offset.to_le_bytes());
        bytes.extend_from_slice(data);
    }
    bytes.into()
}
fn stored(bytes: &[u8]) -> Vec<u8> {
    let mut output = b"SLZ\0".to_vec();
    for word in [bytes.len() as u32, bytes.len() as u32, 0] {
        output.extend_from_slice(&word.to_le_bytes());
    }
    output.extend_from_slice(bytes);
    output
}
struct EntryAssets {
    model: std::sync::Arc<[u8]>,
    animation: std::sync::Arc<[u8]>,
    action: std::sync::Arc<[u8]>,
}
impl EntryAssets {
    fn new() -> Self {
        let attributes = stored(b"attributes");
        let model = stored(b"model");
        let linked = stored(b"Kods\0\0\0\0");
        // The action itself must attach the model, just as the native person
        // entry path leaves LoadModelingData's auto-attach argument clear.
        let script: Vec<u8> = [0x0144_5645u32, 0, 0, 0x8040_0022, 0]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        let scripts = archive(2, &[(1, &script)]);
        Self {
            model: archive(8, &[(0, &attributes), (1, &model), (7, &linked)]),
            animation: stored(b"animation").into(),
            action: archive(3, &[(2, &scripts)]),
        }
    }
}
impl EventAssets for EntryAssets {
    fn character_file_source_owned(&self) -> bool {
        true
    }
    fn character_file_span(
        &mut self,
        character: u16,
        kind: u8,
        _: u16,
    ) -> io::Result<Option<crate::character_files::SourceSpan>> {
        let (offset, bytes) = match (character, kind) {
            (7, 0) => (64, &self.model),
            (7, 2) => (256, &self.animation),
            (7, crate::character_files::ACTION_KIND) => (128, &self.action),
            _ => return Ok(None),
        };
        Ok(Some(crate::character_files::SourceSpan {
            disk: 1213,
            offset,
            length: bytes.len() as u64,
        }))
    }
    fn prepare_character_file(
        &mut self,
        span: crate::character_files::SourceSpan,
    ) -> io::Result<Option<std::sync::Arc<[u8]>>> {
        assert_eq!(span.disk, 1213);
        Ok(Some(match span.offset {
            64 => self.model.clone(),
            128 => self.action.clone(),
            256 => self.animation.clone(),
            _ => panic!("unexpected fixture source span"),
        }))
    }
}

#[test]
fn entry_defers_authored_attach_until_model_and_animation_loadcheck_then_replays() -> io::Result<()>
{
    let (mut world, mut interpreter, _) = setup();
    let mut assets = EntryAssets::new();
    let p = world.persons.get_mut(7).unwrap();
    p.flags[0] = 0x20;
    p.action_script = 1;
    p.animation_sets = [1, 1, 0];
    world.run_person_map_membership(&mut assets, &mut interpreter, 7, 3)?;
    let id = world.actors.find(7, 0).unwrap();
    world.set_tick(1000);
    world.prepare_pending_script_resources(&mut assets)?;
    world.action_load_check_stage()?;
    assert!(!world.action_bindings[&id].pending);
    assert_eq!(world.actors.get(id).unwrap().shared_model_load, Some(9));
    let saved = crate::checkpoint::WorldState::capture(&world);
    let saved_interpreter = interpreter.clone();
    let pending_digest = world.seeded_digest("person-entry".into());
    let mut completed_digest = None;
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
            interpreter = saved_interpreter.clone();
            assert_eq!(world.seeded_digest("person-entry".into()), pending_digest);
        }
        world.run_person_actor_entry(&mut assets, &mut interpreter, 7)?;
        assert_eq!(world.persons.get(7).unwrap().phase, 1);
        assert!(interpreter.slots().iter().all(|slot| !slot.live()));
        assert!(!world.actors.get(id).unwrap().data_attached);

        world.model_resources.set_fast(true);
        world.run_shared_model_resources(&mut assets)?;
        world.run_person_actor_entry(&mut assets, &mut interpreter, 7)?;
        assert_eq!(
            world.persons.get(7).unwrap().phase,
            1,
            "resource development alone does not retire actor pending bits"
        );
        world.shared_model_load_check_stage(&mut assets)?;
        assert_eq!(world.actors.get(id).unwrap().shared_model_load, Some(0));
        assert_eq!(
            world.actors.get(id).unwrap().animation.loaded_sources[1].as_deref(),
            Some(b"animation".as_slice())
        );
        assert!(!world.actors.get(id).unwrap().data_attached);
        world.run_person_actor_entry(&mut assets, &mut interpreter, 7)?;
        assert_eq!(world.persons.get(7).unwrap().phase, 3);
        assert!(
            interpreter
                .slots()
                .iter()
                .any(|slot| { slot.live() && slot.mode() == 2 && slot.script_number == 1 })
        );
        interpreter.run(&mut WorldHost {
            world: &mut world,
            assets: &mut assets,
        })?;
        assert!(world.actors.get(id).unwrap().data_attached);
        world.run_person_actor_entry(&mut assets, &mut interpreter, 7)?;
        assert_eq!(world.persons.get(7).unwrap().phase, 16);
        assert!(interpreter.slots().iter().all(|slot| !slot.live()));
        let digest = world.seeded_digest("person-entry".into());
        if let Some(expected) = &completed_digest {
            assert_eq!(&digest, expected);
        } else {
            completed_digest = Some(digest);
        }
    }
    Ok(())
}

#[test]
fn entry_waits_for_owned_group_and_explicit_include_loads_only() -> io::Result<()> {
    let (mut world, mut interpreter, mut assets) = setup();
    world.run_person_map_membership(&mut assets, &mut interpreter, 7, 3)?;
    world.prepare_pending_script_resources(&mut assets)?;
    world.action_load_check_stage()?;
    let primary = world.actors.find(7, 0).unwrap();
    world.actors.create(3001, (7 << 8) | 10, None, 0)?;
    world.actors.create(3002, 11, None, 0)?;
    world.actors.create(3003, (8 << 8) | 12, None, 0)?;
    let related = world.actors.find(3001, 10).unwrap();
    let included = world.actors.find(3002, 11).unwrap();
    let unrelated = world.actors.find(3003, 12).unwrap();
    world.persons.get_mut(7).unwrap().includes[0] = (11 << 16) | 3002;
    world.actors.get_mut(primary).unwrap().shared_model_load = Some(0x800);
    world.actors.get_mut(related).unwrap().shared_model_load = Some(1);
    world.actors.get_mut(included).unwrap().shared_model_load = Some(1 << 9);
    world.actors.get_mut(unrelated).unwrap().shared_model_load = Some(0x3ff);
    world.set_tick(1000);
    world.run_person_actor_entry(&mut assets, &mut interpreter, 7)?;
    assert_eq!(world.persons.get(7).unwrap().phase, 1);
    world.actors.get_mut(related).unwrap().shared_model_load = Some(0x800);
    world.run_person_actor_entry(&mut assets, &mut interpreter, 7)?;
    assert_eq!(world.persons.get(7).unwrap().phase, 1);
    world.actors.get_mut(included).unwrap().shared_model_load = Some(0x800);
    world.run_person_actor_entry(&mut assets, &mut interpreter, 7)?;
    assert_eq!(
        world.persons.get(7).unwrap().phase,
        3,
        "unrelated loads and auto-attach metadata are outside native readiness mask"
    );
    Ok(())
}
#[test]
fn includes_allocate_distinct_variants_and_reuse_resolved_handles() -> io::Result<()> {
    let (mut world, mut interpreter, mut assets) = setup();
    world.persons.get_mut(7).unwrap().includes = [(1 << 24) | 3001, (1 << 24) | 3001];
    world.run_person_map_membership(&mut assets, &mut interpreter, 7, 3)?;
    let includes = world.persons.get(7).unwrap().includes;
    assert_eq!((includes[0] >> 16) & 255, 10);
    assert_eq!((includes[1] >> 16) & 255, 11);
    world.persons.get_mut(7).unwrap().phase = 0;
    world.run_person_map_membership(&mut assets, &mut interpreter, 7, 3)?;
    assert_eq!(world.persons.get(7).unwrap().includes, includes);
    assert_eq!(world.actors.iter().filter(|a| a.number == 3001).count(), 2);
    Ok(())
}
#[test]
fn deleting_a_persons_character_clears_its_slot_and_lets_all_check_recreate_it() -> io::Result<()> {
    let (mut world, mut interpreter, mut assets) = setup();
    world.persons.get_mut(7).unwrap().includes[0] = (1 << 24) | 3001;
    world.run_person_map_membership(&mut assets, &mut interpreter, 7, 3)?;
    let p = world.persons.get_mut(7).unwrap();
    assert_eq!(p.includes[0], (10 << 16) | (1 << 24) | 3001);
    p.phase = 16;
    p.reaction = 3;
    p.percent_bounds = [100, 5000];
    p.through_state = 5;
    // An include's packed word is nonzero, so its own release leaves the
    // person alone.
    let include = world.actors.find(3001, 10).unwrap();
    world.delete_actor_with_scripts(&mut assets, Some(&mut interpreter), include, 0)?;
    assert_eq!(world.persons.get(7).unwrap().phase, 16);
    world.actors.create(3001, 10, None, 0)?;

    // An event script deletes the person's own character (SC21).
    let id = world.actors.find(7, 0).unwrap();
    world.delete_actor_with_scripts(&mut assets, Some(&mut interpreter), id, 1)?;

    let p = world.persons.get(7).unwrap();
    assert_eq!(
        (p.phase, p.reaction, p.percent_bounds, p.through_state),
        (0, 0, [0, 0], 0),
        "CharacterRelease 2854B0 runs DeleteCharacterSlot 29C1F0"
    );
    assert_eq!(p.includes[0], (1 << 24) | 3001);
    assert!(world.actors.find(3001, 10).is_none());
    // AllCheckMapInOut's entry pass can now create it again.
    world.run_person_map_membership(&mut assets, &mut interpreter, 7, 1)?;
    assert!(world.actors.find(7, 0).is_some());
    assert_eq!(world.persons.get(7).unwrap().phase, 1);
    Ok(())
}
#[test]
fn stalled_schedule_temporarily_passes_collision_and_restores_native_mask() -> io::Result<()> {
    let (mut world, mut interpreter, mut assets) = setup();
    world.run_person_map_membership(&mut assets, &mut interpreter, 7, 3)?;
    let id = world.actors.find(7, 0).unwrap();
    let input = world.move_tick_input(id);
    let actor = world.actors.get_mut(id).unwrap();
    actor.floor.attribute = 0x45;
    actor.movement.alloc_buffer(2, 0)?;
    actor
        .movement
        .set_point_data(0, Some([0.0, 0.0, 0.0]), 0, 1, 1.0, 0)?;
    actor
        .movement
        .set_point_data(1, Some([0.0, 0.0, 100.0]), 0, 1, 1.0, 0)?;
    actor.movement.move_start(0x100, 0.0, &input);
    actor.movement.run(&input);
    assert!(actor.movement.running());
    world.check_person_through(7);
    for _ in 0..29 {
        world.check_person_through(7);
    }
    assert_eq!(world.actors.get(id).unwrap().floor.attribute, 0x45);
    world.check_person_through(7);
    assert_eq!(world.persons.get(7).unwrap().through_state, 128);
    assert_eq!(world.actors.get(id).unwrap().floor.attribute, 0x40);
    for _ in 0..29 {
        world.check_person_through(7);
    }
    assert_eq!(world.persons.get(7).unwrap().through_state, 0);

    assert_eq!(world.actors.get(id).unwrap().floor.attribute, 0x41);
    Ok(())
}
