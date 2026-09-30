use super::*;
fn compressed(data: &[u8]) -> Vec<u8> {
    let mut b = b"SLZ\0".to_vec();
    b.extend_from_slice(&(data.len() as u32).to_le_bytes());
    b.extend_from_slice(&(data.len() as u32).to_le_bytes());
    b.extend_from_slice(&0u32.to_le_bytes());
    b.extend_from_slice(data);
    b
}
fn packet(model: &[u8]) -> Arc<[u8]> {
    let mut b = b"Kods".to_vec();
    b.extend_from_slice(&8u32.to_le_bytes());
    b.resize(40, 255);
    for (index, data) in [
        (0, b"attributes".as_slice()),
        (1, model),
        (2, b"collision".as_slice()),
        (7, b"animation".as_slice()),
    ] {
        let offset = (b.len() - 40) as u32;
        b[8 + index * 4..12 + index * 4].copy_from_slice(&offset.to_le_bytes());
        b.extend_from_slice(&compressed(data));
    }
    b.into()
}
struct Inputs {
    disk: u32,
    packet: Arc<[u8]>,
    packed: bool,
    animation: Option<Arc<[u8]>>,
}
impl Locator for Inputs {
    fn locate(&mut self, _: u16, kind: u8, _: u16) -> io::Result<Option<Source>> {
        let data = if kind == 0 {
            self.packet.clone()
        } else if kind == 6 {
            let Some(data) = self.animation.clone() else {
                return Ok(None);
            };
            data
        } else {
            return Ok(None);
        };
        Ok(Some(Source {
            span: SourceSpan {
                disk: self.disk,
                offset: 0,
                length: data.len() as u64,
            },
            packed: self.packed.then_some(data),
        }))
    }
}
fn inputs(model: &[u8]) -> Inputs {
    Inputs {
        disk: 1940,
        packet: packet(model),
        packed: true,
        animation: Some(Arc::from(b"external-animation".as_slice())),
    }
}
fn key(selector: u16) -> Key {
    Key {
        character: 3001,
        selector,
    }
}
#[test]
fn world_digest_tracks_replaced_source_content_and_mutable_resource_state() -> io::Result<()> {
    use crate::{
        checkpoint::WorldState,
        world::{PlaybackPolicy, World},
    };
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    world
        .model_resources
        .load_model(key(1), 0, 1, &mut inputs(b"model content"))?;
    let digest = world.seeded_digest("resource-content".into());
    let checkpoint = WorldState::capture(&world);
    let data = world.model_resources.models[0].file.data.as_mut().unwrap();
    *data = Arc::from(data.as_ref());
    assert_eq!(
        world.seeded_digest("resource-content".into()),
        digest,
        "allocation identity does not change the state digest"
    );
    let data = world.model_resources.models[0].file.data.as_mut().unwrap();
    Arc::make_mut(data)[0] ^= 1;
    assert_ne!(
        world.seeded_digest("resource-content".into()),
        digest,
        "same-length replacement content must invalidate its digest"
    );
    checkpoint.restore(&mut world)?;
    assert_eq!(world.seeded_digest("resource-content".into()), digest);
    world.model_resources.models[0].references += 1;
    assert_ne!(
        world.seeded_digest("resource-content".into()),
        digest,
        "live metadata is folded even when source allocation is unchanged"
    );
    checkpoint.restore(&mut world)?;
    assert_eq!(world.seeded_digest("resource-content".into()), digest);
    Ok(())
}
#[test]
fn world_checkpoint_restores_inflight_resources_and_digest() -> io::Result<()> {
    use crate::{
        checkpoint::WorldState,
        world::{PlaybackPolicy, World},
    };
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    let base_digest = world.seeded_digest("model-checkpoint".into());
    let mut source = inputs(&vec![0x5a; 140000]);
    world
        .model_resources
        .load_model(key(1), 0, 2, &mut source)?;
    for _ in 0..32 {
        world.model_resources.run_models(false, &mut source)?;
        if world
            .model_resources
            .model(key(1))
            .unwrap()
            .development
            .as_ref()
            .unwrap()
            .phase
            == 5
        {
            break;
        }
    }
    assert_eq!(
        world
            .model_resources
            .model(key(1))
            .unwrap()
            .development
            .as_ref()
            .unwrap()
            .phase,
        5
    );
    world.model_resources.run_models(false, &mut source)?;
    let checkpoint = WorldState::capture(&world);
    let digest = world.seeded_digest("model-checkpoint".into());
    assert_ne!(digest, base_digest);
    let mut empty = checkpoint.clone();
    empty.model_resources = ModelResources::default();
    assert_eq!(
        checkpoint.retained_bytes() - empty.retained_bytes(),
        checkpoint.model_resources.retained_bytes()
    );
    assert!(checkpoint.model_resources.retained_bytes() > 140000);
    world.model_resources.run_models(false, &mut source)?;
    assert_ne!(world.seeded_digest("model-checkpoint".into()), digest);
    world.model_resources.run_models(true, &mut source)?;
    let completed = world.model_resources.clone();
    world.model_resources.release_model(key(1), 2);
    world.model_resources.release_animation(key(0x1801), 2);
    assert!(!world.model_resources.is_pristine()); // Keep stale-I/O generation history.
    checkpoint.restore(&mut world)?;
    assert_eq!(world.model_resources, checkpoint.model_resources);
    assert_eq!(world.seeded_digest("model-checkpoint".into()), digest);
    world.model_resources.run_models(true, &mut source)?;
    assert_eq!(world.model_resources, completed);
    Ok(())
}
#[test]
fn manager_run_serializes_pending_development_and_fast_visits_all() -> io::Result<()> {
    let mut source = inputs(&vec![0x5a; 140000]);
    let mut pool = ModelResources::default();
    // An unfinished read at the head does not prevent later eligible work.
    source.packed = false;
    pool.load_model(key(1), 0, 1, &mut source)?;
    source.packed = true;
    for selector in 2..=4 {
        pool.load_model(key(selector), 0, 1, &mut source)?;
    }
    let untouched = pool.model(key(3)).unwrap().clone();
    for _ in 0..32 {
        pool.run_models(false, &mut source)?;
        // The successor must not advance even on the predecessor's final Run.
        assert_eq!(pool.model(key(3)).unwrap(), &untouched);
        assert_eq!(pool.model(key(1)).unwrap().file.status, 2);
        if pool.get_model(key(2)).is_ok() {
            break;
        }
    }
    assert!(pool.get_model(key(2)).is_ok());
    pool.run_models(false, &mut source)?;
    assert_ne!(pool.model(key(3)).unwrap(), &untouched);
    assert_eq!(pool.model(key(4)).unwrap().file.status, 4);
    // Switching modes during development completes both eligible records.
    pool.run_models(true, &mut source)?;
    assert!(pool.get_model(key(3)).is_ok());
    assert!(pool.get_model(key(4)).is_ok());
    assert_eq!(pool.model(key(1)).unwrap().file.status, 2);
    let settled = pool.clone();
    pool.run_models(false, &mut source)?;
    pool.run_models(true, &mut source)?;
    assert_eq!(pool, settled);
    Ok(())
}
#[test]
fn element_and_actor_references_survive_independent_release() -> io::Result<()> {
    let mut source = inputs(b"model");
    let mut pool = ModelResources::default();
    assert_eq!(pool.load_model(key(1), 0, 1, &mut source)?, 0);
    assert_eq!(pool.load_model(key(1), 0, 1, &mut source)?, 0);
    assert_eq!(pool.model(key(1)).unwrap().references, 2);
    assert_eq!(pool.animation(key(0x1801)).unwrap().references, 2);
    assert_eq!(pool.animation(key(0x1801)).unwrap().file.status, 0x82);
    assert_eq!(
        pool.develop(key(1), true, &mut source)?,
        DevelopmentResult::Complete
    );
    let model = pool.get_model(key(1)).unwrap();
    assert_eq!(model.file.data.as_deref(), Some(b"model".as_slice()));
    assert_eq!(model.attributes.as_deref(), Some(b"attributes".as_slice()));
    assert_eq!(model.collision.as_deref(), Some(b"collision".as_slice()));
    let animation = pool.animation(key(0x1801)).unwrap();
    assert_eq!(animation.references, 2);
    assert_eq!(
        animation.file.data.as_deref(),
        Some(b"animation".as_slice())
    );
    for remaining in [1, 0] {
        pool.release_model(key(1), 1);
        pool.release_animation(key(0x1801), 1);
        assert_eq!(
            pool.model(key(1)).map(|n| n.references).unwrap_or(0),
            remaining
        );
        assert_eq!(
            pool.animation(key(0x1801))
                .map(|n| n.references)
                .unwrap_or(0),
            remaining
        );
    }
    assert!(pool.models().is_empty() && pool.animations().is_empty());
    Ok(())
}
#[test]
fn real_decoder_state_and_buffers_restore_mid_model_development() -> io::Result<()> {
    let bytes = vec![0x5a; 140000];
    let mut source = inputs(&bytes);
    let mut pool = ModelResources::default();
    pool.load_model(key(1), 0, 1, &mut source)?;
    while pool
        .model(key(1))
        .unwrap()
        .development
        .as_ref()
        .unwrap()
        .phase
        != 5
    {
        pool.develop(key(1), false, &mut source)?;
    }
    assert_eq!(
        pool.develop(key(1), false, &mut source)?,
        DevelopmentResult::Pending
    );
    let mut restored = pool.clone();
    while pool.develop(key(1), false, &mut source)? != DevelopmentResult::Complete {}
    assert_eq!(
        restored.develop(key(1), true, &mut source)?,
        DevelopmentResult::Complete
    );
    assert_eq!(restored, pool);
    assert_eq!(
        pool.get_model(key(1)).unwrap().file.data.as_deref(),
        Some(bytes.as_slice())
    );
    Ok(())
}
#[test]
fn pending_source_and_stale_completion_do_not_fill_animation_placeholder() -> io::Result<()> {
    let mut source = inputs(b"model");
    source.packed = false;
    let mut pool = ModelResources::default();
    pool.load_model(key(1), 0, 1, &mut source)?;
    let incarnation = pool.model(key(1)).unwrap().file.incarnation;
    assert_eq!(
        pool.develop(key(1), false, &mut source)?,
        DevelopmentResult::SourceUnavailable
    );
    assert_eq!(pool.get_model(key(1)).unwrap_err(), -2);
    let animation = pool.animation(key(0x1801)).unwrap().file.incarnation;
    assert!(
        pool.complete_animation(key(0x1801), animation, Arc::from(b"bad".as_slice()))
            .is_err()
    );
    pool.release_model(key(1), 1);
    pool.load_model(key(1), 0, 1, &mut source)?;
    assert!(!pool.complete_model(key(1), incarnation, source.packet.clone())?);
    let incarnation = pool.model(key(1)).unwrap().file.incarnation;
    assert!(pool.complete_model(key(1), incarnation, source.packet.clone())?);
    assert_eq!(
        pool.develop(key(1), true, &mut source)?,
        DevelopmentResult::Complete
    );
    Ok(())
}
#[test]
fn existing_animation_and_missing_animation_metadata_follow_native_branches() -> io::Result<()> {
    let mut source = inputs(b"model");
    let mut pool = ModelResources::default();
    pool.load_animation(key(0x1801), 1, false, None, &mut source)?;
    pool.load_model(key(1), 0, 1, &mut source)?;
    pool.develop(key(1), true, &mut source)?;
    assert_eq!(
        pool.animation(key(0x1801)).unwrap().file.data,
        source.animation
    );
    assert_eq!(pool.animation(key(0x1801)).unwrap().references, 2);
    source.animation = None;
    let mut pool = ModelResources::default();
    pool.load_model(key(1), 0, 1, &mut source)?;
    pool.develop(key(1), true, &mut source)?;
    assert!(pool.animations().is_empty());
    assert!(pool.get_model(key(1)).is_ok());
    Ok(())
}
#[test]
fn release_wildcard_skips_successor_and_priority_reference_survives_ordinary_release()
-> io::Result<()> {
    let mut source = inputs(b"model");
    let mut pool = ModelResources::default();
    for selector in 1..=4 {
        pool.load_model(key(selector), 0, 1, &mut source)?;
    }
    pool.release_model(key(0), u32::MAX);
    assert_eq!(
        pool.models()
            .iter()
            .map(|n| n.key.selector)
            .collect::<Vec<_>>(),
        [2, 4]
    );
    assert_eq!(
        pool.animations().len(),
        4,
        "model release does not own animation release"
    );
    pool.load_model(key(2), 0, 0x8000_0000, &mut source)?;
    pool.release_model(key(2), 1);
    assert_eq!(pool.model(key(2)).unwrap().references, 0x8000_0000);
    pool.release_model(key(2), 0x8000_0000);
    assert!(pool.model(key(2)).is_none());
    Ok(())
}
#[test]
fn unsupported_coupling_refuses_before_mutation_and_decode_errors_latch() -> io::Result<()> {
    let mut source = inputs(b"model");
    let mut pool = ModelResources::default();
    let saved = pool.clone();
    assert!(pool.load_model(key(1), 0x10, 1, &mut source).is_err());
    assert_eq!(pool, saved);
    source.packet = Arc::from(b"invalid".as_slice());
    pool.load_model(key(1), 0, 1, &mut source)?;
    assert!(pool.develop(key(1), true, &mut source).is_err());
    let saved = pool.clone();
    assert!(pool.develop(key(1), true, &mut source).is_err());
    assert_eq!(pool, saved);
    Ok(())
}
#[test]
#[ignore = "reads USA source from LYCORIS_GAME_PATH"]
fn usa_packet_2038_develops_model_metadata_and_linked_animation() -> io::Result<()> {
    let root = std::path::PathBuf::from(
        std::env::var_os("LYCORIS_GAME_PATH").ok_or_else(|| invalid("missing USA source path"))?,
    );
    let packet: Arc<[u8]> = std::fs::read(root.join("2038.kod"))?.into();
    let members = Kods::parse(&packet, 0)?.internal_slices()?;
    let member = |slot: usize| -> io::Result<Arc<[u8]>> {
        let m = members
            .iter()
            .find(|m| m.slot == slot)
            .ok_or_else(|| invalid("USA member absent"))?;
        Ok(Arc::from(&packet[m.offset..m.offset + m.bytes]))
    };
    let animation = member(7)?;
    let expected_model = decoded(&member(1)?)?.unwrap();
    let expected_animation = decoded(&animation)?.unwrap();
    let key = |selector| Key {
        character: 3099,
        selector,
    };
    let mut source = Inputs {
        disk: 2038,
        packet: packet.clone(),
        packed: true,
        animation: Some(animation),
    };
    let mut pool = ModelResources::default();
    pool.load_model(key(1), 0, 1, &mut source)?;
    pool.load_model(key(1), 0, 1, &mut source)?;
    let mut steps = 0;
    let mut saved = None;
    loop {
        let result = pool.develop(key(1), false, &mut source)?;
        steps += 1;
        if pool.model(key(1)).unwrap().work.split.is_some() && saved.is_none() {
            saved = Some(pool.clone());
        }
        if result == DevelopmentResult::Complete {
            break;
        }
        assert!(steps < 30, "development did not complete");
    }
    assert_eq!(
        pool.get_model(key(1)).unwrap().file.data,
        Some(expected_model)
    );
    assert_eq!(
        pool.animation(key(0x1801)).unwrap().file.data,
        Some(expected_animation)
    );
    assert_eq!(pool.animation(key(0x1801)).unwrap().references, 2);
    let mut restored = saved.unwrap();
    restored.develop(key(1), true, &mut source)?;
    assert_eq!(restored, pool);
    println!(
        "USA2038 complete development calls={steps}; model={} attributes={} collision={} animation={}",
        pool.get_model(key(1))
            .unwrap()
            .file
            .data
            .as_ref()
            .unwrap()
            .len(),
        pool.get_model(key(1))
            .unwrap()
            .attributes
            .as_ref()
            .unwrap()
            .len(),
        pool.get_model(key(1))
            .unwrap()
            .collision
            .as_ref()
            .unwrap()
            .len(),
        pool.animation(key(0x1801))
            .unwrap()
            .file
            .data
            .as_ref()
            .unwrap()
            .len()
    );
    Ok(())
}
