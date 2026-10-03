//! Ordinary CDB PSMCT32 copy into retained display history.
//!
//! This is a pixel consumer of a qualified copy packet, not a VSync adapter.
//! It does not generate a Copy when a world tick, UI redraw or host paint
//! happens. The app's source-qualified ordinary USA virtual GS owner supplies
//! accepted Draw/Swap/AutoDisp events; this consumer only applies their packets
//! to retained S/H. It does not claim historical console interrupt cadence.
use lycoris_engine::world::global_visual::{
    CopyConfig, CopyOperation, CopyPlan, DISPLAY_WIDTH, DRAW_HEIGHT, DRAW_WIDTH, GlobalVisualState,
};
use std::{io, sync::Arc};

pub const SOURCE_BYTES: usize = DRAW_WIDTH as usize * DRAW_HEIGHT as usize * 4;
pub const MAX_HISTORY_BYTES: usize = SOURCE_BYTES + DISPLAY_WIDTH as usize * 448 * 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompletedSource {
    pub generation: u64,
    pub tick: u64,
    pub prepared_identity: [u8; 32],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompletedDisplay {
    pub sequence: u64,
    pub source: CompletedSource,
    pub plan_generation: u64,
    pub plan_bank: u8,
    pub field: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyDisposition {
    Applied,
    Duplicate,
}

/// A drained cut. This leaf deliberately requires the matching CPU CDB
/// owner on import; a final PNG or the world tick is not a substitute.
/// No endpoint, GPU address, window cadence or attachment epoch is stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortableHistory {
    pub schema: u32,
    pub source_identity: [u8; 32],
    pub config: CopyConfig,
    pub completed_source: CompletedSource,
    pub completed_display: Option<CompletedDisplay>,
    pub last_operation: Option<CopyOperation>,
    pub cdb_digest: [u8; 32],
    pub source_hash: [u8; 32],
    pub display_hash: [u8; 32],
    pub source_rgba: Vec<u8>,
    pub display_rgba: Vec<u8>,
}

impl PortableHistory {
    pub const SCHEMA: u32 = 1;

    /// Read back an already drained GPU executor. The caller supplies its
    /// acknowledged causal heads; validation joins them to the CDB Copy cut
    /// before these bytes can become a portable retained history.
    pub fn from_drained_images(
        source_identity: [u8; 32],
        owner: &GlobalVisualState,
        completed_source: CompletedSource,
        completed_display: Option<CompletedDisplay>,
        last_operation: Option<CopyOperation>,
        source_rgba: Vec<u8>,
        display_rgba: Vec<u8>,
    ) -> io::Result<Self> {
        let config = owner
            .config
            .ok_or_else(|| invalid("AA drain has no CDB configuration"))?;
        let cut = Self {
            schema: Self::SCHEMA,
            source_identity,
            config,
            completed_source,
            completed_display,
            last_operation,
            cdb_digest: owner_digest(owner),
            source_hash: hash(&source_rgba),
            display_hash: hash(&display_rgba),
            source_rgba,
            display_rgba,
        };
        cut.validate(source_identity, owner)?;
        Ok(cut)
    }

    /// Validate all lengths, descriptors, identities and hashes before the
    /// replacement consumer allocates or changes its existing images.
    pub fn validate(&self, expected_source: [u8; 32], owner: &GlobalVisualState) -> io::Result<()> {
        if self.schema != Self::SCHEMA
            || self.source_identity != expected_source
            || expected_source == [0; 32]
        {
            return Err(invalid("AA history schema/source identity mismatch"));
        }
        self.config.validate_ordinary()?;
        if self.source_rgba.len() != SOURCE_BYTES
            || self.display_rgba.len() != display_bytes(self.config)
        {
            return Err(invalid(
                "AA history does not contain exact native S/H byte lengths",
            ));
        }
        validate_source(self.completed_source)?;
        if hash(&self.source_rgba) != self.source_hash
            || hash(&self.display_rgba) != self.display_hash
        {
            return Err(invalid("AA history image content hash mismatch"));
        }
        validate_owner_cut(
            owner,
            self.config,
            self.completed_display,
            self.last_operation,
        )?;
        if owner_digest(owner) != self.cdb_digest {
            return Err(invalid("AA history and restored CDB owner differ"));
        }
        if let Some(operation) = self.last_operation {
            operation.plan.validate()?;
            if operation.plan.config != self.config
                || operation.field > 1
                || Some(display_stamp(operation)) != self.completed_display
                || operation.source_generation > self.completed_source.generation
            {
                return Err(invalid("AA history has an inconsistent completed Copy"));
            }
            if operation.source_generation == self.completed_source.generation
                && source_stamp(operation) != self.completed_source
            {
                return Err(invalid(
                    "AA history's latest Copy names another completed S",
                ));
            }
        } else if self.completed_display.is_some() {
            return Err(invalid("AA history display stamp has no Copy descriptor"));
        }
        Ok(())
    }
}

/// Exactly one logical S and H. Immutable sharing makes snapshots cheap;
/// the next Draw replaces S and the next Copy creates the next H. Neither
/// silently initializes history to black. The caller supplies an identified
/// whole-image anchor (or a validated portable cut).
#[derive(Debug, Clone)]
pub struct NativeCopyHistory {
    attachment: u64,
    source_identity: [u8; 32],
    config: CopyConfig,
    source: Arc<[u8]>,
    display: Arc<[u8]>,
    source_hash: [u8; 32],
    display_hash: [u8; 32],
    completed_source: CompletedSource,
    completed_display: Option<CompletedDisplay>,
    last_operation: Option<CopyOperation>,
}

impl NativeCopyHistory {
    /// Start at an admitted whole-target overwrite rather than inventing a
    /// preceding H image. Disabled ABE and coefficient 128 replace every RGB
    /// byte; the ordinary packet also writes every alpha byte independently.
    /// The actual S, field, packet and Copy sequence still require provenance.
    pub fn from_overwrite(
        attachment: u64,
        source_identity: [u8; 32],
        source: CompletedSource,
        operation: CopyOperation,
        source_rgba: &[u8],
    ) -> io::Result<Self> {
        validate_source(source)?;
        if attachment == 0 || source_identity == [0; 32] {
            return Err(invalid("AA overwrite lacks attachment/source identity"));
        }
        if operation.sequence == 0 || source_stamp(operation) != source {
            return Err(invalid(
                "AA overwrite lacks its admitted Copy/source identity",
            ));
        }
        let display = replacement_pixels(source_rgba, operation.plan, operation.field)?;
        Ok(Self {
            attachment,
            source_identity,
            config: operation.plan.config,
            source: Arc::from(source_rgba),
            display_hash: hash(&display),
            display: Arc::from(display),
            source_hash: hash(source_rgba),
            completed_source: source,
            completed_display: Some(display_stamp(operation)),
            last_operation: Some(operation),
        })
    }

    pub fn from_anchor(
        attachment: u64,
        source_identity: [u8; 32],
        config: CopyConfig,
        source: CompletedSource,
        source_rgba: &[u8],
        display_rgba: &[u8],
    ) -> io::Result<Self> {
        config.validate_ordinary()?;
        validate_source(source)?;
        if attachment == 0 || source_identity == [0; 32] {
            return Err(invalid("AA anchor lacks attachment/source identity"));
        }
        if source_rgba.len() != SOURCE_BYTES || display_rgba.len() != display_bytes(config) {
            return Err(invalid("AA anchor image sizes differ from native S/H"));
        }
        Ok(Self {
            attachment,
            source_identity,
            config,
            source: Arc::from(source_rgba),
            display: Arc::from(display_rgba),
            source_hash: hash(source_rgba),
            display_hash: hash(display_rgba),
            completed_source: source,
            completed_display: None,
            last_operation: None,
        })
    }

    pub fn source_rgba(&self) -> &[u8] {
        &self.source
    }
    pub fn display_rgba(&self) -> &[u8] {
        &self.display
    }
    pub fn completed_source(&self) -> CompletedSource {
        self.completed_source
    }
    pub fn completed_display(&self) -> Option<CompletedDisplay> {
        self.completed_display
    }
    pub fn retained_bytes(&self) -> usize {
        self.source.len() + self.display.len()
    }

    /// A completed admitted Draw, independent of whether the window paints.
    pub fn complete_draw(
        &mut self,
        attachment: u64,
        source: CompletedSource,
        rgba: &[u8],
    ) -> io::Result<()> {
        self.check_attachment(attachment)?;
        validate_source(source)?;
        if source.generation
            != self
                .completed_source
                .generation
                .checked_add(1)
                .ok_or_else(|| invalid("AA source generation overflow"))?
        {
            return Err(invalid("AA Draw generation is duplicated or missing"));
        }
        if rgba.len() != SOURCE_BYTES {
            return Err(invalid("AA Draw is not the native 576x416 RGBA source"));
        }
        let body: Arc<[u8]> = Arc::from(rgba);
        let identity = hash(&body);
        self.source = body;
        self.source_hash = identity;
        self.completed_source = source;
        Ok(())
    }

    pub fn copy(
        &mut self,
        attachment: u64,
        operation: CopyOperation,
    ) -> io::Result<CopyDisposition> {
        self.check_attachment(attachment)?;
        operation.plan.validate()?;
        if self.last_operation == Some(operation) {
            return Ok(CopyDisposition::Duplicate);
        }
        let expected = self
            .completed_display
            .map_or(1, |stamp| stamp.sequence.saturating_add(1));
        if operation.sequence != expected
            || operation.field > 1
            || operation.plan.config != self.config
        {
            return Err(invalid("AA Copy sequence/configuration/field mismatch"));
        }
        if source_stamp(operation) != self.completed_source {
            return Err(invalid("AA Copy names a missing or different completed S"));
        }
        // All validation precedes retained state mutation.
        let next = copy_pixels(&self.source, &self.display, operation.plan, operation.field)?;
        self.display_hash = hash(&next);
        self.display = Arc::from(next);
        self.completed_display = Some(display_stamp(operation));
        self.last_operation = Some(operation);
        Ok(CopyDisposition::Applied)
    }

    pub fn export_cut(&self, owner: &GlobalVisualState) -> io::Result<PortableHistory> {
        validate_owner_cut(
            owner,
            self.config,
            self.completed_display,
            self.last_operation,
        )?;
        Ok(PortableHistory {
            schema: PortableHistory::SCHEMA,
            source_identity: self.source_identity,
            config: self.config,
            completed_source: self.completed_source,
            completed_display: self.completed_display,
            last_operation: self.last_operation,
            cdb_digest: owner_digest(owner),
            source_hash: self.source_hash,
            display_hash: self.display_hash,
            source_rgba: self.source.to_vec(),
            display_rgba: self.display.to_vec(),
        })
    }

    pub fn from_cut(
        attachment: u64,
        expected_source: [u8; 32],
        owner: &GlobalVisualState,
        cut: &PortableHistory,
    ) -> io::Result<Self> {
        if attachment == 0 {
            return Err(invalid("AA restore attachment is zero"));
        }
        cut.validate(expected_source, owner)?;
        Ok(Self {
            attachment,
            source_identity: cut.source_identity,
            config: cut.config,
            source: Arc::from(cut.source_rgba.as_slice()),
            display: Arc::from(cut.display_rgba.as_slice()),
            source_hash: cut.source_hash,
            display_hash: cut.display_hash,
            completed_source: cut.completed_source,
            completed_display: cut.completed_display,
            last_operation: cut.last_operation,
        })
    }

    /// Device-free native future. Transport reattachment changes no pixels,
    /// admitted order, packet descriptor, or next Copy result.
    pub fn future_digest(&self, owner: &GlobalVisualState) -> [u8; 32] {
        let mut digest = lycoris_core::sha256::Sha256::new();
        digest.update(b"lycoris-native-aa-pixel-future-v1\0");
        digest.update(&self.source_identity);
        digest.update(&owner_digest(owner));
        digest.update(&self.source_hash);
        digest.update(&self.display_hash);
        for value in [self.completed_source.generation, self.completed_source.tick] {
            digest.update(&value.to_le_bytes());
        }
        digest.update(&self.completed_source.prepared_identity);
        digest.update(&[u8::from(self.last_operation.is_some())]);
        if let Some(operation) = self.last_operation {
            operation.fold_digest(&mut |word| digest.update(&word.to_le_bytes()));
        }
        digest.finish()
    }

    fn check_attachment(&self, attachment: u64) -> io::Result<()> {
        if attachment != self.attachment {
            Err(invalid("AA operation belongs to another attachment"))
        } else {
            Ok(())
        }
    }
}

/// Exact stated ordinary packet arithmetic. This never clears destination H.
/// GS bilinear shifts UV by half a texel, then uses its four fractional bits;
/// two integer lerps truncate. ALPHA_2=44 blends RGB with arithmetic >>7.
/// TCC=RGB keeps vertex alpha when ABE is enabled; disabled TCC=RGBA copies
/// sampled alpha. GUI opacity belongs to a separate presentation derivative.
pub fn copy_pixels(
    source: &[u8],
    destination: &[u8],
    plan: CopyPlan,
    field: u8,
) -> io::Result<Vec<u8>> {
    ordinary_pixels(source, Some(destination), plan, field)
}

/// The ordinary packet's destination-independent overwrite. The result is a
/// fully written H image, not an arbitrary initial destination or a final PNG.
pub fn replacement_pixels(source: &[u8], plan: CopyPlan, field: u8) -> io::Result<Vec<u8>> {
    plan.validate()?;
    if plan.enabled && plan.coefficient != 128 {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "AA accumulation requires an identified preceding H image",
        ));
    }
    ordinary_pixels(source, None, plan, field)
}

