use crate::message::{
    AttachMode, FontMetrics, MessageAsset, MessageDiagnostic, MessageEvent, MessagePacket,
    MessageSnapshot, NameSource, PadInput, SpeakerEntry, TalkConfig, TalkRmfRequest, TalkRuntime,
    layout::{FixedPitch, SpacingTable},
    packet::MAX_SPEAKERS,
    talk::{NoVoiceSink, VoiceSink},
};
use std::{io, sync::Arc};

/// Tokens one packet may carry before the walk refuses it. A shipped event-500
/// packet is a few hundred; the bound exists so a corrupt stream cannot make
/// the runtime allocate without limit.
pub const MAX_PACKET_TOKENS: usize = 16_384;

/// The Run's talk trigger. The talk copies the new-press word and tests confirm
/// on that copy (also for its wait-time callback), so a direction or shoulder
/// edge of the same Run does not take the press away. `run_input` stays for
/// the queued and policy Confirm, which carry no pad word.
#[must_use]
pub fn session_trigger(run_input: Option<crate::message::WindowInput>, pressed: u16) -> bool {
    pressed & crate::pad::confirm_button() != 0
        || run_input == Some(crate::message::WindowInput::Confirm)
}

/// Counters a report prints beside the message results.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct MessageStats {
    pub windows_opened: u64,

    pub packets_unresolved: u64,

    pub pages_shown: u64,
    /// Runs whose message phase stepped a live window.
    pub ticks_stepped: u64,
    /// Typed events drained to other subsystems.
    pub events_raised: u64,

    pub sounds_requested: u64,

    pub face_requests: u64,
    /// Message-family requests applied and reported.
    pub requests_applied: u64,
    pub requests_reported: u64,
}

/// The camera-side inputs as the RMF start found them, held until this Run's
/// camera supplies its look.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PendingCameraSide {
    /// The camera world matrix translation.
    pub eye: [f32; 3],
    /// Each speaker's world position, in the packet's speaker order.
    pub speakers: Vec<Option<[f32; 3]>>,
}

#[serde_with::serde_as]
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TalkState {
    pub runtime: TalkRuntime,
    #[serde_as(as = "Option<crate::snapshot::SharedBytes>")]
    pub packet_bytes: Option<Arc<[u8]>>,
    /// The selected packet's same-RMF name packets and local glyph tiles.
    /// Every owned byte is behind an `Arc`, so world checkpoints retain one
    /// attachment rather than copying it per tick.
    pub message_asset: Option<MessageAsset>,
    pub packet_index: u16,

    pub stream_packet_index: u16,
    /// Where a taken Jump left the text reader inside `packet_bytes` when no
    /// record of the packet's own walk starts there (a jump may target any
    /// address); the records are then walked from this byte.
    pub jump_stream: Option<usize>,
    pub attach_mode: AttachMode,
    /// Script number that supplied a live slot-2 RMF attachment.
    pub origin_script: Option<u32>,
    /// The packet's own speaker table (`packet+0x08`), so a drained
    /// `MessageEvent`'s 1-based speaker index resolves to a character without
    /// re-walking the stream.
    pub speakers: Vec<SpeakerEntry>,
    #[serde(default)]
    pub(crate) participants: Vec<crate::actors::ActorId>,
    /// A talk start's camera side, completed by the same Run's camera phase.
    pub pending_camera_side: Option<PendingCameraSide>,

    pub pad: PadInput,
    pub stats: MessageStats,
    /// The last published snapshot, which is also what trigger type 4 reads.
    pub snapshot: MessageSnapshot,
    /// Events drained this Run, for the session's own routing.
    pub events: Vec<MessageEvent>,
    /// Diagnostics the runtime raised, drained per Run.
    pub diagnostics: Vec<MessageDiagnostic>,

    pub metrics: Option<FontMetrics>,
}

