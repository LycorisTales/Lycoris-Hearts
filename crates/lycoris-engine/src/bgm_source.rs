//! Source-qualified, portable ownership of the sole SAC work chain.
use crate::{
    bgm_control::{
        BgmReceipt, BgmReceiptKind, BgmSourceCommand, QualifiedBgmInit, StampedBgmSourceCommand,
        stream_header_gain,
    },
    bgm_service::BgmClockCredit,
};
use lycoris_core::{GameBuild, digest::Digest};
use lycoris_formats::sac::work;
use rapidhash::v3::{RapidSecrets, RapidStreamHasherV3};
use std::{io, sync::Arc};

/// IOP wakes a disc Play or Pop waits for its first input read before the
/// producer can run.
pub const NATIVE_SAC_DISC_READ_WAKES: u16 = 14;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BgmToken {
    pub reset_id: u64,
    pub source_incarnation: u64,
    pub slot_incarnation: u64,
    pub request_serial: u64,
}
impl BgmToken {
    pub fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        for value in [
            self.reset_id,
            self.source_incarnation,
            self.slot_incarnation,
            self.request_serial,
        ] {
            fold64(value, word);
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BgmBoundaryKind {
    #[default]
    Sound,
    Command,
    Service,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BgmBoundary {
    pub ee_tick: u64,
    pub iop_frame: u64,
    pub service_serial: u64,
    pub kind: BgmBoundaryKind,
}
impl BgmBoundary {
    pub fn with_ee_tick(mut self, tick: u64) -> Self {
        self.ee_tick = tick;
        self
    }
    pub fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        for value in [self.ee_tick, self.iop_frame, self.service_serial] {
            fold64(value, word);
        }
        word(self.kind as u32);
    }
}

/// Catalog proof includes the actual selected catalog entry, independently of
/// the SAC body. A numeric music/disk mapping is never sufficient admission.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BgmCatalogEntryIdentity {
    pub build: GameBuild,
    pub table_address: u32,
    pub table_bytes: u32,
    pub ordinal: u32,
    pub kind: u8,
    pub disk: u32,
    pub start_offset: u32,
}
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct BgmSourceDescriptor {
    pub music: u32,
    pub build: GameBuild,
    pub catalog: BgmCatalogEntryIdentity,
    pub disk: u32,
    pub offset: u64,
    pub bytes: u64,
    pub identity: work::SourceIdentity,
    /// Read/revalidation metadata, excluded from portable equality/digest.
    pub source_revision: Option<String>,
}
impl PartialEq for BgmSourceDescriptor {
    fn eq(&self, other: &Self) -> bool {
        self.music == other.music
            && self.build == other.build
            && self.catalog == other.catalog
            && self.disk == other.disk
            && self.offset == other.offset
            && self.bytes == other.bytes
            && self.identity == other.identity
    }
}
impl Eq for BgmSourceDescriptor {}
impl BgmSourceDescriptor {
    pub fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        word(self.music);
        word(build_tag(self.build));
        word(self.catalog.table_address);
        word(self.catalog.table_bytes);
        word(self.catalog.ordinal);
        word(self.catalog.kind as u32);
        word(self.catalog.disk);
        word(self.catalog.start_offset);
        word(self.disk);
        fold64(self.offset, word);
        fold64(self.bytes, word);
        let mut sha = Digest::new();
        self.identity.fold_digest(&mut sha);
        fold_hash(sha.finish(), word);
    }
    pub fn validate(&self) -> io::Result<()> {
        if !matches!(self.build, GameBuild::Usa | GameBuild::Japan)
            || self.catalog.build != self.build
            || self.catalog.kind != 0
            || self.music == 0
            || self.music > 134
            || self.catalog.ordinal.checked_add(1) != Some(self.music)
            || self.catalog.disk != self.disk
            || self.catalog.start_offset != 0
            || self.offset != 0
            || self.bytes != u64::from(self.identity.bytes)
            || self.catalog.table_bytes != 134 * 4
            || self.catalog.table_address != 0x146740
        {
            return Err(invalid(
                "BGM descriptor is outside the supported kind-0 zero-offset table",
            ));
        }
        // The built-in table is the contiguous kind-0 table of disks 42..175.
        if self.disk != self.music + 41 {
            return Err(invalid(
                "BGM descriptor selected catalog row identity mismatch",
            ));
        }
        Ok(())
    }
}
#[serde_with::serde_as]
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct BgmPreparedAdmission {
    #[serde_as(as = "crate::snapshot::Shared")]
    pub descriptor: Arc<BgmSourceDescriptor>,
    #[serde_as(as = "SharedPreparedSource")]
    pub work: Arc<work::PreparedSource>,
}

/// `Arc<work::PreparedSource>` written once per allocation as its SAC body.
/// Loading prepares that body again on the built-in tables, the only ones a
/// saved decoder ever ran on; its identity is derived from the bytes, so
/// [`BgmPreparedAdmission::validate`] still proves the descriptor match.
pub struct SharedPreparedSource;

impl serde_with::SerializeAs<Arc<work::PreparedSource>> for SharedPreparedSource {
    fn serialize_as<S: serde::Serializer>(
        source: &Arc<work::PreparedSource>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        use lycoris_core::snapshot::{BytesRef, address, serialize_shared, write_id};
        let (id, first) = write_id(address(source));
        serialize_shared(serializer, id, first.then_some(&BytesRef(source.input())))
    }
}

impl<'de> serde_with::DeserializeAs<'de, Arc<work::PreparedSource>> for SharedPreparedSource {
    fn deserialize_as<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Arc<work::PreparedSource>, D::Error> {
        use lycoris_core::snapshot::{ByteBuf, deserialize_shared, recall, remember};
        use serde::de::Error;
        let (id, value): (u32, Option<ByteBuf>) = deserialize_shared(deserializer)?;
        let Some(ByteBuf(bytes)) = value else {
            return recall(id);
        };
        let tables = work::QualifiedTables::builtin().map_err(D::Error::custom)?;
        let source =
            work::PreparedSource::prepare(Arc::from(bytes), &tables).map_err(D::Error::custom)?;
        let source = Arc::new(source);
        remember(id, &source);
        Ok(source)
    }
}
impl BgmPreparedAdmission {
    pub fn validate(&self) -> io::Result<()> {
        self.descriptor.validate()?;
        if self.descriptor.identity != self.work.identity {
            return Err(invalid("BGM descriptor/prepared work identity mismatch"));
        }
        Ok(())
    }
}