fn ordinary_pixels(
    source: &[u8],
    destination: Option<&[u8]>,
    plan: CopyPlan,
    field: u8,
) -> io::Result<Vec<u8>> {
    plan.validate()?;
    if field > 1
        || source.len() != SOURCE_BYTES
        || destination.is_some_and(|pixels| pixels.len() != display_bytes(plan.config))
    {
        return Err(invalid(
            "AA pixel copy has an invalid field or native image size",
        ));
    }
    let width = usize::from(DISPLAY_WIDTH);
    let height = plan.config.display_height as usize;
    // 1285D4/1285F0: field * 8 * sourceHeight / displayHeight, truncating
    // BEFORE adding it to both UV endpoints. No host half-field offset.
    let field_v = i64::from(field) * 8 * i64::from(DRAW_HEIGHT) / height as i64;
    // Allocation storage is never exposed as native history. Every output
    // byte is assigned by the validated, full-coverage ordinary strips below.
    let mut output = vec![0; display_bytes(plan.config)];
    for y in 0..height {
        let v = field_v + (y as i64 * 16 * i64::from(DRAW_HEIGHT)) / height as i64 - 8;
        let mut strip_at = 0usize;
        for x in 0..width {
            let xy = x as i32 * 16;
            while strip_at + 1 < plan.strips.len() && xy >= plan.strips[strip_at].x1 {
                strip_at += 1;
            }
            let strip = plan.strips[strip_at];
            if xy < strip.x0 || xy >= strip.x1 {
                return Err(invalid(
                    "AA native strips do not cover the destination pixel",
                ));
            }
            let u = i64::from(strip.u0)
                + i64::from(xy - strip.x0) * i64::from(strip.u1 - strip.u0)
                    / i64::from(strip.x1 - strip.x0)
                - 8;
            let sampled = sample(source, u, v);
            let offset = (y * width + x) * 4;
            for channel in 0..3 {
                output[offset + channel] = if plan.enabled && plan.coefficient != 128 {
                    let preceding = destination
                        .ok_or_else(|| invalid("AA accumulation has no preceding H image"))?;
                    crate::overlay::gs_blend(
                        i32::from(sampled[channel]),
                        i32::from(preceding[offset + channel]),
                        i32::from(plan.coefficient),
                        i32::from(preceding[offset + channel]),
                    )
                } else {
                    sampled[channel]
                };
            }
            output[offset + 3] = if plan.enabled {
                plan.coefficient
            } else {
                sampled[3]
            };
        }
    }
    Ok(output)
}