impl Default for TalkState {
    fn default() -> Self {
        let runtime = TalkRuntime::new(TalkConfig::default());
        let snapshot = runtime.snapshot(0);
        Self {
            runtime,
            packet_bytes: None,
            message_asset: None,
            packet_index: 0,
            stream_packet_index: 0,
            jump_stream: None,
            attach_mode: AttachMode::None,
            origin_script: None,
            speakers: Vec::new(),
            participants: Vec::new(),
            pending_camera_side: None,
            pad: PadInput::none(),
            stats: MessageStats::default(),
            snapshot,
            events: Vec::new(),
            diagnostics: Vec::new(),
            metrics: None,
        }
    }
}

impl TalkState {
    pub fn attach_font(&mut self, assets: &mut dyn crate::world::EventAssets) -> Option<String> {
        if self.metrics.is_some() {
            return None;
        }
        let answer = assets.glyph_metrics().unwrap_or_else(|error| {
            FontMetrics::Unavailable(format!(
                "the provider could not read the basic font (disc file 26): {error}"
            ))
        });
        let reason = answer.reason().map(str::to_owned);
        self.metrics = Some(answer);
        reason
    }

    /// The metrics this state lays pages with, or `None` while the provider
    /// has not been asked or answered no font.
    #[must_use]
    pub fn font(&self) -> Option<&lycoris_formats::font::Font> {
        self.metrics.as_ref().and_then(FontMetrics::font)
    }

    pub fn start_asset(
        &mut self,
        request: &TalkRmfRequest,
        asset: MessageAsset,
        tick: u64,
        current_character: u16,
    ) -> io::Result<bool> {
        if self.runtime.window_open() {
            return Ok(false);
        }
        let bytes = Arc::clone(&asset.packet);
        let packet = MessagePacket::parse(
            usize::from(request.packet),
            &bytes,
            self.runtime.config.initial_style,
            MAX_PACKET_TOKENS,
        )?;
        self.diagnostics.extend(packet.diagnostics.iter().cloned());
        if packet.speaker_word & 0xFF >= MAX_SPEAKERS {
            // The RMF start answers 0 here, before its speaker loop: no
            // speaker is initialised and no window opens.
            return Ok(false);
        }
        self.runtime.config.file_slot = request.attach_mode.file_slot();
        // The RMF start's default is the script's own character even when
        // command 0x89 attached an explicit character.
        self.runtime.config.default_character = request.speaker_default;
        self.runtime.config.raise_obi = request.raise_obi;

        self.runtime.config.suppress_obi = !request.argument5;
        self.attach_mode = request.attach_mode;
        self.packet_index = request.packet;
        self.stream_packet_index = request.packet;
        self.jump_stream = None;
        self.participants.clear();
        self.speakers.clear();
        self.speakers.extend(packet.speakers.iter().copied());

        for speaker in &mut self.speakers {
            if speaker.character == 0 {
                *speaker = request.speaker_default;
            } else if speaker.character == 0x26AC {
                speaker.character = current_character;
            }
        }
        let opened = self.runtime.start(&packet);
        self.packet_bytes = opened.then(|| Arc::clone(&bytes));
        self.message_asset = opened.then_some(asset);

        for entry in &self.speakers {
            self.events
                .push(MessageEvent::RmfSpeakerInitialised { entry: *entry });
        }
        if opened {
            self.stats.windows_opened = self.stats.windows_opened.saturating_add(1);
        }
        self.drain(tick);
        self.resolve_snapshot_speaker();
        self.validate_name_window(tick);
        Ok(opened)
    }

    /// Backward-compatible single-packet start for providers and focused
    /// runtimes that have no same-RMF name resources.
    pub fn start(
        &mut self,
        request: &TalkRmfRequest,
        bytes: Arc<[u8]>,
        tick: u64,
        current_character: u16,
    ) -> io::Result<bool> {
        self.start_asset(
            request,
            MessageAsset::packet_only(bytes),
            tick,
            current_character,
        )
    }

    /// One message phase against the world's shared Knuth stream. The
    /// balloon copies it for the duration of this phase, then returns every
    /// jitter draw before any later world consumer can use the generator.
    pub fn step_with_random(
        &mut self,
        sync: f32,
        tick: u64,
        auto_advance: bool,
        session_confirm: bool,
        voice: &mut dyn VoiceSink,
        random: &mut crate::rng::EngineRandom,
    ) -> io::Result<()> {
        self.runtime.balloon.set_random_state(random);
        let result = self.step_with(sync, tick, auto_advance, session_confirm, voice);
        self.runtime.balloon.copy_random_state_to(random);
        result
    }

