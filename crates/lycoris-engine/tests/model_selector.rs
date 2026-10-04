use crate::common;
use common::command;
use common::evd;
use common::selector as selector_word;

use lycoris_core::{DiskIndex, GameBuild};
use lycoris_engine::{
    actors::{AttributeFacts, ModelFacts},
    checkpoint::SessionCheckpoint,
    flags::EventFlags,
    head_look::{LookAttributes, LookLimits},
    rng::EngineRandom,
    session::PlaybackSession,
    world::{EventAssets, LookFacts, PackageFacts, PlaybackPolicy},
};
use std::{
    io,
    sync::{Arc, Mutex},
};

fn load_model(id: u16, selector: u8, second: u8) -> Vec<u32> {
    command(
        0x20,
        0x01,
        &[
            selector_word(id, 0),
            0x0000_0001,
            u32::from(selector) | (u32::from(second) << 8),
        ],
    )
}

use common::prepared;

// ---------------------------------------------------------------------------
// A provider whose answers differ per model
// ---------------------------------------------------------------------------

/// Answers a different `RCAD` block per `(disk, selector)` and records every
/// pair it was asked for, so a test can say both *what* was installed and
/// *which model* the session asked about.
type AskLog = Arc<Mutex<Vec<(u32, Option<u8>)>>>;

#[derive(Debug, Default)]
struct ModelAssets {
    asked: AskLog,
    looked: AskLog,
}

/// The expression count each selector's block carries. `None` — the package's
/// own first non-empty kind-0 entry — is model 1's, which is what a create
/// resolves before any modelling word has run.
fn expressions_of(selector: Option<u8>) -> u16 {
    match selector {
        None | Some(1) => 7,
        Some(43) => 21,
        Some(other) => u16::from(other),
    }
}

impl EventAssets for ModelAssets {
    fn package_facts_for(
        &mut self,
        disk: DiskIndex,
        selector: Option<u8>,
    ) -> io::Result<Option<PackageFacts>> {
        if let Ok(mut asked) = self.asked.lock() {
            asked.push((disk.0, selector));
        }
        Ok(Some(PackageFacts {
            present: true,
            attributes: AttributeFacts {
                face_morph: selector != Some(43),
                attach_flag: true,
                eye_control: selector != Some(43),
                expressions: expressions_of(selector),
                ground_sound_flags: 0,
                ground_effect: false,
                option_class: false,
                ..Default::default()
            },
        }))
    }

    fn look_facts_for(
        &mut self,
        disk: DiskIndex,
        selector: Option<u8>,
    ) -> io::Result<Option<LookFacts>> {
        if let Ok(mut looked) = self.looked.lock() {
            looked.push((disk.0, selector));
        }
        let joints = selector.map_or(2, |selector| if selector == 43 { 5 } else { 2 });
        Ok(Some(LookFacts {
            default_rotation_speed: Some(if selector == Some(43) { 0.43 } else { 0.01 }),
            movement_angle_limit: Some(if selector == Some(43) { 1.43 } else { 1.01 }),
            interaction_bounds: None,
            attributes: LookAttributes {
                joints,
                weights: [1.0; lycoris_engine::head_look::MAX_JOINTS],
                axis_z: false,
                limits: LookLimits {
                    pitch_min: -1.0,
                    pitch_max: 1.0,
                    yaw: 1.0,
                },
            },
            eye_enabled: false,
            landscape_follow: selector == Some(43),
            collision_attribute: u32::from(selector.unwrap_or(1)),
            bustup: None,
        }))
    }
}

fn session_and_log(words: &[u32]) -> io::Result<(PlaybackSession, AskLog)> {
    let assets = ModelAssets::default();
    let asked = Arc::clone(&assets.asked);
    let mut options = common::session_options();
    options.policy = PlaybackPolicy::default();
    let session = PlaybackSession::start(prepared(evd(words)), Box::new(assets), options)?;
    Ok((session, asked))
}

fn session_with(words: &[u32]) -> io::Result<PlaybackSession> {
    Ok(session_and_log(words)?.0)
}

// ---------------------------------------------------------------------------
// Cases
// ---------------------------------------------------------------------------

