//! Bounded source reads for the persistent-session initializer.

use lycoris_core::{DiskIndex, GameBuild};
use lycoris_engine::{
    game_state::{SeedSource, SessionSeed},
    personal::{PERSONAL_BYTES, PERSONAL_COUNT},
    profile_init::{self, TitleInitializerReport},
};
use lycoris_formats::{save::DecodedTitleSave, source::AssetSource};
use std::{io, sync::Arc};

const CHARACTER_PARAMETER_FILE: DiskIndex = DiskIndex(18);
const ITEM_PARAMETER_FILE: DiskIndex = DiskIndex(23);
const MAX_ENCODED_BYTES: u64 = 2 * 1024 * 1024;
const MAX_BLOCKS: usize = 1;

const ROSTER_NAME_OFFSET: usize = 0x2c;

const ITEM_BANK_BYTES: usize = (10 + 100) * 4;

const ITEM_PARAMETER_STRIDE: usize = 28;
/// Ceiling on any one decoded parameter table. The shipped tables are far
/// under it; it exists so a malformed header cannot ask for an allocation.
const MAX_DECODED_BYTES: usize = 2 * 1024 * 1024;

/// The two immutable parameter tables title/session initialization consumes.
#[derive(Debug, Clone)]
pub struct InitializerAssets {
    build: GameBuild,
    source_revision: String,
    character_parameters: Arc<[u8]>,
    item_parameters: Arc<[u8]>,

    title_script: Option<Arc<[u8]>>,
    /// The game's own written names — items, roster characters and enemies —
    /// read from parameter kinds 6, 0 and 1 (disc files 24, 18 and 19). See
    /// [`crate::item_names`] for the addresses. `None` when a source does not
    /// carry the name tables, so a page falls back to the number rather than
    /// refusing to attach.
    names: Option<Arc<crate::item_names::GameNames>>,
}