    /// One Run's message phase with no audio owner and no session button.
    pub fn step(&mut self, sync: f32, tick: u64, auto_advance: bool) -> io::Result<()> {
        self.step_with(sync, tick, auto_advance, false, &mut NoVoiceSink)
    }

    pub fn step_with(
        &mut self,
        sync: f32,
        tick: u64,
        auto_advance: bool,
        session_confirm: bool,
        voice: &mut dyn VoiceSink,
    ) -> io::Result<()> {
        if self.process_with(sync, tick, auto_advance, session_confirm, voice) {
            self.put_text_with(tick, voice)?;
        }
        Ok(())
    }

    /// [`Self::process_with`] against the world's shared Knuth stream.
    pub fn process_with_random(
        &mut self,
        sync: f32,
        tick: u64,
        auto_advance: bool,
        session_confirm: bool,
        voice: &mut dyn VoiceSink,
        random: &mut crate::rng::EngineRandom,
    ) -> bool {
        self.runtime.balloon.set_random_state(random);
        let put_text = self.process_with(sync, tick, auto_advance, session_confirm, voice);
        self.runtime.balloon.copy_random_state_to(random);
        put_text
    }

    /// [`Self::put_text_with`] against the world's shared Knuth stream.
    pub fn put_text_with_random(
        &mut self,
        tick: u64,
        voice: &mut dyn VoiceSink,
        random: &mut crate::rng::EngineRandom,
    ) -> io::Result<()> {
        self.runtime.balloon.set_random_state(random);
        let result = self.put_text_with(tick, voice);
        self.runtime.balloon.copy_random_state_to(random);
        result
    }

    /// The Run's talk process step (after the window list and before the
    /// bust-ups). Clears the Run's events and diagnostics. Answers
    /// whether [`Self::put_text_with`] runs this Run; when it does not, the
    /// Run's work (an exit included) is already drained and published.
    pub fn process_with(
        &mut self,
        sync: f32,
        tick: u64,
        auto_advance: bool,
        session_confirm: bool,
        voice: &mut dyn VoiceSink,
    ) -> bool {
        self.events.clear();
        self.diagnostics.clear();
        if self.packet_bytes.is_none() {
            self.snapshot = self.runtime.snapshot(tick);
            self.resolve_snapshot_speaker();
            return false;
        }
        if !self.runtime.window_open() {
            self.packet_bytes = None;
            self.snapshot = self.runtime.snapshot(tick);
            self.resolve_snapshot_speaker();
            return false;
        }
        self.runtime.config.sync = sync;
        self.pad = if session_confirm || (auto_advance && self.runtime.waits_forever()) {
            PadInput::press()
        } else {
            PadInput::none()
        };
        if self.runtime.process(self.pad, voice) {
            // The Process half's own events (the lip request) go out now;
            // the publication is rebuilt by the put-text half.
            self.drain_events();
            self.snapshot = self.runtime.snapshot(tick);
            self.resolve_snapshot_speaker();
            return true;
        }
        self.finish_step(tick);
        false
    }

    /// The Run's text output for the talk's slot (after the bust-ups' step),
    /// with the pad [`Self::process_with`] latched.
    pub fn put_text_with(&mut self, tick: u64, voice: &mut dyn VoiceSink) -> io::Result<()> {
        let Some(bytes) = self.packet_bytes.clone() else {
            return Ok(());
        };
        let packet = MessagePacket::parse_stream(
            usize::from(self.stream_packet_index),
            &bytes,
            self.runtime.config.initial_style,
            MAX_PACKET_TOKENS,
            self.jump_stream,
        )?;

        let font = match self.metrics.as_ref() {
            Some(FontMetrics::Attached(font)) => Some(Arc::clone(font)),
            Some(FontMetrics::Unavailable(_)) | None => None,
        };
        match font.as_deref() {
            Some(font) => {
                self.runtime
                    .put_text_step(&packet, &SpacingTable::new(font), self.pad, voice)?;
            }
            None => {
                self.runtime
                    .put_text_step(&packet, &FixedPitch, self.pad, voice)?;
            }
        }
        self.end_put_text(tick);
        Ok(())
    }

