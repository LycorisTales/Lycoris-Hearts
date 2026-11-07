//! Shared synthetic EVD and session setup for the integration tests.
//!
//! This module has no tests of its own: Cargo compiles each integration target
//! separately. Keep build identity and non-default session policies explicit at
//! the call site; these fixtures do not supply an accuracy oracle.
#![allow(dead_code)]

pub mod animation;
pub mod background;
pub mod equipment;

use lycoris_core::GameBuild;
use lycoris_engine::{
    commands::DecodedCommand,
    complement::ClipFacts,
    flags::EventFlags,
    rng::EngineRandom,
    session::{
        EventEntry, LAYOUT_VERSION, PlaybackSession, PreparedEvent, PreparedIdentity,
        ReplayTranscript, SessionOptions, SessionSnapshotExport, SnapshotCodec,
    },
    world::{EventAssets, PackageFacts, PlaybackPolicy},
};
use std::{io, sync::Arc};

/// Raw EVD words including flags and marker pointer, after the magic word.
pub fn evd(words: &[u32]) -> Vec<u8> {
    [0x0144_5645u32]
        .into_iter()
        .chain(words.iter().copied())
        .flat_map(u32::to_le_bytes)
        .collect()
}

pub fn header(opcode: u8, count: u8, argument: u8, keep_going: bool) -> u32 {
    u32::from(opcode)
        | (u32::from(count) << 8)
        | (u32::from(argument) << 16)
        | (u32::from(keep_going) << 31)
}

/// One command per Run: keep-going is clear, as in the original fixtures.
pub fn command(opcode: u8, argument: u8, operands: &[u32]) -> Vec<u32> {
    let count = u8::try_from(operands.len()).unwrap_or(0);
    let mut out = vec![header(opcode, count, argument, false)];
    out.extend_from_slice(operands);
    out
}

pub fn decoded_command(opcode: u8, argument: u8, operands: &[u32]) -> DecodedCommand {
    let count = u8::try_from(operands.len()).unwrap_or(0);
    DecodedCommand {
        offset: 0,
        header: header(opcode, count, argument, false),
        opcode,
        argument,
        operand_count: count,
        keep_going: false,
        operands: operands.to_vec(),
    }
}

pub fn selector(id: u16, variant: u8) -> u32 {
    u32::from(id) | (u32::from(variant) << 16)
}

pub fn prepared(payload: Vec<u8>) -> PreparedEvent {
    prepared_for(payload, GameBuild::Debug)
}

pub fn prepared_usa(payload: Vec<u8>) -> PreparedEvent {
    prepared_for(payload, GameBuild::Usa)
}

/// Event 0/1, mode 1, empty dependencies, with the original test identity.
pub fn prepared_for(payload: impl Into<Arc<[u8]>>, build: GameBuild) -> PreparedEvent {
    PreparedEvent {
        identity: PreparedIdentity {
            source_revision: "test".to_owned(),
            build,
            semantic_version: "test",
            layout_version: LAYOUT_VERSION,
        },
        entry: EventEntry {
            file: 0,
            script: 1,
            mode: 1,
            schedule_percent: 0.0,
        },
        payload: payload.into(),
        dependencies: Default::default(),
        discovery: Default::default(),
        diagnostics: Vec::new(),
    }
}

/// Preserve the original zero flag bank and script RNG seed 1.
pub fn session_options() -> SessionOptions {
    SessionOptions::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1))
}

pub fn session_with(
    payload: Vec<u8>,
    assets: impl EventAssets + 'static,
    build: GameBuild,
    policy: PlaybackPolicy,
) -> io::Result<PlaybackSession> {
    let mut options = session_options();
    options.policy = policy;
    PlaybackSession::start(prepared_for(payload, build), Box::new(assets), options)
}

/// The fixed package/clip answers shared by the session and timing fixtures.
pub struct FactsAssets {
    pub facts: Option<PackageFacts>,
    pub clips: Option<ClipFacts>,
}

/// Explicit synthetic RCAD: present, with no optional actor classes enabled.
/// Tests of missing metadata use their own unanswered provider instead.
pub fn no_optional_actor_facts() -> PackageFacts {
    PackageFacts {
        present: true,
        ..PackageFacts::default()
    }
}

impl Default for FactsAssets {
    fn default() -> Self {
        Self {
            facts: Some(no_optional_actor_facts()),
            clips: None,
        }
    }
}

impl EventAssets for FactsAssets {
    fn package_facts(
        &mut self,
        _disk: lycoris_core::DiskIndex,
    ) -> io::Result<Option<PackageFacts>> {
        Ok(self.facts)
    }

    fn clip_facts(
        &mut self,
        _disk: lycoris_core::DiskIndex,
        _index: u32,
    ) -> io::Result<Option<ClipFacts>> {
        Ok(self.clips)
    }
}

/// Everything `session` recorded since `record_inputs(true)` (or its last
/// take), with music resumed afterwards.
pub fn recorded(session: &mut PlaybackSession) -> io::Result<ReplayTranscript> {
    let transcript = session.take_recorded_inputs()?;
    session.resume_bgm_after_export()?;
    Ok(transcript)
}

/// Rewind the way a host does now that a session keeps no history: replay
/// `recorded` (inputs recorded since tick 0) on `fresh`, an identically
/// started session, up to `target`. Returns the replayed session and the
/// digest of its picture at `target`.
pub fn replay_to(
    mut fresh: PlaybackSession,
    recorded: &ReplayTranscript,
    target: u64,
) -> io::Result<(PlaybackSession, String)> {
    fresh.install_replay_transcript(recorded.until(target)?)?;
    if target == 0 {
        let digest = fresh.publish_initial_picture()?.digest;
        return Ok((fresh, digest));
    }
    let mut digest = String::new();
    while fresh.replay_transcript_target().is_some() {
        digest = fresh.replay_transcript_step()?.digest;
    }
    Ok((fresh, digest))
}

/// The game's snapshot codec (`lycoris-snapshot` depends on the engine, so
/// the tests instantiate the same functions here).
pub const CODEC: SnapshotCodec = SnapshotCodec {
    encode: |snapshot| lycoris_engine::snapshot::encode(snapshot),
    decode: |bytes, sound| lycoris_engine::snapshot::decode_session(bytes, sound),
};

/// Save `session` at its current tick, with music resumed afterwards.
pub fn save(session: &mut PlaybackSession) -> io::Result<SessionSnapshotExport> {
    let saved = session.export_snapshot(CODEC)?;
    session.resume_bgm_after_export()?;
    Ok(saved)
}

/// `fresh`, an identically started session, restored to `saved`.
pub fn restore(
    mut fresh: PlaybackSession,
    saved: &SessionSnapshotExport,
) -> io::Result<PlaybackSession> {
    fresh.install_snapshot(&saved.bytes, CODEC)?;
    Ok(fresh)
}
