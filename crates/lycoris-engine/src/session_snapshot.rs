//! Emulator-style session snapshots.
//!
//! A snapshot is a [`SessionCheckpoint`] captured at the current tick, after
//! a Save freeze has stopped the music service, plus the few session and
//! world fields outside it that a later Run reads. Installing it on a freshly
//! started session replaces that session's state with no input replay;
//! providers are re-synced and the music service restarts at the saved cut.
//!
//! The session keeps no history. A host that rewinds records inputs
//! ([`PlaybackSession::record_inputs`]) and pairs each
//! [`PlaybackSession::take_recorded_inputs`] with a snapshot.
use super::*;
use crate::bgm_service::{BgmBarrierKind, BgmClockState, BgmCreditJournal, BgmCreditSpan};
use crate::native_sound::NativeSoundWork;

/// One exported session snapshot.
#[derive(Debug, Clone)]
pub struct SessionSnapshotExport {
    pub tick: u64,
    /// The saved digest, which [`PlaybackSession::install_snapshot`] reports
    /// back for the restored session.
    pub digest: String,
    /// The encoded snapshot ([`SnapshotCodec::encode`]).
    pub bytes: Vec<u8>,
}

/// What [`PlaybackSession::install_snapshot`] restored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotInstall {
    pub tick: u64,
    pub digest: String,
}

/// The launch a snapshot belongs to. A snapshot installs only on a session
/// started from the same prepared entry and build.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct SnapshotEntry {
    build: GameBuild,
    file: i32,
    script: u32,
    mode: u8,
}

impl SnapshotEntry {
    fn of(prepared: &PreparedEvent) -> Self {
        Self {
            build: prepared.identity.build,
            file: prepared.entry.file,
            script: prepared.entry.script,
            mode: prepared.entry.mode,
        }
    }
}

/// `PlaybackSession` state that carries across Runs and is not part of a
/// checkpoint. Host latches, history, diagnostics and caches are absent.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct SessionCarry {
    generation: u64,
    state: SessionState,
    accuracy_stop: Option<crate::accuracy::UnsupportedBehavior>,
    initial_config_flags: Vec<(u32, bool)>,
    initial_playtime: Option<u32>,
    /// The latest Run's digest (deferred digests resolved).
    last_digest: String,
    #[serde(default)]
    event_skip_scope: Option<(i32, u32)>,
    #[serde(default)]
    event_skip_silence: bool,
    field_pad: crate::pad::Ps2PadState,
    field_active: bool,
    /// The last ordinary Run credit; the saved cut may hold later held ones.
    bgm_last_run_credit: u64,
    /// The latest pad sample a Run boundary applied, and its tick: the next
    /// Run keeps it held.
    held_pad: Option<(crate::pad::Ps2PadState, u64)>,
    /// The spoken-audio source in effect.
    voice_source: Option<std::path::PathBuf>,
    /// Which speakers take `voice_source`.
    #[serde(default)]
    voice_plan: lycoris_formats::voice_cast::VoicePlan,
    visual_map_dependencies: Vec<u32>,
}

/// `World` fields outside [`crate::checkpoint::WorldState`] that persist
/// across Runs. A fresh session has its own start's values, so the snapshot
/// carries them.
#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct WorldCarry {
    field_active: bool,
    audio_generation: u64,
    current_character: u16,
    hero_loaded_at_entry: bool,
    map_load_completes_immediately: bool,
}

impl WorldCarry {
    fn capture(world: &World) -> Self {
        Self {
            field_active: world.field_active,
            audio_generation: world.audio_generation,
            current_character: world.policy.current_character,
            hero_loaded_at_entry: world.policy.hero_loaded_at_entry,
            map_load_completes_immediately: world.policy.map_load_completes_immediately,
        }
    }

    fn apply(self, world: &mut World) {
        world.field_active = self.field_active;
        world.audio_generation = self.audio_generation;
        world.policy.current_character = self.current_character;
        world.policy.hero_loaded_at_entry = self.hero_loaded_at_entry;
        // The loading provider's own readiness ownership still applies.
        world.policy.map_load_completes_immediately &= self.map_load_completes_immediately;
    }
}

