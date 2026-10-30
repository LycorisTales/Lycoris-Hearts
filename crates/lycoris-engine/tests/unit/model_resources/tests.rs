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
/// A member whose stream outruns the packet reads on, on the console, into
/// memory nothing loaded (ReMiX entity 12's model entry ends 24 bytes into its
/// member-4 stream). The console still decodes and publishes that buffer, so
/// the member publishes what its loaded bytes decode to, through either
/// decoder, and its placeholder stops loading (a stuck one held 650/2's map
/// change for ever). The model and its other members are untouched.
#[test]
fn a_member_stream_past_the_packet_publishes_its_loaded_prefix() -> io::Result<()> {
    for fast in [true, false] {
        // Member 7 (the 0x1801 animation) is last; cut four bytes off its stream.
        let mut bytes = packet(b"model").to_vec();
        bytes.truncate(bytes.len() - 4);
        let mut source = Inputs {
            packet: Arc::from(bytes),
            ..inputs(b"model")
        };
        let mut pool = ModelResources::default();
        pool.load_model(key(1), 0, 1, &mut source)?;
        let mut result = DevelopmentResult::Pending;
        for _ in 0..64 {
            result = pool.develop(key(1), fast, &mut source)?;
            if result == DevelopmentResult::Complete {
                break;
            }
        }
        assert_eq!(result, DevelopmentResult::Complete, "fast {fast}");
        let model = pool.get_model(key(1)).unwrap();
        assert_eq!(model.file.data.as_deref(), Some(b"model".as_slice()));
        assert_eq!(model.attributes.as_deref(), Some(b"attributes".as_slice()));
        assert_eq!(model.collision.as_deref(), Some(b"collision".as_slice()));
        let animation = pool.animation(key(0x1801)).unwrap();
        assert_eq!(
            animation.file.data.as_deref(),
            Some(b"anima".as_slice()),
            "fast {fast}"
        );
        assert_eq!(animation.file.status & 3, 0, "fast {fast}");
    }
    Ok(())
}