    /// [`Self::continue_put_text_with`] against the world's shared Knuth
    /// stream.
    pub fn continue_put_text_with_random(
        &mut self,
        tick: u64,
        voice: &mut dyn VoiceSink,
        random: &mut crate::rng::EngineRandom,
    ) -> io::Result<()> {
        self.runtime.balloon.set_random_state(random);
        let result = self.continue_put_text_with(tick, voice);
        self.runtime.balloon.copy_random_state_to(random);
        result
    }

    /// The rest of a put-text call a bust-up Create callback stopped
    /// ([`TalkRuntime::continue_put_text`]), once the world has made the
    /// clone.
    pub fn continue_put_text_with(
        &mut self,
        tick: u64,
        voice: &mut dyn VoiceSink,
    ) -> io::Result<()> {
        let Some(bytes) = self.packet_bytes.clone() else {
            return Ok(());
        };
        let packet = MessagePacket::parse_stream(
            usize::from(self.stream_packet_index),
            &bytes,
            self.runtime.config.initial_style,
            MAX_PACKET_TOKENS,
            self.jump_stream,
        )?;
        let font = match self.metrics.as_ref() {
            Some(FontMetrics::Attached(font)) => Some(Arc::clone(font)),
            Some(FontMetrics::Unavailable(_)) | None => None,
        };
        match font.as_deref() {
            Some(font) => {
                self.runtime
                    .continue_put_text(&packet, &SpacingTable::new(font), voice)?;
            }
            None => {
                self.runtime
                    .continue_put_text(&packet, &FixedPitch, voice)?;
            }
        }
        self.end_put_text(tick);
        Ok(())
    }

    /// The end of one put-text call: a Create callback that stopped it hands
    /// its events over (the snapshot rebuilt for the world's routing), and
    /// the Run's talk work finishes only once the walk has really stopped.
    fn end_put_text(&mut self, tick: u64) {
        if self.runtime.clone_yielded() {
            self.drain_events();
            self.snapshot = self.runtime.snapshot(tick);
            self.resolve_snapshot_speaker();
        } else {
            self.finish_step(tick);
        }
    }

    /// The end of a Run's talk work: drained, published, and the packet
    /// dropped once the talk has closed.
    fn finish_step(&mut self, tick: u64) {
        self.stats.ticks_stepped = self.stats.ticks_stepped.saturating_add(1);
        self.drain(tick);
        self.resolve_snapshot_speaker();
        self.validate_name_window(tick);
        if !self.runtime.window_open() {
            self.packet_bytes = None;
            self.message_asset = None;
        }
    }