pub type BgmPcmOrigin = work::PcmOrigin;
#[serde_with::serde_as]
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BgmOutputSpan {
    pub token: BgmToken,
    pub source_identity: work::SourceIdentity,
    pub ee_tick: u64,
    pub iop_frame: u64,
    pub service_serial: u64,
    /// Session-global logical serial, including driver Reset/Stop/Play/Pop.
    pub span_serial: u64,
    pub source_rate: u32,
    pub ring_before: u32,
    pub ring_after: u32,
    pub source_frame_start: u64,
    #[serde_as(as = "crate::snapshot::Shared")]
    pub pcm: Arc<[[i16; 2]]>,
    pub provenance: Vec<BgmPcmOrigin>,
}
impl BgmOutputSpan {
    pub fn validate(&self) -> io::Result<()> {
        if self.source_rate != 48000
            || self.pcm.is_empty()
            || self.pcm.len() > 1024
            || self.ring_before as usize >= work::RING_BYTES
            || self.ring_after as usize >= work::RING_BYTES
            || self.ring_before % 4 != 0
            || self.ring_after % 4 != 0
            || (self.ring_before as usize + self.pcm.len() * 4) % work::RING_BYTES
                != self.ring_after as usize
            || self.provenance.len() > 4
        {
            return Err(invalid(
                "BGM output span PCM/ring/rate/provenance validation failed",
            ));
        }
        let mut end = 0;
        for origin in &self.provenance {
            if origin.start as usize != end || origin.frames == 0 {
                return Err(invalid("BGM output provenance gap/overlap"));
            }
            end += origin.frames as usize;
        }
        if end != self.pcm.len() {
            return Err(invalid("BGM output provenance does not cover PCM"));
        }
        Ok(())
    }
    pub fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        self.token.fold_digest(word);
        let mut sha = Digest::new();
        self.source_identity.fold_digest(&mut sha);
        fold_hash(sha.finish(), word);
        for value in [
            self.ee_tick,
            self.iop_frame,
            self.service_serial,
            self.span_serial,
            self.source_frame_start,
        ] {
            fold64(value, word);
        }
        word(self.source_rate);
        word(self.ring_before);
        word(self.ring_after);
        word(self.pcm.len() as u32);
        fold_pcm(&self.pcm, word);
        word(self.provenance.len() as u32);
        for origin in &self.provenance {
            word(origin.start as u32);
            word(origin.frames as u32);
            word(origin.origin.is_some() as u32);
            if let Some(frame) = &origin.origin {
                let mut sha = Digest::new();
                frame.identity.fold_digest(&mut sha);
                fold_hash(sha.finish(), word);
                fold64(frame.serial, word);
                word(frame.sequence as u32);
                fold64(frame.loop_cycle, word);
                word(frame.marker as u32);
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BgmWorkBudget {
    pub max_operations: u32,
    pub max_receipts: u32,
    pub max_output_bytes: usize,
}
impl Default for BgmWorkBudget {
    fn default() -> Self {
        Self {
            max_operations: 192,
            max_receipts: 192,
            max_output_bytes: 64 * 1024,
        }
    }
}

// The implementation below is the single mutable driver, never one ring per
// catalog entry. Service/ledger/credit and publication ownership live above it.
#[serde_with::serde_as]
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct BgmWorkState {
    pub profile: QualifiedBgmInit,
    pub last_boundary: BgmBoundary,
    pub next_span_serial: u64,
    pub next_receipt_serial: u64,
    pub last_credit_serial: u64,
    pub last_command_serial: u64,
    pub current: Option<BgmSourceOwner>,
    pub retained: Option<BgmRetainedProducer>,
    pub controls: BgmIopControls,
    /// Saved through the driver's own snapshot and rebuilt on the loading
    /// session's cold driver (see [`crate::snapshot::SharedSound`]).
    #[serde_as(as = "Option<crate::snapshot::SharedSound>")]
    pub sound: Option<Arc<dyn crate::native_sound::NativeSoundWork>>,
}
#[serde_with::serde_as]
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct BgmSourceOwner {
    #[serde_as(as = "crate::snapshot::Shared")]
    pub descriptor: Arc<BgmSourceDescriptor>,
    pub token: BgmToken,
    pub checkpoint: work::Checkpoint,
    pub handle: i32,
    pub stop_pending: bool,
    pub retiring_stage: u8,
    pub fault: Option<String>,
    /// Active wakes left before the disc read fills the input; the producer
    /// takes no input and prepares nothing until it reaches zero.
    pub input_read_wakes: u16,
}
#[serde_with::serde_as]
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct BgmRetainedProducer {
    #[serde_as(as = "crate::snapshot::Shared")]
    pub descriptor: Arc<BgmSourceDescriptor>,
    pub token: BgmToken,
    pub producer: work::ProducerCheckpoint,
}
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct BgmIopControls {
    pub register: i32,
    pub ramp: crate::native_audio_ramp::LevelRamp,
    pub played_counter: u32,
    pub iop_frame: u64,
}
/// Portable noncryptographic identity of every canonical BGM work word.
/// This is a runtime/replay fingerprint, never a source or save-file checksum.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BgmRuntimeFingerprint(pub u64);

const BGM_RUNTIME_FINGERPRINT_DOMAIN: &[u8] = b"lycoris-bgm-work-runtime-v1\0";
static BGM_RUNTIME_FINGERPRINT_SECRETS: RapidSecrets = RapidSecrets::seed(0);

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct BgmSourceStep {
    pub before_fingerprint: BgmRuntimeFingerprint,
    pub credit_serial: u64,
    pub next: BgmWorkState,
    pub receipts: Vec<BgmReceipt>,
    pub work_receipts: Vec<work::WorkReceipt>,
    pub output: Vec<BgmOutputSpan>,
    pub sound_output: Option<crate::native_sound::NativeSoundPcm>,
}

/// One accepted or staged numeric owner. A job borrows this exact Arc; it
/// cannot replace the work independently of its fingerprint. Every canonical
/// word is freshly hashed at admission, acceptance and staged commit, including
/// shared interior-mutable sound descendants. No word cache is retained.
#[derive(Debug)]
pub(super) struct BgmOwnedHead {
    work: BgmWorkState,
    fingerprint: BgmRuntimeFingerprint,
}

impl BgmOwnedHead {
    pub(super) fn seal(work: BgmWorkState) -> Arc<Self> {
        let fingerprint = work.runtime_fingerprint();
        Arc::new(Self { work, fingerprint })
    }

    pub(super) fn as_work(&self) -> &BgmWorkState {
        &self.work
    }

    pub(super) fn matches_fresh(&self) -> bool {
        self.work.runtime_fingerprint() == self.fingerprint
    }
}

// A sealed head saves its work and the fingerprint it was sealed with. Loading
// hashes the loaded work freshly and refuses a value whose words differ, so a
// restored head keeps the `matches_fresh` guarantee.
impl serde::Serialize for BgmOwnedHead {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut head = serializer.serialize_struct("BgmOwnedHead", 2)?;
        head.serialize_field("work", &self.work)?;
        head.serialize_field("fingerprint", &self.fingerprint)?;
        head.end()
    }
}

impl<'de> serde::Deserialize<'de> for BgmOwnedHead {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        struct Saved {
            work: BgmWorkState,
            fingerprint: BgmRuntimeFingerprint,
        }
        let saved = Saved::deserialize(deserializer)?;
        let fingerprint = saved.work.runtime_fingerprint();
        if fingerprint != saved.fingerprint {
            return Err(serde::de::Error::custom(
                "saved BGM source head no longer matches its sealed fingerprint",
            ));
        }
        Ok(Self {
            work: saved.work,
            fingerprint,
        })
    }
}

impl std::ops::Deref for BgmOwnedHead {
    type Target = BgmWorkState;
    fn deref(&self) -> &Self::Target {
        &self.work
    }
}

/// Finite job lease of an owned numeric predecessor, not a second work clone.
pub(super) struct BgmCheckedPredecessor {
    head: Arc<BgmOwnedHead>,
}

impl BgmCheckedPredecessor {
    #[cfg(test)]
    pub(super) fn capture(work: &BgmWorkState) -> Self {
        Self {
            head: BgmOwnedHead::seal(work.clone()),
        }
    }