#[test]
fn a_model_change_re_resolves_the_facts_for_the_new_model() -> io::Result<()> {
    let mut words = vec![0, 0];
    // Create and load model 1, then replace it with model 43 — the console
    // reference input for Jack in 500/13.
    words.extend(load_model(1141, 1, 1));
    words.extend(command(0x0f, 0, &[]));
    words.extend(load_model(1141, 43, 1));
    words.extend(command(0, 0, &[]));
    let (mut session, asked) = session_and_log(&words)?;
    session.advance(6)?;

    // The provider was asked for the *model*, not merely for the disk: the
    // create resolves the package default and the model load asks for 43.
    let asked = asked
        .lock()
        .map_err(|_| io::Error::other("ask log"))?
        .clone();
    assert!(
        asked.contains(&(1652, Some(43))),
        "the selector reached the provider: {asked:?}"
    );

    let actor = session
        .world()
        .actors
        .iter()
        .find(|actor| actor.number == 1141)
        .ok_or_else(|| io::Error::other("no actor"))?;
    assert_eq!(actor.modelling_selector, Some(43));
    assert_eq!(actor.model_facts, ModelFacts::Installed(Some(43)));
    assert_eq!(
        actor.attributes.map(|facts| facts.expressions),
        Some(expressions_of(Some(43))),
        "the attributes are model 43's, not the ones model 1 installed"
    );
    assert_eq!(
        actor.attributes.map(|facts| facts.face_morph),
        Some(false),
        "model 43 carries no face morph; model 1 did"
    );
    assert_eq!(actor.look_attributes.map(|look| look.joints), Some(5));
    assert_eq!(actor.floor.attribute, 43);
    assert!(actor.floor.landscape_follow);
    // The character-tied half survives: the slot, the entity number, the band
    // and the animation-set word the model load installed in slot 0.
    assert_eq!(actor.number, 1141);

    assert_eq!(actor.file.map(|file| file.disk), Some(DiskIndex(1652)));
    assert_eq!(actor.animation_slot(0), Some(0x400 | 43));
    Ok(())
}

#[test]
fn an_unchanged_selector_neither_reloads_nor_re_resolves() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(load_model(1141, 4, 1));
    words.extend(command(0x0f, 0, &[]));
    words.extend(load_model(1141, 4, 2));
    words.extend(command(0, 0, &[]));
    let mut session = session_with(&words)?;
    session.advance(6)?;
    let actor = session
        .world()
        .actors
        .iter()
        .find(|actor| actor.number == 1141)
        .ok_or_else(|| io::Error::other("no actor"))?;
    assert_eq!(actor.modelling_selector, Some(4));
    assert_eq!(actor.model_facts, ModelFacts::Installed(Some(4)));
    // Second = 2 would have installed 0xc04 in slot 0 had the load run.
    assert_eq!(actor.animation_slot(0), Some(0x400 | 4));
    assert_eq!(actor.attributes.map(|facts| facts.expressions), Some(4));
    Ok(())
}

#[test]
fn model_zero_drops_the_model_tied_facts() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(load_model(1141, 2, 1));
    words.extend(command(0x0f, 0, &[]));
    words.extend(load_model(1141, 0, 1));
    words.extend(command(0, 0, &[]));
    let mut session = session_with(&words)?;
    session.advance(6)?;
    let actor = session
        .world()
        .actors
        .iter()
        .find(|actor| actor.number == 1141)
        .ok_or_else(|| io::Error::other("no actor"))?;
    assert_eq!(actor.modelling_selector, Some(0));
    assert_eq!(actor.model_facts, ModelFacts::Unresolved);
    assert_eq!(actor.attributes, None);
    assert_eq!(actor.look_attributes, None);
    assert!(!actor.data_attached);
    // The character is still live and still in its band.
    assert_eq!(actor.number, 1141);
    Ok(())
}