    /// Select the RMF packet and token pointed to by a taken Jump before
    /// the world resolves its Proper records for this same Run.
    pub fn retarget_jump(&mut self, target: u32) -> io::Result<()> {
        let asset = self.message_asset.as_ref().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "WG05: Jump has no attached RMF")
        })?;
        let resource = asset.resource_bytes.as_deref().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "WG05: Jump has no RMF resource bytes",
            )
        })?;
        let base = lycoris_formats::rmf::find_magic(resource).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "WG05: attached RMF has no RMF1 header",
            )
        })?;
        let payload = &resource[base..];
        let table_base = asset
            .table_base
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "WG05: attached RMF has no table layout",
                )
            })?
            .offset();
        let read32 = |offset: usize| -> io::Result<u32> {
            let bytes: [u8; 4] = payload
                .get(offset..offset + 4)
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, "WG05: truncated RMF table")
                })?
                .try_into()
                .unwrap();
            Ok(u32::from_le_bytes(bytes))
        };
        let count = usize::try_from(read32(0x10)?).map_err(io::Error::other)?;
        if count > 65_536
            || table_base
                .checked_add(count.saturating_mul(4))
                .is_none_or(|end| end > payload.len())
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "WG05: invalid RMF packet count",
            ));
        }
        let target = usize::try_from(target).map_err(io::Error::other)?;
        let mut selected: Option<(usize, usize)> = None;
        let mut end = payload.len();
        for index in 0..count {
            let offset =
                usize::try_from(read32(table_base + index * 4)?).map_err(io::Error::other)?;
            if offset == u32::MAX as usize || offset > payload.len() {
                continue;
            }
            if offset <= target && selected.is_none_or(|(_, before)| offset > before) {
                selected = Some((index, offset));
            }
            if offset > target {
                end = end.min(offset);
            }
        }
        let (index, start) = selected.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "WG05: Jump target is before all packets",
            )
        })?;
        let raw = payload.get(start..end).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "WG05: Jump target packet is truncated",
            )
        })?;
        let original = MessagePacket::parse(
            usize::from(self.packet_index),
            &asset.packet,
            self.runtime.config.initial_style,
            MAX_PACKET_TOKENS,
        )?;
        let destination = MessagePacket::parse(
            index,
            raw,
            self.runtime.config.initial_style,
            MAX_PACKET_TOKENS,
        )?;
        // A speaker-table mismatch is no error: the jump answers 0xFF without
        // moving the stream cursor, so the text steps past the record exactly
        // as on the false branch.
        if original.speakers != destination.speakers {
            return Ok(());
        }
        let relative = target - start;
        // The jump stores the target address itself as the stream cursor, and
        // the reader decodes records from that byte. A target inside a
        // record (or between the header's records) walks a stream of its
        // own from there.
        let (cursor, jump_stream) = match destination
            .tokens
            .iter()
            .position(|token| token.offset == relative)
        {
            Some(cursor) => (cursor, None),
            None => (0, Some(relative)),
        };
        self.stream_packet_index = u16::try_from(index).map_err(io::Error::other)?;
        self.packet_bytes = Some(Arc::from(raw));
        self.jump_stream = jump_stream;
        self.runtime.set_jump_cursor(cursor);
        Ok(())
    }

    pub fn resume_jump(
        &mut self,
        target: Option<u32>,
        tick: u64,
        voice: &mut dyn VoiceSink,
    ) -> io::Result<()> {
        self.events.clear();
        self.diagnostics.clear();
        if let Some(target) = target {
            self.retarget_jump(target)?;
        }
        let bytes = self.packet_bytes.clone().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "WG05: Jump lost the active packet",
            )
        })?;
        let packet = MessagePacket::parse_stream(
            usize::from(self.stream_packet_index),
            &bytes,
            self.runtime.config.initial_style,
            MAX_PACKET_TOKENS,
            self.jump_stream,
        )?;
        let font = match self.metrics.as_ref() {
            Some(FontMetrics::Attached(font)) => Some(Arc::clone(font)),
            Some(FontMetrics::Unavailable(_)) | None => None,
        };
        match font.as_deref() {
            Some(font) => {
                self.runtime
                    .resume_after_jump(&packet, &SpacingTable::new(font), voice)?
            }
            None => self
                .runtime
                .resume_after_jump(&packet, &FixedPitch, voice)?,
        }
        if self.runtime.clone_yielded() {
            self.end_put_text(tick);
            return Ok(());
        }
        self.drain(tick);
        self.resolve_snapshot_speaker();
        self.validate_name_window(tick);
        if !self.runtime.window_open() {
            self.packet_bytes = None;
            self.message_asset = None;
        }
        Ok(())
    }

    /// The file slot of the running message, -1 for none (read by the map
    /// display's name and by the data attach).
    #[must_use]
    pub fn file_slot(&self) -> i8 {
        if !self.runtime.window_open() {
            return -1;
        }
        self.runtime.snapshot(0).file_slot
    }

    pub fn release_resource(&mut self, tick: u64, voice: &mut dyn VoiceSink) {
        self.participants.clear();
        self.runtime.rmf_exit(voice);
        self.packet_bytes = None;
        self.message_asset = None;
        self.origin_script = None;
        self.drain(tick);
    }

    fn drain(&mut self, tick: u64) {
        self.drain_events();
        self.diagnostics
            .extend(self.runtime.diagnostics().iter().cloned());
        self.snapshot = self.runtime.snapshot(tick);
    }

    fn drain_events(&mut self) {
        let before = self.events.len();
        self.runtime.take_events(&mut self.events);
        for event in self.events.get(before..).unwrap_or_default() {
            self.stats.events_raised = self.stats.events_raised.saturating_add(1);
            match event {
                MessageEvent::PageStarted { .. } => {
                    self.stats.pages_shown = self.stats.pages_shown.saturating_add(1);
                }
                MessageEvent::PlaySound { .. } => {
                    self.stats.sounds_requested = self.stats.sounds_requested.saturating_add(1);
                }
                MessageEvent::Face { .. }
                | MessageEvent::Speak { .. }
                | MessageEvent::SpeakingCycle { .. }
                | MessageEvent::EyeNumber { .. }
                | MessageEvent::EyeMove { .. }
                | MessageEvent::Emotion { .. } => {
                    self.stats.face_requests = self.stats.face_requests.saturating_add(1);
                }
                _ => {}
            }
        }
    }

    fn resolve_snapshot_speaker(&mut self) {
        let Some((index, _)) = self.snapshot.speaker else {
            return;
        };
        if let Some(entry) = self.speakers.get(index).copied() {
            self.snapshot.speaker = Some((index, entry));
        }
    }

    fn validate_name_window(&mut self, tick: u64) {
        let Some(window) = self.snapshot.name_window else {
            return;
        };
        if window.source() != NameSource::RmfPacket {
            return;
        }
        let resolved = self
            .message_asset
            .as_ref()
            .and_then(|asset| asset.simple_packet(window.message));
        if resolved.is_some() {
            return;
        }
        self.runtime.clear_name_window();
        self.snapshot = self.runtime.snapshot(tick);
        self.resolve_snapshot_speaker();
        self.diagnostics
            .push(MessageDiagnostic::NamePacketUnresolved {
                code: "message.name.packet_unresolved",
                packet: window.message,
            });
    }

    /// The same-RMF packet selected by the live name request.
    #[must_use]
    pub fn name_packet(&self) -> Option<Arc<[u8]>> {
        let window = self.snapshot.name_window?;
        if window.source() != NameSource::RmfPacket {
            return None;
        }
        self.message_asset
            .as_ref()?
            .simple_packet(window.message)
            .cloned()
    }

    /// The RMF-local tile block installed for the live attachment.
    #[must_use]
    pub fn local_name_tiles(&self) -> Option<Arc<lycoris_formats::font::TilePage>> {
        self.message_asset
            .as_ref()
            .and_then(|asset| asset.local_tiles.clone())
    }

    #[must_use]
    pub fn blocking(&self, flags: u16) -> bool {
        self.snapshot.blocking(flags)
    }

    /// The heap this state retains, on top of `size_of::<Self>()`.
    #[must_use]
    pub fn retained_bytes(&self) -> usize {
        self.runtime.retained_proper_bytes()
            + self.packet_bytes.as_ref().map_or(0, |bytes| bytes.len())
            + self.message_asset.as_ref().map_or(0, |asset| {
                asset
                    .simple_packets
                    .values()
                    .map(|bytes| bytes.len())
                    .sum::<usize>()
                    + asset.resource_bytes.as_ref().map_or(0, |bytes| bytes.len())
                    + asset.local_tiles.as_ref().map_or(0, |tiles| {
                        tiles.tile_count() * lycoris_formats::font::TILE_BYTES
                            + tiles.trailing().len()
                    })
            })
            + self.events.capacity() * std::mem::size_of::<MessageEvent>()
            + self.snapshot.portraits.capacity()
                * std::mem::size_of::<crate::message::PortraitState>()
            + self.speakers.capacity() * std::mem::size_of::<SpeakerEntry>()
    }
}

#[must_use]
pub fn slot_speaker(defaults: (u16, u16)) -> SpeakerEntry {
    SpeakerEntry {
        character: defaults.0,
        variant: defaults.1,
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/talk/tests.rs"]
mod tests;