    pub(super) fn lease(head: Arc<BgmOwnedHead>) -> io::Result<Self> {
        if !head.matches_fresh() {
            return Err(invalid("BGM accepted source head changed before its lease"));
        }
        Ok(Self { head })
    }

    pub(super) fn still_owns(&self, head: &Arc<BgmOwnedHead>) -> bool {
        Arc::ptr_eq(&self.head, head) && self.head.matches_fresh()
    }

    pub(super) fn fingerprint(&self) -> BgmRuntimeFingerprint {
        self.head.fingerprint
    }

    pub(super) fn execute_with_sound(
        &self,
        prepared: &[BgmPreparedAdmission],
        sound_banks: &[crate::native_sound::NativeSoundBankAdmission],
        credit: &BgmClockCredit,
        commands: &[StampedBgmSourceCommand],
        budget: BgmWorkBudget,
    ) -> io::Result<BgmSourceStep> {
        self.head.as_work().execute_with_sound_from_predecessor(
            prepared,
            sound_banks,
            credit,
            commands,
            budget,
            Some(self),
        )
    }

    pub(super) fn validate_step(
        &self,
        step: &BgmSourceStep,
        credit: &BgmClockCredit,
        commands: &[StampedBgmSourceCommand],
        budget: BgmWorkBudget,
    ) -> io::Result<()> {
        self.head.as_work().validate_step_from_predecessor(
            step,
            credit,
            commands,
            budget,
            Some(self),
        )
    }
}

impl BgmWorkState {
    pub fn new(profile: QualifiedBgmInit) -> io::Result<Self> {
        if profile.version != 1
            || profile.ring_bytes != work::RING_BYTES as u32
            || profile.prepared_capacity != 3
        {
            return Err(invalid(
                "BGM source work requires the qualified USA small-ring profile",
            ));
        }
        Ok(Self {
            profile,
            last_boundary: BgmBoundary::default(),
            next_span_serial: 1,
            next_receipt_serial: 1,
            last_credit_serial: 0,
            last_command_serial: 0,
            current: None,
            retained: None,
            sound: None,
            controls: BgmIopControls {
                register: 0,
                ramp: crate::native_audio_ramp::LevelRamp::settled(127),
                played_counter: 0,
                iop_frame: 0,
            },
        })
    }
    pub fn last_boundary(&self) -> BgmBoundary {
        self.last_boundary
    }
    pub fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.current.as_ref().map_or(0, |owner| {
                owner.checkpoint.retained_bytes()
                    + descriptor_bytes(&owner.descriptor)
                    + owner.fault.as_ref().map_or(0, String::len)
            })
            + self.retained.as_ref().map_or(0, |saved| {
                saved.producer.retained_bytes() + descriptor_bytes(&saved.descriptor)
            })
            + self
                .sound
                .as_ref()
                .map_or(0, |sound| sound.retained_bytes())
    }
    pub fn validate(&self) -> io::Result<()> {
        if self.profile.version != 1
            || self.profile.ring_bytes != work::RING_BYTES as u32
            || self.profile.prepared_capacity != 3
            || self.next_span_serial == 0
            || self.next_receipt_serial == 0
            || self.controls.iop_frame != self.last_boundary.iop_frame
            || self.controls.register < 0
            || self.controls.register > 0x7fff
        {
            return Err(invalid(
                "BGM source owner profile/cursors/register are invalid",
            ));
        }
        if let Some(owner) = &self.current {
            owner.descriptor.validate()?;
            owner.checkpoint.validate()?;
            if owner.descriptor.identity != owner.checkpoint.identity
                || !(0..=1).contains(&owner.handle)
                || owner.retiring_stage > 3
                || owner.input_read_wakes > NATIVE_SAC_DISC_READ_WAKES
                || owner
                    .fault
                    .as_ref()
                    .is_some_and(|reason| reason.len() > 512)
                || owner.stop_pending != (owner.retiring_stage != 0)
            {
                return Err(invalid(
                    "BGM driver source/handle/retirement identity is invalid",
                ));
            }
        }
        if let Some(saved) = &self.retained {
            saved.descriptor.validate()?;
            saved.producer.validate()?;
            if saved.descriptor.identity != saved.producer.identity {
                return Err(invalid("BGM retained producer identity mismatch"));
            }
        }
        if let Some(sound) = &self.sound {
            sound.validate()?;
            if sound.iop_frame() != self.controls.iop_frame {
                return Err(invalid("native sound and SAC do not own the same IOP cut"));
            }
        }
        if self.retained_bytes()
            > work::CHECKPOINT_LIMIT
                + work::PRODUCER_LIMIT
                + 16 * 1024
                + crate::native_sound::SOUND_WORK_LIMIT
        {
            return Err(invalid(
                "BGM source owner retention exceeds bounded checkpoint",
            ));
        }
        Ok(())
    }
    /// Fresh portable RapidHash V3, seed zero, over the domain tag followed by
    /// every canonical work word in little-endian order. Stream writes have
    /// byte-concatenation semantics; no platform-dependent Rust Hash is used.
    pub fn runtime_fingerprint(&self) -> BgmRuntimeFingerprint {
        let mut hash = RapidStreamHasherV3::new(&BGM_RUNTIME_FINGERPRINT_SECRETS);
        hash.write(BGM_RUNTIME_FINGERPRINT_DOMAIN);
        let mut block = [0u8; 4096];
        let mut used = 0;
        self.fold_digest(&mut |word| {
            block[used..used + 4].copy_from_slice(&word.to_le_bytes());
            used += 4;
            if used == block.len() {
                hash.write(&block);
                used = 0;
            }
        });
        hash.write(&block[..used]);
        BgmRuntimeFingerprint(hash.finish())
    }