impl InitializerAssets {
    pub fn load(
        source: &dyn AssetSource,
        build: GameBuild,
        source_revision: String,
    ) -> io::Result<Self> {
        let disc_stride = crate::item_names::roster_layout(build).stride;
        let raw_characters = decode_parameter_file(
            source,
            CHARACTER_PARAMETER_FILE,
            PERSONAL_COUNT * disc_stride,
        )?;

        let item_parameters =
            decode_parameter_file(source, ITEM_PARAMETER_FILE, MAX_DECODED_BYTES)?;
        if item_parameters.len() / ITEM_PARAMETER_STRIDE == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "parameter disc file {} decoded to {} bytes, less than one \
                     {ITEM_PARAMETER_STRIDE}-byte item record",
                    ITEM_PARAMETER_FILE.0,
                    item_parameters.len()
                ),
            ));
        }
        let character_parameters = canonical_roster_records(&raw_characters, disc_stride)?;
        let mut files = crate::EventFiles::load(source)?;
        let title_script = files.script_payload(
            source,
            false,
            profile_init::TITLE_EVENT,
            profile_init::TITLE_SCRIPT,
        )?;
        // Item, character and enemy names, from the game's own tables. The
        // roster bytes are already decoded, so only disc files 24 and 19 are
        // read again here. `GameNames` strides the table with this build's own
        // `roster_layout`, so it is handed the **disc** records, not the
        // widened ones.
        let names = crate::item_names::GameNames::load_with_roster(source, build, &raw_characters)
            .ok()
            .map(Arc::new);
        Ok(Self {
            build,
            source_revision,
            character_parameters: Arc::from(character_parameters),
            item_parameters: Arc::from(item_parameters),
            title_script,
            names,
        })
    }

    /// The game's own written names, when the source carried the tables.
    pub fn names(&self) -> Option<&Arc<crate::item_names::GameNames>> {
        self.names.as_ref()
    }

    pub fn title_script(&self) -> Option<&Arc<[u8]>> {
        self.title_script.as_ref()
    }

    /// The Fresh profile the console actually reaches: file 18 copied into all
    /// 305 records, then event 800/2 **executed** through the personal-data and
    /// equipment owners. Prefer this over [`Self::fresh_r1`], which applies
    /// only the proved subset of the script's writes.
    pub fn fresh_r1_executed(&self) -> io::Result<(SessionSeed, TitleInitializerReport)> {
        self.executed(SeedSource::FreshR1)
    }

    /// Ordinary New Game runs event 800/2, then retains field Step0's
    /// event 500/script 1 request. It has no debug FF map or pose literals.
    pub fn new_game_executed(&self) -> io::Result<(SessionSeed, TitleInitializerReport)> {
        self.executed(SeedSource::NewGame)
    }
    pub fn debug_r2_executed(&self) -> io::Result<(SessionSeed, TitleInitializerReport)> {
        self.executed(SeedSource::DebugR2)
    }

    fn executed(&self, source: SeedSource) -> io::Result<(SessionSeed, TitleInitializerReport)> {
        let script = self
            .title_script
            .clone()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Invalid game source"))?;
        profile_init::fresh_title_seed(
            source,
            self.build,
            self.source_revision.clone(),
            &self.character_parameters,
            self.item_parameters.clone(),
            script,
        )
    }

    pub fn event_preview(&self, character: u16) -> io::Result<SessionSeed> {
        let mut seed = self.blank()?;
        let ready = seed.ready_mut().expect("blank seed is ready");
        let (initialized, report) = self.fresh_r1_executed()?;
        ready.state.people = initialized
            .ready()
            .expect("executed seed is ready")
            .state
            .people
            .clone();
        ready.initializer = initialized
            .ready()
            .expect("executed seed is ready")
            .initializer
            .clone();
        debug_assert!(report.finished);
        ready.state.config.set_current_character(character);
        ready.provenance.character_parameters_sha256 = Some(
            lycoris_core::sha256::Sha256::digest_hex(&self.character_parameters),
        );
        ready.initializer.note = "event preview: source roster and executed title personal initialization; story flags and values clear".to_owned();
        Ok(seed)
    }

    pub fn blank(&self) -> io::Result<SessionSeed> {
        SessionSeed::blank(
            self.build,
            self.source_revision.clone(),
            self.item_parameters.clone(),
        )
    }

    pub fn fresh_r1(&self) -> io::Result<SessionSeed> {
        SessionSeed::fresh_r1(
            self.build,
            self.source_revision.clone(),
            &self.character_parameters,
            self.item_parameters.clone(),
        )
    }

    pub fn debug_r2(&self) -> io::Result<SessionSeed> {
        SessionSeed::debug_r2(
            self.build,
            self.source_revision.clone(),
            &self.character_parameters,
            self.item_parameters.clone(),
        )
    }

    pub fn imported(&self, save: &DecodedTitleSave<'_>) -> io::Result<SessionSeed> {
        if save.build() != self.build {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid save data",
            ));
        }
        SessionSeed::imported(
            self.build,
            self.source_revision.clone(),
            save.bytes(),
            self.item_parameters.clone(),
        )
    }

    /// USA mode6 reflection: source New Game initialization plus the exact
    /// selected carryover domains, then ordinary event500/script1 field entry.
    pub fn from_strong_save(
        &self,
        save: &lycoris_engine::normal_save::SaveGame,
    ) -> io::Result<SessionSeed> {
        if save.build != self.build {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid save data",
            ));
        }
        if self.build != GameBuild::Usa {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Strong From Start is not yet supported for this game source",
            ));
        }
        let (mut seed, _) = self.new_game_executed()?;
        let ready = seed
            .ready_mut()
            .ok_or_else(|| io::Error::other("New Game initializer did not produce state"))?;
        ready.state =
            lycoris_engine::normal_save_strong::apply(&ready.state, save, &self.item_parameters)?;
        ready.initializer.note = "USA mode6 Strong From Start: source New Game initialization and native selective carryover".into();
        Ok(seed)
    }

    /// Restore persistent domains from a validated host save against this
    /// exact game source's parameter tables. No title initializer is rerun.
    pub fn from_normal_save(
        &self,
        save: &lycoris_engine::normal_save::SaveGame,
    ) -> io::Result<SessionSeed> {
        if save.build != self.build {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid save data",
            ));
        }
        let mut reflected = save.state.clone();
        if let Some(crc) = save.native_header_crc {
            // USA385B58 joins3865B0: Continue skips Strong's clock reset.
            reflected.global_values[64] = crc;
            for flag in 1..98 {
                reflected.flags.set(flag, false);
            }
            reflected.update_script_domains(&reflected.flags.clone(), reflected.global_values);
        }
        SessionSeed::from_normal_save(
            self.build,
            self.source_revision.clone(),
            reflected,
            self.item_parameters.clone(),
        )
    }
    pub fn character_parameters(&self) -> &[u8] {
        &self.character_parameters
    }

    pub fn item_parameters(&self) -> &[u8] {
        &self.item_parameters
    }
}