fn sample(source: &[u8], u: i64, v: i64) -> [u8; 4] {
    let (x, fx) = (u.div_euclid(16), u.rem_euclid(16) as u32);
    let (y, fy) = (v.div_euclid(16), v.rem_euclid(16) as u32);
    let texel = |x: i64, y: i64| {
        let x = x.clamp(0, i64::from(DRAW_WIDTH) - 1) as usize;
        let y = y.clamp(0, i64::from(DRAW_HEIGHT) - 1) as usize;
        let offset = (y * usize::from(DRAW_WIDTH) + x) * 4;
        <[u8; 4]>::try_from(&source[offset..offset + 4]).expect("validated ordinary source")
    };
    let taps = [
        texel(x, y),
        texel(x + 1, y),
        texel(x, y + 1),
        texel(x + 1, y + 1),
    ];
    std::array::from_fn(|channel| {
        let top = (u32::from(taps[0][channel]) * (16 - fx) + u32::from(taps[1][channel]) * fx) / 16;
        let bottom =
            (u32::from(taps[2][channel]) * (16 - fx) + u32::from(taps[3][channel]) * fx) / 16;
        ((top * (16 - fy) + bottom * fy) / 16) as u8
    })
}

fn validate_source(source: CompletedSource) -> io::Result<()> {
    if source.generation == 0 || source.prepared_identity == [0; 32] {
        Err(invalid("AA completed source lacks a causal identity"))
    } else {
        Ok(())
    }
}
fn validate_owner_cut(
    owner: &GlobalVisualState,
    config: CopyConfig,
    display: Option<CompletedDisplay>,
    last: Option<CopyOperation>,
) -> io::Result<()> {
    if owner.config != Some(config)
        || owner.copy_serial != display.map_or(0, |display| display.sequence)
        || owner
            .last_queued
            .is_some_and(|operation| Some(operation) != last)
    {
        return Err(invalid(
            "AA history is not drained through the CPU owner's Copy cut",
        ));
    }
    Ok(())
}
fn source_stamp(operation: CopyOperation) -> CompletedSource {
    CompletedSource {
        generation: operation.source_generation,
        tick: operation.source_tick,
        prepared_identity: operation.prepared_identity,
    }
}
fn display_stamp(operation: CopyOperation) -> CompletedDisplay {
    CompletedDisplay {
        sequence: operation.sequence,
        source: source_stamp(operation),
        plan_generation: operation.plan.generation,
        plan_bank: operation.plan.packet_bank,
        field: operation.field,
    }
}
fn display_bytes(config: CopyConfig) -> usize {
    usize::from(DISPLAY_WIDTH) * config.display_height as usize * 4
}
fn owner_digest(owner: &GlobalVisualState) -> [u8; 32] {
    let mut digest = lycoris_core::sha256::Sha256::new();
    digest.update(b"lycoris-native-aa-cdb-cut-v1\0");
    owner.fold_digest(|word| digest.update(&word.to_le_bytes()));
    digest.finish()
}
fn hash(bytes: &[u8]) -> [u8; 32] {
    let mut digest = lycoris_core::sha256::Sha256::new();
    digest.update(bytes);
    digest.finish()
}
fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
#[path = "../tests/unit/antialias_copy/tests.rs"]
mod tests;