/// The selector is published per tick, and the digest folds it: two runs that
/// differ only in the model publish different digests.
#[test]
fn the_selector_is_published_and_enters_the_digest() -> io::Result<()> {
    let digest_for = |selector: u8| -> io::Result<(String, Option<u8>)> {
        let mut words = vec![0, 0];
        words.extend(load_model(1141, selector, 1));
        words.extend(command(0x0f, 0, &[]));
        words.extend(command(0, 0, &[]));
        let mut session = session_with(&words)?;
        let outcomes = session.advance(4)?;
        let digest = outcomes
            .last()
            .map(|outcome| outcome.digest.clone())
            .ok_or_else(|| io::Error::other("no outcome"))?;
        let tick = outcomes
            .last()
            .map(|outcome| outcome.tick)
            .ok_or_else(|| io::Error::other("no outcome"))?;
        let published = session
            .history()
            .peek(tick)
            .and_then(|snapshot| snapshot.actors.iter().find(|actor| actor.character == 1141))
            .ok_or_else(|| io::Error::other("no published actor"))?
            .modelling_selector;
        Ok((digest, published))
    };
    let (one, published_one) = digest_for(1)?;
    let (forty_three, published_forty_three) = digest_for(43)?;
    assert_eq!(published_one, Some(1));
    assert_eq!(published_forty_three, Some(43));
    assert_ne!(
        one, forty_three,
        "the model is part of what a tick published, so it is part of its digest"
    );
    Ok(())
}

/// A checkpoint carries the model, the facts resolved for it and the record
/// saying which model they belong to, so a restore does not leave a selector
/// pointing at another model's attributes — and the session's own seek
/// reproduces the digest uninterrupted execution published.
#[test]
fn a_checkpoint_round_trip_preserves_the_model_and_its_facts() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(load_model(1141, 1, 1));
    words.extend(command(0x0f, 0, &[]));
    words.extend(load_model(1141, 43, 1));
    for _ in 0..10 {
        words.extend(command(0x0f, 0, &[]));
    }
    words.extend(command(0, 0, &[]));
    let mut session = session_with(&words)?;
    session.advance(6)?;

    let before = session
        .world()
        .actors
        .iter()
        .find(|actor| actor.number == 1141)
        .cloned()
        .ok_or_else(|| io::Error::other("no actor"))?;
    assert_eq!(before.modelling_selector, Some(43));
    let checkpoint = SessionCheckpoint::capture(
        session.generation(),
        session.interpreter(),
        session.world(),
        session.last_digest(),
    );
    let digest_at_capture = session.last_digest().to_owned();
    let tick_at_capture = session.tick();
    session.advance(4)?;

    // Restore into a *fresh* world, so what is asserted is what the checkpoint
    // carries rather than what the live world still holds.
    let mut interpreter = lycoris_engine::interpreter::Interpreter::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(1),
    );
    let mut world = lycoris_engine::world::World::new(GameBuild::Debug, PlaybackPolicy::default());
    checkpoint.restore(&mut interpreter, &mut world)?;
    let restored = world
        .actors
        .iter()
        .find(|actor| actor.number == 1141)
        .ok_or_else(|| io::Error::other("no restored actor"))?;
    assert_eq!(restored.modelling_selector, Some(43));
    assert_eq!(restored.model_facts, ModelFacts::Installed(Some(43)));
    assert_eq!(restored.attributes, before.attributes);
    assert_eq!(restored.default_rotation_speed, Some(0.43));
    assert_eq!(restored.movement_angle_limit, Some(1.43));
    assert_eq!(
        restored.look_attributes.map(|look| look.joints),
        before.look_attributes.map(|look| look.joints)
    );
    assert_eq!(restored.floor.attribute, before.floor.attribute);
    assert!(restored.floor.landscape_follow);

    // And the session's own seek back to the capture tick reproduces the digest
    // uninterrupted execution published there, model included.
    let report = session.seek(tick_at_capture, |_| false)?;
    assert_eq!(report.digest, digest_at_capture);
    let sought = session
        .world()
        .actors
        .iter()
        .find(|actor| actor.number == 1141)
        .ok_or_else(|| io::Error::other("no actor after seek"))?;
    assert_eq!(sought.modelling_selector, Some(43));
    assert_eq!(sought.model_facts, ModelFacts::Installed(Some(43)));
    Ok(())
}