    /// Fresh canonical SHA-256 for offline source/checkpoint evidence. Runtime
    /// ownership and publication use the separately typed fingerprint above.
    pub fn digest(&self) -> [u8; 32] {
        let mut sha = Digest::new();
        // Keep the canonical fresh traversal, including every sound-driver
        // checkpoint word, while sending SHA complete blocks instead of one
        // four-byte update per word. The byte stream and its order are exact.
        let mut block = [0u8; 64];
        let mut used = 0;
        self.fold_digest(&mut |word| {
            block[used..used + 4].copy_from_slice(&word.to_le_bytes());
            used += 4;
            if used == block.len() {
                sha.update(&block);
                used = 0;
            }
        });
        sha.update(&block[..used]);
        sha.finish()
    }
    pub fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        word(0x4247_5731);
        word(self.profile.version);
        word(self.profile.manager_disabled as u32);
        word(self.profile.ring_bytes);
        word(self.profile.prepared_capacity as u32);
        self.last_boundary.fold_digest(word);
        for value in [
            self.next_span_serial,
            self.next_receipt_serial,
            self.last_credit_serial,
            self.last_command_serial,
        ] {
            fold64(value, word);
        }
        word(self.controls.register as u32);
        self.controls.ramp.fold_digest(word);
        word(self.controls.played_counter);
        fold64(self.controls.iop_frame, word);
        word(self.current.is_some() as u32);
        if let Some(owner) = &self.current {
            owner.descriptor.fold_digest(word);
            owner.token.fold_digest(word);
            fold_hash(owner.checkpoint.digest(), word);
            word(owner.handle as u32);
            word(owner.stop_pending as u32);
            word(owner.retiring_stage as u32);
            word(owner.input_read_wakes as u32);
            word(owner.fault.is_some() as u32);
            if let Some(reason) = &owner.fault {
                fold_hash(work::hash(reason.as_bytes()), word);
            }
        }
        word(self.retained.is_some() as u32);
        if let Some(saved) = &self.retained {
            saved.descriptor.fold_digest(word);
            saved.token.fold_digest(word);
            let mut sha = Digest::new();
            saved.producer.fold_digest(&mut sha);
            fold_hash(sha.finish(), word);
        }
        if let Some(sound) = &self.sound {
            word(0x534e_4457);
            sound.fold_digest(word);
        }
    }
    /// Execute one admitted portable 60Hz wake and its finite lower cuts. This
    /// never advances a device queue and never consults a wall clock.
    pub fn execute(
        &self,
        prepared: &[BgmPreparedAdmission],
        credit: &BgmClockCredit,
        commands: &[StampedBgmSourceCommand],
        budget: BgmWorkBudget,
    ) -> io::Result<BgmSourceStep> {
        self.execute_with_sound(prepared, &[], credit, commands, budget)
    }
    pub fn execute_with_sound(
        &self,
        prepared: &[BgmPreparedAdmission],
        sound_banks: &[crate::native_sound::NativeSoundBankAdmission],
        credit: &BgmClockCredit,
        commands: &[StampedBgmSourceCommand],
        budget: BgmWorkBudget,
    ) -> io::Result<BgmSourceStep> {
        self.execute_with_sound_from_predecessor(
            prepared,
            sound_banks,
            credit,
            commands,
            budget,
            None,
        )
    }

    fn execute_with_sound_from_predecessor(
        &self,
        prepared: &[BgmPreparedAdmission],
        sound_banks: &[crate::native_sound::NativeSoundBankAdmission],
        credit: &BgmClockCredit,
        commands: &[StampedBgmSourceCommand],
        budget: BgmWorkBudget,
        predecessor: Option<&BgmCheckedPredecessor>,
    ) -> io::Result<BgmSourceStep> {
        let mut cost =
            crate::bgm_service::BgmCostProbe::start("source_split", credit.ee_tick, Some(*credit));
        self.validate()?;
        if credit.dma_frames != 800
            || Some(credit.serial) != self.last_credit_serial.checked_add(1)
            || Some(credit.iop_frame) != self.controls.iop_frame.checked_add(1)
            || commands.len() > crate::bgm_control::MAX_BGM_COMMANDS
        {
            return Err(invalid(
                "BGM source credit is incompatible, stale or skipped",
            ));
        }
        if prepared.len() > 3 {
            return Err(invalid(
                "BGM source immutable admission cache exceeds three",
            ));
        }
        for admission in prepared {
            admission.validate()?;
        }
        let before_fingerprint = self.predecessor_fingerprint(predecessor)?;
        if let Some(cost) = &mut cost {
            cost.mark();
        }
        let mut step = BgmSourceStep {
            before_fingerprint,
            credit_serial: credit.serial,
            next: self.clone(),
            receipts: Vec::new(),
            work_receipts: Vec::new(),
            output: Vec::new(),
            sound_output: None,
        };
        if sound_banks.len() > 64 {
            return Err(invalid(
                "native sound preparation exceeds its bounded admission list",
            ));
        }
        let mut sound_recoveries = Vec::new();
        let map_load = self
            .sound
            .as_ref()
            .and_then(|sound| {
                sound
                    .pending_bank_load_demands()
                    .into_iter()
                    .find(|load| load.slot == 8)
            })
            .or_else(|| {
                commands.iter().find_map(|stamped| match &stamped.command {
                    BgmSourceCommand::Sound(
                        crate::native_sound::NativeSoundCommand::LoadBank {
                            slot: 8,
                            kind,
                            alias,
                            content_sha256,
                            request,
                        },
                    ) => Some(crate::native_sound::NativeBankLoad {
                        slot: 8,
                        kind: *kind,
                        alias: *alias,
                        content_sha256: *content_sha256,
                        request: *request,
                    }),
                    _ => None,
                })
            });
        for admission in sound_banks {
            admission.validate()?;
            if admission.slot == 8
                && map_load.is_some_and(|load| {
                    (load.kind, load.alias, load.content_sha256)
                        != (admission.kind, admission.alias, admission.content_sha256)
                })
            {
                sound_recoveries.push(format!(
                    "native sound bank {}/{}/{} conflicts with the queued ReadyData source; recovery: discard stale preparation and preserve the requested source",
                    admission.slot, admission.kind, admission.alias,
                ));
                continue;
            }
            let sound = step.next.sound.as_ref().ok_or_else(|| {
                unsupported("native sound admission has no qualified source driver")
            })?;
            step.next.sound = Some(match sound.bind_bank(admission) {
                Ok(next) => next,
                Err(error) => match sound.recover_bank_preparation(admission)? {
                    Some(recovery) => {
                        sound_recoveries.push(format!(
                            "native sound bank {}/{}/{}: {error}; recovery: {}",
                            admission.slot, admission.kind, admission.alias, recovery.action
                        ));
                        recovery.next
                    }
                    None => return Err(error),
                },
            });
        }
        // Optional host-only timing: separate immutable bank binding from
        // music work and the exact 800-sample sound advancement.
        if let Some(cost) = &mut cost {
            cost.mark();
        }
        step.next.last_boundary.ee_tick = credit.ee_tick;
        step.next.last_boundary.iop_frame = credit.iop_frame;
        step.next.last_boundary.kind = BgmBoundaryKind::Service;
        let mut operations = 0u32;
        let mut queries = Vec::new();
        let mut replies = Vec::new();
        let mut received_eof = false;
        let mut sound_commands = Vec::new();
        for stamped in commands {
            // Immutable preparation is an independently admitted source job.
            // A held credit may encounter its demand first. Retain that FIFO
            // command (and its suffix) while existing represented IOP work
            // advances; missing bytes are neither readiness nor permanent I/O
            // failure. The ledger removes only through last_command_serial.
            let demand = match &stamped.command {
                BgmSourceCommand::EnsurePrepared { music, .. } => Some(*music),
                BgmSourceCommand::Play { music, .. }
                    if !step
                        .next
                        .current
                        .as_ref()
                        .is_some_and(|owner| owner.handle != 0 || owner.stop_pending) =>
                {
                    Some(*music)
                }
                _ => None,
            };
            if demand.is_some_and(|music| {
                !prepared
                    .iter()
                    .any(|admission| admission.descriptor.music == music)
            }) {
                break;
            }
            operations = operations
                .checked_add(1)
                .ok_or_else(|| invalid("BGM work operation overflow"))?;
            if operations > budget.max_operations
                || stamped.serial <= step.next.last_command_serial
                || stamped.boundary.ee_tick > credit.ee_tick
            {
                return Err(invalid(
                    "BGM source command order/budget/boundary is invalid",
                ));
            }
            step.next.last_command_serial = stamped.serial;
            match stamped.command.clone() {
                BgmSourceCommand::EnsurePrepared { token, music } => {
                    let admission = find_admission(prepared, music)?;
                    step.next.emit(
                        &mut step.receipts,
                        token,
                        Some(stamped.serial),
                        BgmReceiptKind::Prepared { music },
                    )?;
                    admission.validate()?;
                }
                BgmSourceCommand::SetRegister { register } => {
                    if !(0..=0x7fff).contains(&register) {
                        return Err(invalid("BGM source register exceeds native clamped range"));
                    }
                    step.next.controls.register = register;
                }
                BgmSourceCommand::Play {
                    token,
                    music,
                    start_offset,
                    resume,
                    ramp,
                    on_memory,
                } => {
                    if step
                        .next
                        .current
                        .as_ref()
                        .is_some_and(|owner| owner.handle != 0 || owner.stop_pending)
                    {
                        step.next.emit(
                            &mut step.receipts,
                            token,
                            Some(stamped.serial),
                            BgmReceiptKind::RequestAdmission { accepted: false },
                        )?;
                        continue;
                    }
                    let admission = find_admission(prepared, music)?;
                    // A Pop with no valid snapshot or no synthesis owner (the
                    // Push reached no live owner of its slot) starts the
                    // source fresh under the Pop ramp instead of refusing.
                    let pop = if resume && step.next.current.is_some() {
                        step.next.retained.clone()
                    } else {
                        None
                    };
                    if let Some(saved) = pop {
                        if saved.descriptor.as_ref() != admission.descriptor.as_ref() {
                            step.next.emit(
                                &mut step.receipts,
                                token,
                                Some(stamped.serial),
                                BgmReceiptKind::Unsupported {
                                    reason: "BGM Pop retained producer does not match the requested source"
                                        .into(),
                                },
                            )?;
                            continue;
                        }
                        let owner =
                            step.next.current.as_mut().ok_or_else(|| {
                                unsupported("BGM Pop has no live synthesis owner")
                            })?;
                        // The driver matches the requested source to the Push,
                        // while manager Play and Pop both use the sound
                        // object's one SAC stream. Rebind only the IOP producer;
                        // the latest track's live EE history/ring continue.
                        owner.checkpoint.restore_producer(&saved.producer)?;
                        admission.work.validate_checkpoint(&owner.checkpoint)?;
                        owner.descriptor = admission.descriptor.clone();
                        owner.token = token;
                        owner.handle = 1;
                        owner.fault = None;
                        // A Pop empties the input and reads the saved chunk
                        // from the disc again.
                        owner.input_read_wakes = NATIVE_SAC_DISC_READ_WAKES;
                        // Successful driver admission consumes the saved-valid
                        // flag. A later Push may establish another snapshot.
                        step.next.retained = None;
                        step.next.controls.ramp = crate::native_audio_ramp::LevelRamp::settled(0);
                        step.next.controls.ramp.to(127, ramp);
                    } else {
                        let checkpoint = if let Some(owner) = &step.next.current {
                            // A SAC Play resets queues on the existing object;
                            // synthesis is zeroed only when the object is
                            // constructed. Replacement must keep this lineage for
                            // a subsequent different-source Pop as well.
                            let mut checkpoint = owner.checkpoint.clone();
                            checkpoint.restart_producer(&admission.work.identity)?;
                            admission.work.validate_checkpoint(&checkpoint)?;
                            checkpoint
                        } else {
                            admission.work.checkpoint()
                        };
                        step.next.current = Some(BgmSourceOwner {
                            descriptor: admission.descriptor.clone(),
                            token,
                            checkpoint,
                            handle: 1,
                            stop_pending: false,
                            retiring_stage: 0,
                            fault: None,
                            // An on-memory play has its input resident; a
                            // disc play, or a Pop starting fresh, reads first.
                            input_read_wakes: if on_memory {
                                0
                            } else {
                                NATIVE_SAC_DISC_READ_WAKES
                            },
                        });
                        // The legacy start_offset name denotes the Play
                        // request's fade word: the driver latches its low 16
                        // bits as the fade-in duration, not a compressed-byte
                        // or PCM seek. Fresh Play resets
                        // the producer and ramp; the existing EE synthesis and
                        // IOP ring owner survive. The wake below steps the ramp
                        // before the first Prepare.
                        step.next.controls.ramp = crate::native_audio_ramp::LevelRamp::settled(0);
                        if resume {
                            // The fresh fallback of a Pop keeps the Pop ramp
                            // (a Pop fades in over 60) and drops
                            // any snapshot, as an admitted Pop does.
                            step.next.retained = None;
                            step.next.controls.ramp.to(127, ramp);
                        } else {
                            step.next.controls.ramp.to(127, start_offset as u16);
                        }
                    }
                    // The driver clears the played counter for both
                    // ordinary Play and producer Pop before the first wake.
                    step.next.controls.played_counter = 0;
                    step.next.emit(
                        &mut step.receipts,
                        token,
                        Some(stamped.serial),
                        BgmReceiptKind::RequestAdmission { accepted: true },
                    )?;
                    replies.push((token, stamped.serial));
                }
                BgmSourceCommand::Stop {
                    token,
                    handle,
                    fade,
                } => {
                    if fade != 0 {
                        step.next.emit(
                            &mut step.receipts,
                            token,
                            Some(stamped.serial),
                            BgmReceiptKind::Unsupported {
                                reason: "BGM nonzero IOP Stop fade is not qualified".into(),
                            },
                        )?;
                        continue;
                    }
                    if let Some(owner) = step.next.current.as_mut().filter(|owner| {
                        handle == 1 && owns(owner.token, token) && owner.handle == 1
                    }) {
                        owner.stop_pending = true;
                        owner.retiring_stage = 1;
                    }
                }
                BgmSourceCommand::Push { token, handle } => {
                    // A music Push is sent (SIF 0x18) with no handle, also
                    // before the Play reply has given the EE one. In FIFO
                    // order the Play this slot sent is already applied, so
                    // the live owner is snapshotted by token alone. A Push
                    // that reaches no live owner of its slot (its Play not
                    // yet sent) saves nothing valid, so the snapshot is
                    // cleared and a later Pop starts its source fresh.
                    let _ = handle;
                    step.next.retained = match step
                        .next
                        .current
                        .as_ref()
                        .filter(|owner| owner.handle == 1 && owns(owner.token, token))
                    {
                        Some(owner) => Some(BgmRetainedProducer {
                            descriptor: owner.descriptor.clone(),
                            token: owner.token,
                            producer: owner.checkpoint.producer_checkpoint()?,
                        }),
                        None => None,
                    };
                }
                BgmSourceCommand::QueryPlayed { token, handle } => {
                    // The sound main loop queries the global played counter
                    // even before the Play reply supplies a positive handle.
                    let _ = handle;
                    let accepted = true;
                    step.next.emit(
                        &mut step.receipts,
                        token,
                        Some(stamped.serial),
                        BgmReceiptKind::RequestAdmission { accepted },
                    )?;
                    if accepted {
                        queries.push((token, stamped.serial));
                    }
                }
                BgmSourceCommand::RequestLiveness { token, handle } => {
                    if let Some(reason) = step
                        .next
                        .current
                        .as_ref()
                        .filter(|owner| owns(owner.token, token))
                        .and_then(|owner| owner.fault.clone())
                    {
                        step.next.emit(
                            &mut step.receipts,
                            token,
                            Some(stamped.serial),
                            BgmReceiptKind::Unsupported { reason },
                        )?;
                    } else {
                        let playing = step.next.current.as_ref().is_some_and(|owner| {
                            handle == 1 && owner.handle == 1 && owns(owner.token, token)
                        });
                        step.next.emit(
                            &mut step.receipts,
                            token,
                            Some(stamped.serial),
                            BgmReceiptKind::Liveness { playing },
                        )?;
                    }
                }
                BgmSourceCommand::Sound(command) => sound_commands.push((stamped.serial, command)),
            }
        }
        // The counter sees first-on at wake entry; the twelfth return below
        // cannot retroactively make this wake report positive played time.
        step.next.controls.iop_frame = credit.iop_frame;
        if let Some(owner) = &mut step.next.current {
            // The driver counts entry first-on before the Stop-bit branch
            // clears it. The cleanup wake is still a played wake.
            if owner.handle == 1 && owner.checkpoint.first_on && owner.fault.is_none() {
                step.next.controls.played_counter =
                    step.next.controls.played_counter.wrapping_add(1);
            }
        }
        step.next.controls.ramp.step();
        if let Some(owner) = &mut step.next.current {
            if owner.stop_pending && owner.retiring_stage == 1 {
                owner.checkpoint.first_on = false;
                // CTRL3 waits the represented transfer before retiring input.
                if !owner.checkpoint.transfer_pending {
                    owner.checkpoint.cells.clear();
                    owner.checkpoint.partial.clear();
                    owner.checkpoint.partial_origins.clear();
                    owner.checkpoint.pending_return = None;
                    owner.checkpoint.return_submitted = false;
                    owner.retiring_stage = 2;
                }
            }
        }
        step.next.cut()?;
        let active =
            step.next.current.as_ref().is_some_and(|owner| {
                owner.handle == 1 && !owner.stop_pending && owner.fault.is_none()
            });
        if active {
            let music = step.next.current.as_ref().unwrap().descriptor.music;
            let admission = find_admission(prepared, music)?;
            let reads = apply_lower(
                &mut step,
                &admission.work,
                work::WorkRequest::DmaRead {
                    frames: credit.dma_frames,
                },
                &mut operations,
                budget,
            )?;
            for read in reads {
                let owner = step.next.current.as_ref().unwrap();
                let span = BgmOutputSpan {
                    token: owner.token,
                    source_identity: owner.descriptor.identity.clone(),
                    ee_tick: credit.ee_tick,
                    iop_frame: credit.iop_frame,
                    service_serial: credit.serial,
                    span_serial: step.next.next_span_serial,
                    source_rate: 48000,
                    ring_before: read.ring_before,
                    ring_after: read.ring_after,
                    source_frame_start: read.source_frame_start,
                    pcm: read.pcm,
                    provenance: read.origins,
                };
                span.validate()?;
                step.next.next_span_serial = step
                    .next
                    .next_span_serial
                    .checked_add(1)
                    .ok_or_else(|| invalid("BGM output span serial overflow"))?;
                step.output.push(span);
            }
            if step.next.current.as_ref().unwrap().fault.is_none() {
                // While the disc read is outstanding the producer takes no
                // input and prepares nothing; transfer and return run as usual.
                let owner = step.next.current.as_mut().unwrap();
                let reading = owner.input_read_wakes > 0;
                owner.input_read_wakes = owner.input_read_wakes.saturating_sub(1);
                let input_end = step
                    .next
                    .current
                    .as_ref()
                    .unwrap()
                    .checkpoint
                    .producer
                    .input_end;
                let cursor = step
                    .next
                    .current
                    .as_ref()
                    .unwrap()
                    .checkpoint
                    .producer
                    .cursor
                    .offset;
                let target = (cursor as usize + super_input_window())
                    .min(admission.work.identity.bytes as usize);
                if !reading && target > input_end as usize {
                    apply_lower(
                        &mut step,
                        &admission.work,
                        work::WorkRequest::FillInput {
                            bytes: (target - input_end as usize) as u32,
                        },
                        &mut operations,
                        budget,
                    )?;
                }
                let prepares = if reading { 0 } else { 10 };
                for _ in 0..prepares {
                    if step.next.current.as_ref().unwrap().checkpoint.cells.len() >= 2 {
                        break;
                    }
                    let gain = stream_header_gain(
                        step.next.controls.register,
                        i32::from(step.next.controls.ramp.current()),
                    );
                    let request = work::WorkRequest::Prepare {
                        parameters: lycoris_formats::sac::decoder::FrameParameters {
                            gain,
                            pass1_entry_vf1: [[0; 4]; 2],
                            pass3_entry_vf2: [[0; 4]; 2],
                        },
                    };
                    let before = step.next.current.as_ref().unwrap().checkpoint.cells.len();
                    apply_lower(&mut step, &admission.work, request, &mut operations, budget)?;
                    if step.next.current.as_ref().unwrap().fault.is_some()
                        || step.next.current.as_ref().unwrap().checkpoint.cells.len() == before
                    {
                        break;
                    }
                }
                if step.next.current.as_ref().unwrap().fault.is_none() {
                    if !step
                        .next
                        .current
                        .as_ref()
                        .unwrap()
                        .checkpoint
                        .transfer_pending
                        && step
                            .next
                            .current
                            .as_ref()
                            .unwrap()
                            .checkpoint
                            .cells
                            .iter()
                            .any(|cell| cell.stage == work::CellStage::Prepared)
                    {
                        apply_lower(
                            &mut step,
                            &admission.work,
                            work::WorkRequest::BeginTransfer,
                            &mut operations,
                            budget,
                        )?;
                    }
                    if step
                        .next
                        .current
                        .as_ref()
                        .unwrap()
                        .checkpoint
                        .transfer_pending
                    {
                        apply_lower(
                            &mut step,
                            &admission.work,
                            work::WorkRequest::CompleteTransfer,
                            &mut operations,
                            budget,
                        )?;
                        // The driver transfers the stream's end flag
                        // independently of prepared count / returned PCM.
                        // The cooperative FIFO cut may finish its one
                        // already-selected decode below before importing the
                        // management reply; it never waits for a queue drain.
                        received_eof = step.next.current.as_ref().unwrap().checkpoint.producer.eof;
                    }
                    if step
                        .next
                        .current
                        .as_ref()
                        .unwrap()
                        .checkpoint
                        .pending_return
                        .is_none()
                    {
                        apply_lower(
                            &mut step,
                            &admission.work,
                            work::WorkRequest::Reconstruct,
                            &mut operations,
                            budget,
                        )?;
                    }
                    if step
                        .next
                        .current
                        .as_ref()
                        .unwrap()
                        .checkpoint
                        .pending_return
                        .is_some()
                    {
                        if !step
                            .next
                            .current
                            .as_ref()
                            .unwrap()
                            .checkpoint
                            .return_submitted
                        {
                            apply_lower(
                                &mut step,
                                &admission.work,
                                work::WorkRequest::SubmitReturn,
                                &mut operations,
                                budget,
                            )?;
                        }
                        apply_lower(
                            &mut step,
                            &admission.work,
                            work::WorkRequest::AcceptReturn,
                            &mut operations,
                            budget,
                        )?;
                    }
                }
            }
        }
        if received_eof {
            if let Some(owner) = &mut step.next.current {
                // On the end flag the SAC main loop stops handle 1 with
                // fade 0 and starts retiring. Keep every queued final cell /
                // short tail until the actual next wake's Stop cleanup.
                // Neither source EOF nor endpoint consumption clears liveness
                // or fabricates a final 1024-frame return.
                owner.stop_pending = true;
                owner.retiring_stage = 1;
                step.next.cut()?;
            }
        }
        // Actual management replies drive the SAC's retiring stage
        // independently of the already-cleared EE slot. A new Play is still
        // refused while it retires.
        if let Some(owner) = &mut step.next.current {
            match owner.retiring_stage {
                2 => {
                    owner.retiring_stage = 3;
                    step.next.cut()?;
                }
                3 => {
                    let token = owner.token;
                    owner.handle = 0;
                    owner.stop_pending = false;
                    owner.retiring_stage = 0;
                    step.next.emit(
                        &mut step.receipts,
                        token,
                        None,
                        BgmReceiptKind::SourceRetired,
                    )?;
                }
                _ => {}
            }
        }
        for (token, serial) in replies {
            step.next.emit(
                &mut step.receipts,
                token,
                Some(serial),
                BgmReceiptKind::PlayReply { handle: 1 },
            )?;
        }
        for (token, serial) in queries {
            if let Some(reason) = step
                .next
                .current
                .as_ref()
                .and_then(|owner| owner.fault.clone())
            {
                step.next.emit(
                    &mut step.receipts,
                    token,
                    Some(serial),
                    BgmReceiptKind::Unsupported { reason },
                )?;
            } else {
                let value = step.next.controls.played_counter;
                step.next.emit(
                    &mut step.receipts,
                    token,
                    Some(serial),
                    BgmReceiptKind::QuerySample { value },
                )?;
                step.next.emit(
                    &mut step.receipts,
                    token,
                    Some(serial),
                    BgmReceiptKind::QueryComplete,
                )?;
            }
        }
        if let Some(cost) = &mut cost {
            cost.mark();
        }
        if let Some(sound) = &step.next.sound {
            let result = sound.advance(credit, &sound_commands)?;
            if result.next.profile() != sound.profile()
                || result.next.iop_frame() != credit.iop_frame
            {
                return Err(invalid(
                    "native sound completion changed its source profile or credit",
                ));
            }
            result.output.validate()?;
            step.next.sound = Some(result.next);
            step.sound_output = Some(result.output);
            for (serial, receipt) in result.receipts {
                step.next.emit(
                    &mut step.receipts,
                    BgmToken::default(),
                    Some(serial),
                    BgmReceiptKind::Sound(receipt),
                )?;
            }
        } else if !sound_commands.is_empty() {
            return Err(unsupported("native sound command has no qualified driver"));
        }
        for detail in sound_recoveries {
            step.next.emit(
                &mut step.receipts,
                BgmToken::default(),
                None,
                BgmReceiptKind::Sound(crate::native_sound::NativeSoundReceipt::Unsupported {
                    finding: "SC17".into(),
                    detail,
                }),
            )?;
        }
        step.next.last_credit_serial = credit.serial;
        if let Some(cost) = &mut cost {
            cost.mark();
        }
        self.validate_step_from_predecessor(&step, credit, commands, budget, predecessor)?;
        if let Some(cost) = &mut cost {
            cost.mark();
        }
        Ok(step)
    }
    fn cut(&mut self) -> io::Result<()> {
        self.last_boundary.service_serial = self
            .last_boundary
            .service_serial
            .checked_add(1)
            .ok_or_else(|| invalid("BGM source service subcut serial overflow"))?;
        Ok(())
    }
    fn emit(
        &mut self,
        receipts: &mut Vec<BgmReceipt>,
        token: BgmToken,
        command_serial: Option<u64>,
        kind: BgmReceiptKind,
    ) -> io::Result<()> {
        self.cut()?;
        let serial = self.next_receipt_serial;
        self.next_receipt_serial = serial
            .checked_add(1)
            .ok_or_else(|| invalid("BGM source receipt serial overflow"))?;
        receipts.push(BgmReceipt {
            serial,
            token,
            command_serial,
            boundary: self.last_boundary,
            kind,
        });
        Ok(())
    }
    pub fn validate_step(
        &self,
        step: &BgmSourceStep,
        credit: &BgmClockCredit,
        commands: &[StampedBgmSourceCommand],
        budget: BgmWorkBudget,
    ) -> io::Result<()> {
        self.validate_step_from_predecessor(step, credit, commands, budget, None)
    }

    fn predecessor_fingerprint(
        &self,
        predecessor: Option<&BgmCheckedPredecessor>,
    ) -> io::Result<BgmRuntimeFingerprint> {
        match predecessor {
            None => Ok(self.runtime_fingerprint()),
            Some(checked) if std::ptr::eq(self, checked.head.as_work()) => {
                Ok(checked.fingerprint())
            }
            Some(_) => Err(invalid("BGM checked fingerprint names another predecessor")),
        }
    }

    fn validate_step_from_predecessor(
        &self,
        step: &BgmSourceStep,
        credit: &BgmClockCredit,
        commands: &[StampedBgmSourceCommand],
        budget: BgmWorkBudget,
        predecessor: Option<&BgmCheckedPredecessor>,
    ) -> io::Result<()> {
        if step.before_fingerprint != self.predecessor_fingerprint(predecessor)?
            || step.credit_serial != credit.serial
            || step.next.last_credit_serial != credit.serial
            || step.next.last_boundary.ee_tick != credit.ee_tick
            || step.next.controls.iop_frame != credit.iop_frame
            || step.next.last_boundary.service_serial <= self.last_boundary.service_serial
            || step.receipts.len() > budget.max_receipts as usize
            || step.work_receipts.len() > budget.max_operations as usize
            || step.output.len() > 8
            || step
                .output
                .iter()
                .map(|span| span.pcm.len() * 4)
                .sum::<usize>()
                > budget.max_output_bytes
        {
            return Err(invalid(
                "BGM source candidate predecessor/credit/budget validation failed",
            ));
        }
        step.next.validate()?;
        for (index, receipt) in step.receipts.iter().enumerate() {
            if receipt.serial
                != self
                    .next_receipt_serial
                    .checked_add(index as u64)
                    .ok_or_else(|| invalid("BGM receipt serial overflow"))?
                || receipt.boundary.ee_tick != credit.ee_tick
                || receipt.boundary.iop_frame != credit.iop_frame
                || receipt.boundary.service_serial <= self.last_boundary.service_serial
                || receipt.boundary.service_serial > step.next.last_boundary.service_serial
            {
                return Err(invalid("BGM receipt order/credit lineage is invalid"));
            }
            if let Some(serial) = receipt.command_serial {
                let sound_receipt = matches!(receipt.kind, BgmReceiptKind::Sound(_))
                    && self.sound.is_some()
                    && receipt.token == BgmToken::default()
                    && serial != 0
                    && serial <= step.next.last_command_serial;
                if !sound_receipt
                    && !commands.iter().any(|command| {
                        command.serial == serial
                            && command_token(&command.command)
                                .is_some_and(|token| token == receipt.token)
                    })
                {
                    return Err(invalid("BGM receipt command/token lineage is invalid"));
                }
            } else if matches!(
                &receipt.kind,
                BgmReceiptKind::Sound(crate::native_sound::NativeSoundReceipt::Unsupported { .. })
            ) && receipt.token == BgmToken::default()
                && self.sound.is_some()
            {
                // Preparation recovery is a source diagnostic, not an RPC
                // completion. Never invent a command serial to log it.
            } else if !matches!(
                receipt.kind,
                BgmReceiptKind::SourceRetired | BgmReceiptKind::Unsupported { .. }
            ) || !self
                .current
                .as_ref()
                .into_iter()
                .chain(step.next.current.as_ref())
                .any(|owner| owns(owner.token, receipt.token))
            {
                return Err(invalid(
                    "BGM unsolicited callback does not own a retiring source",
                ));
            }
        }
        match (&self.sound, &step.sound_output) {
            (Some(_), Some(output)) => {
                output.validate()?;
                if output.ee_tick != credit.ee_tick
                    || output.iop_frame != credit.iop_frame
                    || output.service_serial != credit.serial
                {
                    return Err(invalid(
                        "native sound output does not own this accepted credit",
                    ));
                }
            }
            (None, None) => {}
            _ => return Err(invalid("native sound credit lost or invented its output")),
        }
        if step.next.next_receipt_serial
            != self
                .next_receipt_serial
                .checked_add(step.receipts.len() as u64)
                .ok_or_else(|| invalid("BGM receipt serial overflow"))?
        {
            return Err(invalid("BGM candidate receipt cursor is inconsistent"));
        }
        for (index, span) in step.output.iter().enumerate() {
            span.validate()?;
            if span.span_serial
                != self
                    .next_span_serial
                    .checked_add(index as u64)
                    .ok_or_else(|| invalid("BGM span serial overflow"))?
                || span.ee_tick != credit.ee_tick
                || span.iop_frame != credit.iop_frame
                || span.service_serial != credit.serial
                || !self
                    .current
                    .as_ref()
                    .into_iter()
                    .chain(step.next.current.as_ref())
                    .any(|owner| {
                        owner.token == span.token
                            && owner.descriptor.identity == span.source_identity
                    })
            {
                return Err(invalid(
                    "BGM output span serial/source/credit lineage is invalid",
                ));
            }
        }
        if step.next.next_span_serial
            != self
                .next_span_serial
                .checked_add(step.output.len() as u64)
                .ok_or_else(|| invalid("BGM span serial overflow"))?
        {
            return Err(invalid("BGM output cursor is inconsistent"));
        }
        Ok(())
    }
}