/// Read one parameter disc file and decode its single SLZ/SLE block.
///
/// `budget` bounds the decode; it is **not** a required length. Which lengths
/// are meaningful is the caller's business, because that is where the record
/// geometry is known — a disc that carries a shorter or longer table than the
/// retail one is a disc whose own table says so, and the port reads the count
/// from it rather than from a constant. Every refusal names the disc file and
/// the two byte counts, so a source that cannot initialise says which file
/// and why.
pub(crate) fn decode_parameter_file(
    source: &dyn AssetSource,
    disk: DiskIndex,
    budget: usize,
) -> io::Result<Vec<u8>> {
    let size = source.size(disk).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("parameter disc file {}: {error}", disk.0),
        )
    })?;
    if size == 0 || size > MAX_ENCODED_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "parameter disc file {} has invalid encoded size {size} (budget \
                 {MAX_ENCODED_BYTES})",
                disk.0
            ),
        ));
    }
    let bytes = source.read_range(disk, 0, size)?;
    let mut blocks =
        lycoris_formats::slz::decode_chain(&bytes, budget, MAX_BLOCKS).map_err(|error| {
            io::Error::new(
                error.kind(),
                format!(
                    "parameter disc file {} ({size} encoded bytes) did not decode: {error}",
                    disk.0
                ),
            )
        })?;
    if blocks.len() != 1 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "parameter disc file {} is {} SLZ block(s); the engine reads one",
                disk.0,
                blocks.len()
            ),
        ));
    }
    Ok(blocks.remove(0))
}

fn canonical_roster_records(bytes: &[u8], disc_stride: usize) -> io::Result<Vec<u8>> {
    if disc_stride == 0 || !bytes.len().is_multiple_of(disc_stride) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "parameter disc file {} decoded to {} bytes, which is not a whole number of \
                 {disc_stride}-byte character records",
                CHARACTER_PARAMETER_FILE.0,
                bytes.len()
            ),
        ));
    }
    if bytes.len() / disc_stride > PERSONAL_COUNT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "parameter disc file {} holds {} character records; person manager has {PERSONAL_COUNT}",
                CHARACTER_PARAMETER_FILE.0,
                bytes.len() / disc_stride
            ),
        ));
    }
    if disc_stride == PERSONAL_BYTES {
        let mut out = Vec::new();
        out.try_reserve_exact(PERSONAL_COUNT * PERSONAL_BYTES)
            .map_err(io::Error::other)?;
        out.extend_from_slice(bytes);
        out.resize(PERSONAL_COUNT * PERSONAL_BYTES, 0);
        return Ok(out);
    }
    // Only the name field may be narrower, so the shortfall is at most the
    // USA field's own 0x20 bytes, and the banks must still fit behind it.
    let shortfall = PERSONAL_BYTES.saturating_sub(disc_stride);
    if disc_stride > PERSONAL_BYTES
        || shortfall > 0x20
        || disc_stride < ROSTER_NAME_OFFSET + ITEM_BANK_BYTES
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "character parameter record stride {disc_stride} is not a layout character data is transcribed for ({PERSONAL_BYTES}, or shorter only by the +{ROSTER_NAME_OFFSET:#x} name field)"
            ),
        ));
    }
    // How many bytes of name the disc record carries: everything the shorter
    // record loses is name, so this follows from the two strides.
    let name_bytes = 0x20 - shortfall;
    let head = ROSTER_NAME_OFFSET + name_bytes;
    let mut out = Vec::new();
    out.try_reserve_exact(PERSONAL_COUNT * PERSONAL_BYTES)
        .map_err(io::Error::other)?;
    out.resize(PERSONAL_COUNT * PERSONAL_BYTES, 0);
    for (record, target) in bytes
        .chunks_exact(disc_stride)
        .zip(out.as_chunks_mut::<PERSONAL_BYTES>().0.iter_mut())
    {
        let (source_head, source_tail) = record.split_at(head);
        let Some(head_slot) = target.get_mut(..head) else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "roster record head exceeds the transcribed record",
            ));
        };
        head_slot.copy_from_slice(source_head);
        let tail_at = ROSTER_NAME_OFFSET + 0x20;
        let Some(tail_slot) = target.get_mut(tail_at..tail_at + source_tail.len()) else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "roster record tail exceeds the transcribed record",
            ));
        };
        tail_slot.copy_from_slice(source_tail);
    }
    Ok(out)
}