/// The encoded whole. Only [`SnapshotCodec`] handles it outside the engine.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct SessionSnapshot {
    version: u32,
    entry: SnapshotEntry,
    tick: u64,
    /// What [`PlaybackSession::export_snapshot`] reported.
    digest: String,
    /// The seeded world and script-signal digest of the saved state, folded
    /// again from the restored state to prove the round trip.
    state_digest: String,
    checkpoint: SessionCheckpoint,
    session: SessionCarry,
    world: WorldCarry,
    #[serde(default)]
    random: Option<RandomCheckpoint>,
}

/// The session's provider while a snapshot decodes, answering disc references.
struct LentAssets(std::cell::RefCell<Box<dyn crate::world::EventAssets>>);

impl lycoris_core::snapshot::disc::DiscBytes for LentAssets {
    fn read_disc(&self, key: &lycoris_core::snapshot::disc::DiscKey) -> io::Result<Arc<[u8]>> {
        self.0.borrow_mut().read_disc(key)?.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "the state names disc data this session's provider cannot read",
            )
        })
    }
}

/// Encodes and decodes a [`SessionSnapshot`]. The serde code for the whole
/// session is instantiated where these functions are written, so the engine
/// leaves it to its caller: the game takes them from `lycoris-snapshot`, a
/// crate built for size, and keeps the engine's own code at full speed.
#[derive(Debug, Clone, Copy)]
pub struct SnapshotCodec {
    /// Normally [`crate::snapshot::encode`].
    pub encode: fn(&SessionSnapshot) -> io::Result<Vec<u8>>,
    /// Normally [`crate::snapshot::decode_session`] with the given cold
    /// native sound driver.
    pub decode: fn(&[u8], Option<Arc<dyn NativeSoundWork>>) -> io::Result<SessionSnapshot>,
}

/// The seeded world and script-signal fold, without a published picture.
fn state_digest(interpreter: &Interpreter, world: &World) -> String {
    interpreter.signal_digest(world.seeded_digest(String::new()))
}

/// A credit journal starting at `base` with the credits of `spans` after it.
/// `spans` may or may not still hold the prefix already released before
/// `base`; either way only later credits are kept. A zero base is the
/// ordinary journal from the session's first credit.
pub(super) fn journal_after(
    base: BgmClockState,
    spans: &[BgmCreditSpan],
    target_tick: u64,
) -> io::Result<BgmCreditJournal> {
    if base.accepted_serial == 0 {
        return BgmCreditJournal::from_spans(spans.to_vec(), target_tick);
    }
    let mut journal = BgmCreditJournal::starting_at(base);
    for span in spans {
        let first = if span.first_serial > base.accepted_serial {
            0
        } else {
            base.accepted_serial - span.first_serial + 1
        };
        let Ok(first) = u32::try_from(first) else {
            continue;
        };
        for index in first..span.count {
            let credit = span.credit(index)?;
            if credit.ee_tick > target_tick {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "music clock step past replay target",
                ));
            }
            journal.push(credit)?;
        }
    }
    Ok(journal)
}