fn apply_lower(
    step: &mut BgmSourceStep,
    source: &work::PreparedSource,
    request: work::WorkRequest,
    operations: &mut u32,
    budget: BgmWorkBudget,
) -> io::Result<Vec<work::RingRead>> {
    *operations = operations
        .checked_add(1)
        .ok_or_else(|| invalid("BGM work operation overflow"))?;
    if *operations > budget.max_operations {
        return Err(invalid("BGM bounded lower work budget exhausted"));
    }
    let owner = step
        .next
        .current
        .as_ref()
        .ok_or_else(|| invalid("BGM lower operation has no driver"))?;
    match source.apply(&owner.checkpoint, request) {
        Ok(lower) => {
            step.next.current.as_mut().unwrap().checkpoint = lower.next;
            step.next.cut()?;
            step.work_receipts.push(lower.receipt);
            Ok(lower.output)
        }
        Err(error) if error.kind() == io::ErrorKind::Unsupported => {
            let reason = error.to_string();
            if reason.len() > 512 {
                return Err(invalid("BGM unsupported reason exceeds bounded diagnostic"));
            }
            let token = step.next.current.as_ref().unwrap().token;
            step.next.current.as_mut().unwrap().fault = Some(reason.clone());
            step.next.emit(
                &mut step.receipts,
                token,
                None,
                BgmReceiptKind::Unsupported { reason },
            )?;
            Ok(Vec::new())
        }
        Err(error) => Err(error),
    }
}
fn find_admission(
    prepared: &[BgmPreparedAdmission],
    music: u32,
) -> io::Result<&BgmPreparedAdmission> {
    prepared
        .iter()
        .find(|admission| admission.descriptor.music == music)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("BGM music{music} immutable source is not prepared before credit"),
            )
        })
}
fn command_token(command: &BgmSourceCommand) -> Option<BgmToken> {
    match command {
        BgmSourceCommand::EnsurePrepared { token, .. }
        | BgmSourceCommand::Play { token, .. }
        | BgmSourceCommand::Stop { token, .. }
        | BgmSourceCommand::Push { token, .. }
        | BgmSourceCommand::QueryPlayed { token, .. }
        | BgmSourceCommand::RequestLiveness { token, .. } => Some(*token),
        BgmSourceCommand::SetRegister { .. } | BgmSourceCommand::Sound(_) => None,
    }
}
fn owns(owner: BgmToken, token: BgmToken) -> bool {
    owner.reset_id == token.reset_id
        && owner.source_incarnation == token.source_incarnation
        && owner.slot_incarnation == token.slot_incarnation
}
fn descriptor_bytes(descriptor: &BgmSourceDescriptor) -> usize {
    std::mem::size_of::<BgmSourceDescriptor>()
        + descriptor.source_revision.as_ref().map_or(0, String::len)
}
fn super_input_window() -> usize {
    lycoris_formats::sac::INPUT_CHUNK_BYTES
}
fn unsupported(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, message.into())
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}
fn build_tag(build: GameBuild) -> u32 {
    match build {
        GameBuild::Usa => 1,
        GameBuild::Japan => 2,
        GameBuild::Debug => 3,
        GameBuild::Unknown => 0,
    }
}
fn fold64(value: u64, word: &mut dyn FnMut(u32)) {
    word(value as u32);
    word((value >> 32) as u32);
}
/// One word per stereo frame, left in the low half.
pub(crate) fn fold_pcm(pcm: &[[i16; 2]], word: &mut dyn FnMut(u32)) {
    for frame in pcm {
        word(u32::from(frame[0] as u16) | (u32::from(frame[1] as u16) << 16));
    }
}
fn fold_hash(value: [u8; 32], word: &mut dyn FnMut(u32)) {
    for bytes in value.as_chunks::<4>().0 {
        word(u32::from_le_bytes(*bytes));
    }
}

#[cfg(test)]
#[path = "../tests/unit/bgm_source/digest_batching.rs"]
mod digest_batching_tests;

#[cfg(test)]
#[path = "../tests/unit/bgm_source/disc_read_hold.rs"]
mod disc_read_hold;