impl PlaybackSession {
    /// Freeze music for a Save and encode the whole session at the
    /// current tick. The caller resumes music with
    /// [`Self::resume_bgm_after_export`], whether or not the export succeeded.
    pub fn export_snapshot(&mut self, codec: SnapshotCodec) -> io::Result<SessionSnapshotExport> {
        self.resolve_deferred_digest();
        if self.state == SessionState::Closed
            || self.transcript_replay
            || self.replay_target.is_some()
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a snapshot requires an open session between Runs",
            ));
        }
        if let Some(port) = self.bgm_service.clone() {
            self.world.bgm_work = Some(port.freeze(BgmBarrierKind::Save)?);
        }
        if self.tick().0 == 0 && self.last_digest.is_empty() {
            self.publish_initial_picture()?;
        }
        let tick = self.tick().0;
        let digest = self.bgm_current_digest();
        let snapshot = SessionSnapshot {
            version: crate::snapshot::SNAPSHOT_VERSION,
            random: Some(RandomCheckpoint::capture(&self.interpreter, &self.world)),
            entry: SnapshotEntry::of(&self.prepared),
            tick,
            digest: digest.clone(),
            state_digest: state_digest(&self.interpreter, &self.world),
            checkpoint: SessionCheckpoint::capture(
                self.generation,
                &self.interpreter,
                &self.world,
                &self.last_digest,
            ),
            session: SessionCarry {
                generation: self.generation.0,
                state: self.state,
                accuracy_stop: self.accuracy_stop.clone(),
                initial_config_flags: self.initial_config_flags.clone(),
                initial_playtime: self.initial_playtime,
                last_digest: self.last_digest.clone(),
                event_skip_scope: self.event_skip_scope,
                event_skip_silence: self.event_skip_silence,
                field_pad: self.field_pad,
                field_active: self.field_active,
                bgm_last_run_credit: self.bgm_last_run_credit,
                held_pad: self.held_pad,
                voice_source: self.voice_source.clone(),
                voice_plan: self.voice_plan.clone(),
                visual_map_dependencies: self.visual_map_dependencies.clone(),
            },
            world: WorldCarry::capture(&self.world),
        };
        let bytes = (codec.encode)(&snapshot)?;
        Ok(SessionSnapshotExport {
            tick,
            digest,
            bytes,
        })
    }

    /// On a freshly started session (tick 0, nothing run): replace its state
    /// with the snapshot. Afterwards [`Self::tick`] is the saved tick and
    /// recorded inputs (if on) follow it; providers are re-synced and map
    /// loads re-queued; the BGM service is restored at the saved cut under a
    /// new attachment ([`Self::bgm_attachment`]); [`Self::visual_map_dependencies`]
    /// covers the restored maps; no picture is published yet (see
    /// [`Self::publish_restored_picture`]). The reported digest equals the
    /// saved one. After an error the session must be discarded.
    pub fn install_snapshot(
        &mut self,
        bytes: &[u8],
        codec: SnapshotCodec,
    ) -> io::Result<SnapshotInstall> {
        self.resolve_deferred_digest();
        if self.interpreter.tick() != 0
            || self.state == SessionState::Closed
            || self.transcript_replay
            || self.replay_target.is_some()
            || !self.movie_boundaries.is_empty()
            || !self.map_readiness.is_empty()
            || self.restored_tick.is_some()
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a snapshot installs only on a freshly started session",
            ));
        }
        // A saved native sound driver is rebuilt on this session's cold one,
        // which shares the immutable profile with the live service.
        let cold_sound = self
            .world
            .bgm_work
            .as_ref()
            .and_then(|cut| cut.work.sound.clone());
        // Disc buffers the state names are read back through this session's
        // own provider, lent to the decode and returned before anything else.
        let lent = std::rc::Rc::new(LentAssets(std::cell::RefCell::new(std::mem::replace(
            &mut self.assets,
            Box::new(crate::world::NoAssets),
        ))));
        let decoded = lycoris_core::snapshot::disc::with_resolver(Some(lent.clone()), || {
            (codec.decode)(bytes, cold_sound)
        });
        self.assets = lent.0.replace(Box::new(crate::world::NoAssets));
        let snapshot = decoded?;
        self.validate_snapshot(&snapshot)?;
        let SessionSnapshot {
            tick,
            digest,
            state_digest: saved_state,
            checkpoint,
            session: carry,
            world: world_carry,
            random,
            ..
        } = snapshot;

        // Restore into copies: nothing below changes this session until the
        // restored state has proved itself.
        let mut interpreter = self.interpreter.clone();
        let mut world = self.world.clone();
        checkpoint.restore(&mut interpreter, &mut world)?;
        world_carry.apply(&mut world);
        if let Some(saved) = random
            && let Some(part) = saved.difference(&RandomCheckpoint::capture(&interpreter, &world))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("snapshot random state mismatch at tick {tick} ({part})"),
            ));
        }
        // The fresh start's reports describe a state that no longer exists.
        let _ = world.take_events();
        let _ = world.take_diagnostics();
        let restored_state = state_digest(&interpreter, &world);
        let mismatch = (restored_state != saved_state).then(|| {
            format!(
                "snapshot state digest mismatch at tick {tick}: saved {saved_state}, restored \
                 {restored_state}"
            )
        });
        if let Some(message) = &mismatch
            && self.world.policy.accuracy == crate::accuracy::AccuracyPolicy::Strict
        {
            return Err(io::Error::new(io::ErrorKind::InvalidData, message.clone()));
        }

        if let Some(port) = self.bgm_service.clone() {
            let cut = world.bgm_work.clone().ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "snapshot has no music state")
            })?;
            // Join the fresh service head, then restart it at the saved cut
            // with no journal before it, under the next physical attachment.
            port.freeze(BgmBarrierKind::Seek)?;
            let attachment = self
                .bgm_attachment
                .checked_add(1)
                .ok_or_else(|| io::Error::other("music connection counter overflow"))?;
            port.restore_snapshot(cut.clone(), attachment)?;
            self.bgm_attachment = attachment;
            port.resume(cut.cut)?;
        }

        self.interpreter = interpreter;
        self.interpreter.clear_trace();
        self.world = world;
        self.generation = SessionGeneration(carry.generation);
        self.state = carry.state;
        self.accuracy_stop = carry.accuracy_stop;
        self.replay_accuracy_stop = None;
        self.initial_config_flags = carry.initial_config_flags;
        self.initial_playtime = carry.initial_playtime;
        self.last_digest = carry.last_digest;
        self.deferred_digest = None;
        self.event_skip_scope = carry.event_skip_scope;
        self.event_skip_silence = carry.event_skip_silence;
        self.field_pad = carry.field_pad;
        self.field_active = carry.field_active;
        self.held_pad = carry.held_pad;
        // What the host attached for this session, should the snapshot's own
        // source not be on this machine.
        let host_voice = (
            self.voice_source.take(),
            std::mem::take(&mut self.voice_plan),
        );
        self.voice_source = carry.voice_source;
        self.voice_plan = carry.voice_plan;
        self.movie_boundaries.clear();
        self.map_readiness.clear();
        self.map_readiness_tip = tick;
        self.recorded_from = tick;
        self.restored_tick = Some(tick);
        self.replay_boundary_cursor = 0;
        self.discard_pending_host_inputs();
        self.prepared_reset_title = None;
        self.bgm_last_run_credit = carry.bgm_last_run_credit;
        self.bgm_replay_credits = None;
        self.bgm_run_base = None;
        self.bgm_staged_run = None;
        self.bgm_control_step = None;
        self.bgm_host_error = None;
        self.bgm_replay_delivery_error = None;
        self.history.retire();
        self.publication = PublicationCache::default();

        // Re-sync providers. The next Run's boundary (or the restored
        // picture) asks the cold provider for every resident map with
        // `wait`, because their slots are already native-ready.
        self.assets.reset_map_preparation();
        self.world.warp_preparation_owner = None;
        self.assets.set_packing_files(&self.world.packing_files);
        // The snapshot names its other-language voice source by path. A
        // state from another machine names a path that is not here: the
        // source the host attached stands in, else the loaded game's voices.
        if self.sync_primary_voice_source().is_err() {
            (self.voice_source, self.voice_plan) = host_voice;
            if self.sync_primary_voice_source().is_err() {
                self.voice_source = None;
                self.voice_plan = Default::default();
                self.sync_primary_voice_source()?;
            }
        }
        self.pending_map_loads.clear();
        self.queue_world_map_load_requests();
        self.collect_visual_map_dependencies();
        let restored_maps: Vec<u32> = carry
            .visual_map_dependencies
            .into_iter()
            .chain(self.world.resident_maps().into_iter().flatten())
            .chain(self.world.map.displayed)
            .collect();
        for map in restored_maps {
            if !self.visual_map_dependencies.contains(&map) {
                self.visual_map_dependencies.push(map);
            }
        }

        if let Some(message) = mismatch {
            // Preview: continue from the restored state and say so, as a
            // transcript replay that reaches a different digest does.
            eprintln!("lycostate: {message}; continuing from the restored state (preview)");
            self.world.note(
                Severity::Warning,
                "session.snapshot.state_mismatch",
                message,
                None,
            );
        }
        let restored = self.bgm_current_digest();
        if restored != digest {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "snapshot digest mismatch at tick {tick}: saved {digest}, restored {restored}"
                ),
            ));
        }
        Ok(SnapshotInstall {
            tick,
            digest: restored,
        })
    }

    fn validate_snapshot(&self, snapshot: &SessionSnapshot) -> io::Result<()> {
        let invalid = |message: String| io::Error::new(io::ErrorKind::InvalidData, message);
        if snapshot.version != crate::snapshot::SNAPSHOT_VERSION {
            return Err(invalid(format!(
                "unsupported snapshot version {}",
                snapshot.version
            )));
        }
        if snapshot.entry != SnapshotEntry::of(&self.prepared) {
            return Err(invalid(
                "snapshot is for another event or game build".to_owned(),
            ));
        }
        let carry = &snapshot.session;
        if snapshot.checkpoint.tick != snapshot.tick
            || carry.generation == 0
            || snapshot.checkpoint.generation.0 != carry.generation
            || carry.state == SessionState::Closed
        {
            return Err(invalid(
                "snapshot tick, generation or session state inconsistent".to_owned(),
            ));
        }
        if snapshot.checkpoint.world.bgm_work.is_some() != self.bgm_service.is_some() {
            return Err(invalid(
                "snapshot and session differ on music service".to_owned(),
            ));
        }
        if carry
            .held_pad
            .is_some_and(|(_, tick)| tick == 0 || tick > snapshot.tick)
        {
            return Err(invalid("snapshot held pad tick out of range".to_owned()));
        }
        if carry
            .initial_config_flags
            .iter()
            .any(|(index, _)| *index > crate::debug_block::LAST_EVENT_FLAG)
        {
            return Err(invalid(
                "snapshot config flag is outside the event flag range".to_owned(),
            ));
        }
        Ok(())
    }

    /// Publish the restored tick's picture without running a Run: the
    /// [`Self::publish_initial_picture`] pattern for the tick a snapshot
    /// install restored. Neither the World nor the digest changes; the
    /// report's digest is the saved one.
    pub fn publish_restored_picture(&mut self) -> io::Result<PictureReport> {
        self.resolve_deferred_digest();
        let tick = self.tick().0;
        if tick == 0 && self.restored_tick.is_none() {
            return self.publish_initial_picture();
        }
        if self.restored_tick != Some(tick) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "restored picture: session moved past restored tick",
            ));
        }
        self.history.retire();
        let world = self.world.clone();
        let result: io::Result<()> = (|| {
            // Host preparation only: already-ready resident maps settle now
            // (the provider waits for them). Their readiness admissions stay
            // for the next Run's boundary, which observes them again.
            let _ = self.service_pending_map_loads()?;
            self.world.bind_field_landscape(self.assets.as_mut())?;
            self.world
                .refresh_camp_presentations(Some(&self.interpreter.flags))?;
            self.world
                .restore_background_globals(self.assets.as_mut())?;
            self.world
                .validate_background_environment(self.assets.as_mut())?;
            let report = RunReport {
                tick,
                active: self.interpreter.active_slots(),
                ..RunReport::default()
            };
            let sync = self.world.frame_sync();
            let snapshot = self.publish(sync, &report, None)?;
            self.history.append(snapshot).map_err(|error| {
                io::Error::other(format!("restored picture publication refused: {error:?}"))
            })?;
            Ok(())
        })();
        // Publication reads the restored World but must not change it: the
        // next Run starts from exactly the saved state.
        self.world = world;
        self.pending_map_loads.clear();
        self.queue_world_map_load_requests();
        result?;
        Ok(PictureReport {
            target: Tick(tick),
            digest: self.bgm_current_digest(),
            generation: self.generation,
        })
    }

    /// The saved state owns configuration, as a transcript's recorded
    /// boundaries did: launch-time host latches of the fresh session are
    /// dropped. The wide-display preference is kept and, like a transcript
    /// load's, applies at the next Run boundary.
    fn discard_pending_host_inputs(&mut self) {
        self.pending_event_skip = None;
        self.pending_movie_feedback = None;
        self.pending_movie_input = MovieInput::default();
        self.pending_pad_state = None;
        self.pending_dissolve_capture = None;
        self.pending_battle_capture = None;
        self.pending_dialogue_mode = None;
        self.pending_primary_voice_source = None;
        self.pending_speaker_angles = None;
        self.pending_sound_output = None;
        self.pending_battle_camera_homing = None;
        self.pending_settings_completion = None;
        self.settings_input_release = false;
        self.pending_window_inputs.clear();
        self.pending_save_load_events.clear();
        self.pending_normal_save = false;
        self.normal_save_result = None;
        self.pending_native_save = None;
        self.native_save_result = None;
        self.pending_title_after_reset = None;
        self.pending_title_sound_observation = None;
    }
}
