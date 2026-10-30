//! Retained Command68 AA stores and the ordinary CDB copy packet compiler.
//!
//! USA Command68 2D79F0 writes CDB+3E6C/+3E70 and requests MainLoop's
//! next rebuild. The stores are distinct from the built packet. MainLoop
//! queues the OLD packet at 2B5358 before rebuilding at 2B5374.
//!
//! The ordinary host renderer consumes the compiled AA coefficient at its own
//! full-resolution progressive picture boundary. It does not generate native
//! video events from Runs. The explicit virtual GS reference path separately
//! supplies accepted Draw/VSync ordering and retains its console S/H targets.
use crate::commands::DecodedCommand;
use std::io;

pub mod persistence;

pub const DRAW_WIDTH: u16 = 576;
pub const DRAW_HEIGHT: u16 = 416;
pub const DISPLAY_WIDTH: u16 = 640;
pub const COPY_STRIPS: usize = 18;
/// Provider identity: exact USA Main/step0 qualification plus ordinary virtual
/// GS v1 event semantics. This is deliberately separate from hardware FIELD.
pub const ORDINARY_USA_VIRTUAL_GS: [u8; 32] = *b"USA ordinary virtual GS v1      ";
/// Host display derivative of the same source-qualified AA packet compiler.
/// This identity grants CPU MainLoop/SC68 consumption, never virtual GS events,
/// console-sized targets, interlace, or native FIFO ownership.
pub const ORDINARY_USA_HOST_AA: [u8; 32] = *b"USA host AA MainLoop v1         ";
/// Exact USA Main/step0 proof for CPU CPersistence initialization. It grants
/// no AA configuration, video event, Copy, or display-history ownership.
pub const ORDINARY_USA_PERSISTENCE: [u8; 32] = *b"USA CPersistence MainLoop v1    ";

/// CPU CSystem/CDB dimensions, independent from the optional AA copy owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NativeDimensions {
    pub draw: [u16; 2],
    pub display: [u16; 2],
    pub progressive: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CopyConfig {
    pub antialias_buffer: bool,
    pub progressive: bool,
    pub draw_width: i16,
    pub draw_height: i16,
    pub display_width: i16,
    pub display_height: i16,
    /// The ordinary source format is PSMCT32 (0).
    pub source_psm: u8,
}

impl CopyConfig {
    pub const fn ordinary(progressive: bool) -> Self {
        Self {
            antialias_buffer: true,
            progressive,
            draw_width: DRAW_WIDTH as i16,
            draw_height: DRAW_HEIGHT as i16,
            display_width: DISPLAY_WIDTH as i16,
            display_height: if progressive { 448 } else { 224 },
            source_psm: 0,
        }
    }

    pub fn builds(self) -> bool {
        self.antialias_buffer && self.draw_width > 0 && self.draw_height > 0
    }

    pub fn validate_ordinary(self) -> io::Result<()> {
        if self != Self::ordinary(self.progressive) {
            return Err(unsupported(
                "AA copy configuration is outside ordinary PSMCT32 576x416 -> 640x224/448",
            ));
        }
        Ok(())
    }

    fn fold(self, word: &mut dyn FnMut(u32)) {
        word(u32::from(self.antialias_buffer));
        word(u32::from(self.progressive));
        for value in [
            self.draw_width,
            self.draw_height,
            self.display_width,
            self.display_height,
        ] {
            word(value as u16 as u32);
        }
        word(u32::from(self.source_psm));
    }
}

/// Exact GS12.4 XY and UV endpoints, relative to XYOFFSET. UV is not a
/// uniform whole-target rescale: each 32-texel strip has its own XY slope.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CopyStrip {
    pub x0: i32,
    pub x1: i32,
    pub u0: i32,
    pub u1: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CopyPlan {
    pub generation: u64,
    pub packet_bank: u8,
    pub config: CopyConfig,
    pub enabled: bool,
    pub blend_bits: u32,
    pub coefficient: u8,
    pub strips: [CopyStrip; COPY_STRIPS],
}

impl CopyPlan {
    pub fn compile(
        config: CopyConfig,
        blend_bits: u32,
        generation: u64,
        packet_bank: u8,
    ) -> io::Result<Self> {
        config.validate_ordinary()?;
        if generation == 0 || packet_bank > 1 {
            return Err(invalid("AA copy plan has an invalid generation/bank"));
        }
        // MakeAntialiasPrimitive127B58..127B88 converts cvt.w.s(128 * +3E70)
        // for every bit pattern; MakeCopyPrimitive12862C shifts it into the
        // RGBAQ alpha byte, so only its low byte reaches the packet.
        let coefficient = persistence::ee_word(persistence::ee_mul(
            128.0,
            persistence::ee_value(blend_bits),
        )) as u8;
        let origin = (2048 - i32::from(config.display_width) / 2) * 16;
        // 128404/420 computes (512 * displayWidth) / sourceWidth; each
        // 1288B4/128A7C add.s advances the ABSOLUTE XY before cvt.w.s.
        // EE arithmetic rounds toward zero. Integer endpoints must retain
        // that repeated rounding, not multiply the strip ordinal in f64.
        let step = positive_rtz(
            f64::from(512 * i32::from(config.display_width)) / f64::from(config.draw_width),
        );
        let mut at = origin as f32;
        let strips = std::array::from_fn(|index| {
            let end = positive_rtz(f64::from(at) + f64::from(step));
            let strip = CopyStrip {
                x0: at.trunc() as i32 - origin,
                x1: end.trunc() as i32 - origin,
                u0: index as i32 * 32 * 16,
                u1: (index as i32 + 1) * 32 * 16,
            };
            at = end;
            strip
        });
        Ok(Self {
            generation,
            packet_bank,
            config,
            enabled: ee_nonzero(blend_bits),
            blend_bits,
            coefficient,
            strips,
        })
    }

    /// Reject forged/stale packet arithmetic before touching retained pixels.
    pub fn validate(self) -> io::Result<()> {
        if self
            != Self::compile(
                self.config,
                self.blend_bits,
                self.generation,
                self.packet_bank,
            )?
        {
            return Err(invalid(
                "AA copy plan does not match its raw native descriptor",
            ));
        }
        Ok(())
    }

    pub fn fold_digest(self, word: &mut dyn FnMut(u32)) {
        fold_u64(self.generation, word);
        word(u32::from(self.packet_bank));
        self.config.fold(word);
        word(u32::from(self.enabled));
        word(self.blend_bits);
        word(u32::from(self.coefficient));
        for strip in self.strips {
            for value in [strip.x0, strip.x1, strip.u0, strip.u1] {
                word(value as u32);
            }
        }
    }
}

fn positive_rtz(value: f64) -> f32 {
    let nearest = value as f32;
    if f64::from(nearest) > value {
        f32::from_bits(nearest.to_bits() - 1)
    } else {
        nearest
    }
}

/// An explicitly admitted ordinary Swap, not a world-tick or host-paint
/// approximation. Painting completion and primary-copy gates are the input
/// adapter's responsibility. Progressive native Swap forces field zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SwapAdmission {
    pub event_serial: u64,
    pub source_generation: u64,
    pub source_tick: u64,
    pub prepared_identity: [u8; 32],
    pub native_field: u8,
    pub queue_primary: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CopyOperation {
    pub sequence: u64,
    pub source_generation: u64,
    pub source_tick: u64,
    pub prepared_identity: [u8; 32],
    pub plan: CopyPlan,
    pub field: u8,
}

impl CopyOperation {
    pub fn fold_digest(self, word: &mut dyn FnMut(u32)) {
        for value in [self.sequence, self.source_generation, self.source_tick] {
            fold_u64(value, word);
        }
        for bytes in self.prepared_identity.as_chunks::<4>().0 {
            word(u32::from_le_bytes(*bytes));
        }
        self.plan.fold_digest(word);
        word(u32::from(self.field));
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RebuildResult {
    NotRequested,
    NoBuffer,
    Built { generation: u64, bank: u8 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VisualBoundary {
    pub queued: Option<CopyOperation>,
    pub rebuilt: RebuildResult,
}

/// CPU MainLoop transition, before OnPaint and the task callback. The old
/// packet is a retained descriptor; receiving this header alone grants no
/// Copy. The admitted video owner still names the completed S and FIELD.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MainLoopPlan {
    pub serial: u64,
    pub swap_plan: Option<CopyPlan>,
    pub rebuilt: RebuildResult,
}

/// CPU state only. Native S/H pixels belong to the admitted copy consumer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GlobalVisualState {
    pub blend_bits: u32,
    pub enabled: bool,
    pub rebuild_requested: bool,
    pub writer_serial: u64,
    pub build_serial: u64,
    pub event_serial: u64,
    pub copy_serial: u64,
    pub config: Option<CopyConfig>,
    pub active_bank: u8,
    pub plans: [Option<CopyPlan>; 2],
    pub last_queued: Option<CopyOperation>,
    pub main_loop_serial: u64,
    pub main_loop: Option<MainLoopPlan>,
    pub video_provider: Option<[u8; 32]>,
    pub persistence: Option<persistence::PersistenceState>,
    /// MainLoop serial of the latest SystemParaCode_001 video-mode store,
    /// whose SetProgressiveMode calls sceGsResetGraph (USA 124174/124194)
    /// before InitializeDB(true) deletes this CDB (2B5B30). Its S/H owner
    /// starts again in the new mode.
    pub reset_graph: Option<u64>,
}

impl GlobalVisualState {
    /// USA ordinary MainLoop2B5AF0 writes global37F130=1 before gameplay.
    /// It is independent from installing an optional GPU/video provider.
    pub fn renderer_constructor_flags(&self) -> u8 {
        crate::animation_colour::renderer_constructor_flags(
            self.persistence
                .as_ref()
                .is_none_or(|state| state.alpha_cap_enabled),
        )
    }

    pub fn is_pristine(&self) -> bool {
        self == &Self::default()
    }

    pub fn source_qualified_video(&self) -> bool {
        self.video_provider == Some(ORDINARY_USA_VIRTUAL_GS)
            && self
                .config
                .is_some_and(|config| config.validate_ordinary().is_ok())
    }

    pub fn source_qualified_host_aa(&self) -> bool {
        self.video_provider == Some(ORDINARY_USA_HOST_AA)
            && self
                .config
                .is_some_and(|config| config.validate_ordinary().is_ok())
    }

    pub fn source_qualified_aa(&self) -> bool {
        self.source_qualified_host_aa() || self.source_qualified_video()
    }

    pub fn source_qualified_persistence(&self) -> bool {
        self.persistence.is_some()
    }

    /// The exact MainLoop receipt also qualifies InitializeDB2B5B00. The
    /// CSystem ctor1244F8 starts progressive=false; InitializeDB2B5BA4 uses
    /// .9/1.85 AA scales, then2B5CA8/CC8 supplies640x224 draw/display.
    /// MakeAntialiasRect126A1C/4C rounds the draw buffer to576x416. Explicit
    /// SetProgressive124150 doubles only the display height129AB0..CC.
    /// Reading these defaults does not install AA packets or video events.
    pub fn native_dimensions(&self) -> Option<NativeDimensions> {
        if !self.source_qualified_persistence() {
            return None;
        }
        let config = self.config.unwrap_or_else(|| CopyConfig::ordinary(false));
        config.validate_ordinary().ok()?;
        Some(NativeDimensions {
            draw: [config.draw_width as u16, config.draw_height as u16],
            display: [config.display_width as u16, config.display_height as u16],
            progressive: config.progressive,
        })
    }

    /// MainLoop2B5A40 initializes CPersistence once before native gameplay.
    /// A later field/title task or virtual-video admission preserves its stores.
    pub fn install_persistence_main_loop(&mut self, identity: [u8; 32]) -> io::Result<bool> {
        if identity != ORDINARY_USA_PERSISTENCE {
            return Err(unsupported(
                "CPersistence MainLoop has no matching USA source proof",
            ));
        }
        if self.persistence.is_some() {
            return Ok(false);
        }
        self.persistence = Some(persistence::PersistenceState::ordinary_main_loop());
        Ok(true)
    }

    /// The previous MainLoop painted its list after its scripts ran
    /// (MakePaintingListSub1F1C08), so its PrepareForRendering has replaced
    /// CPersistence+120 before the next Run's scripts.
    pub fn finish_persistence_painting(&mut self) {
        if let Some(state) = self.persistence.as_mut() {
            state.painted();
        }
    }

    /// Ordinary source startup proves the native packet compiler while keeping
    /// the host resolution/presentation scheduler. The source receipt is the
    /// same Main/step0 proof; the distinct consumer identity prevents it from
    /// accidentally opting every field/title picture into console video.
    pub fn install_host_aa(&mut self, identity: [u8; 32]) -> io::Result<bool> {
        if identity != ORDINARY_USA_VIRTUAL_GS {
            return Err(unsupported(
                "host AA MainLoop has no matching USA source proof",
            ));
        }
        if self.source_qualified_aa() {
            return Ok(false);
        }
        let mut candidate = self.clone();
        candidate.install_config(CopyConfig::ordinary(false))?;
        candidate.video_provider = Some(ORDINARY_USA_HOST_AA);
        candidate.install_persistence_main_loop(ORDINARY_USA_PERSISTENCE)?;
        *self = candidate;
        Ok(true)
    }

    pub fn install_virtual_gs(&mut self, identity: [u8; 32]) -> io::Result<()> {
        if identity != ORDINARY_USA_VIRTUAL_GS {
            return Err(unsupported(
                "ordinary video provider has no matching USA source proof",
            ));
        }
        if self.source_qualified_video() {
            return Ok(());
        }
        let mut candidate = self.clone();
        if candidate.source_qualified_host_aa() {
            // configure_native_visual is an explicit pre-Run reference mode.
            // Promoting it after host history has advanced would discard a
            // different display owner, so it cannot happen implicitly.
            if candidate.main_loop_serial != 0
                || candidate.event_serial != 0
                || candidate.copy_serial != 0
            {
                return Err(invalid("native video opt-in requires the pre-Run AA owner"));
            }
        } else {
            candidate.install_config(CopyConfig::ordinary(false))?;
        }
        candidate.video_provider = Some(identity);
        candidate.install_persistence_main_loop(ORDINARY_USA_PERSISTENCE)?;
        *self = candidate;
        Ok(())
    }

    /// SetProgressive124150 before the first Run, as the game's own
    /// progressive-scan boot choice: the same 576x416 draw, a 640x448 display
    /// copied whole every VSync (field zero) instead of alternating 224-line
    /// fields.
    pub fn set_progressive_pre_run(&mut self) -> io::Result<()> {
        if self.main_loop_serial != 0 || self.event_serial != 0 || self.copy_serial != 0 {
            return Err(invalid("progressive video requires the pre-Run AA owner"));
        }
        let mut candidate = self.clone();
        candidate.config = None;
        candidate.plans = [None; 2];
        candidate.install_config(CopyConfig::ordinary(true))?;
        *self = candidate;
        Ok(())
    }

    /// SystemParaCode_001 USA276D20's store: SetDispMask(false,false) 276D48,
    /// CBios::SetProgressiveMode 124150 (CBios+11484), then InitializeDB(true)
    /// 2B5B00 deletes and rebuilds CDB with the ordinary 576x416 draw and the
    /// mode's display height. The CDB constructor zeroes the AA enable +3E6C
    /// (12A3EC), InitializeDB zeroes the packet bank +3C7C (2B5B98) and
    /// MakeAntialiasBuffer 2B5D38 compiles bank 0 at once. MakeAntialiasPrimitive
    /// 127B84 hands that zero enable to the Copy, so the unwritten +3E70 is
    /// never blended until Command68 stores both: the merged store is zero.
    /// CPersistence::Init 2B5E00 and InitializePersist 2B5A40 restart the
    /// persistence stores. The sceGsResetGraph (124174/124194) before it is
    /// recorded for the video owner, which rebuilds its S/H in the new mode.
    pub fn initialize_db(&mut self, progressive: bool) -> io::Result<()> {
        if self.native_dimensions().is_none() {
            return Err(unsupported(
                "InitializeDB has no source-qualified CDB owner",
            ));
        }
        let config = CopyConfig::ordinary(progressive);
        let generation = self
            .build_serial
            .checked_add(1)
            .ok_or_else(|| invalid("AA build serial overflow"))?;
        let mut candidate = self.clone();
        candidate.blend_bits = 0;
        candidate.enabled = false;
        candidate.config = Some(config);
        candidate.active_bank = 0;
        candidate.plans = [Some(CopyPlan::compile(config, 0, generation, 0)?), None];
        candidate.build_serial = generation;
        // 276D5C: SetProgressiveMode resets the GS for this MainLoop's Run.
        candidate.reset_graph = Some(self.main_loop_serial);
        let mut restarted = persistence::PersistenceState::ordinary_main_loop();
        // InitializePersist 2B5A40 rewrites only the MainLoop words: the
        // +96/+98/+99 switches and +9E count, both coefficients, the warp
        // quad and RGBAs, row 0 (+B8/+DC/+FC) and +128; Init208C04 rewrites
        // +124. The +9A capture switch (Command_68 2D7D34), rows 1..7, +120
        // and the +12C CPrimitive pointer keep what scripts stored.
        if let Some(previous) = self.persistence {
            restarted.capture = previous.capture;
            restarted.layer_rgba[1..].copy_from_slice(&previous.layer_rgba[1..]);
            restarted.layer_offsets[1..].copy_from_slice(&previous.layer_offsets[1..]);
            restarted.tail_rows[0] = previous.tail_rows[0];
            restarted.tail_rows[3] = previous.tail_rows[3];
            // 2B5ADC clears +97: the next painted frame initialises again.
            restarted.restarts = previous
                .restarts
                .checked_add(1)
                .ok_or_else(|| invalid("CPersistence restart count overflow"))?;
        }
        // InitializePersist sets +96, so the next paint dereferences a
        // script-written +12C (207458).
        restarted.compile(true, 0x61)?;
        candidate.persistence = Some(restarted);
        *self = candidate;
        Ok(())
    }

    /// USA Command68 2D7A00..2D7A54 stores the AA word first and advances the
    /// cursor eight bytes; the second word is skipped unread. CPersistence
    /// follows (2D7A58..2D7D74); a zero control word selects no reads or
    /// writes. A refused CPersistence remainder (no installed owner, rows
    /// past the object, a painted script pointer or spilled XYZ2) errors
    /// after the AA store, which the console has already made by then.
    pub fn command(&mut self, command: &DecodedCommand, flags_174: &mut u8) -> io::Result<bool> {
        if command.opcode != 0x68 {
            return Err(invalid("global visual owner received another opcode"));
        }
        let mut changed = false;
        let mut cursor = 0;
        if command.argument & 1 != 0 {
            let bits = command.word(0)?;
            self.store(bits, flags_174)?;
            changed = true;
            cursor = 2;
        }
        if command.argument & 2 == 0 || command_persistence_is_noop(command) {
            return Ok(changed);
        }
        let mut candidate = self
            .persistence
            .ok_or_else(|| unsupported("Command68 CPersistence owner is not installed"))?;
        changed |= candidate.command(
            command
                .operands
                .get(cursor..)
                .ok_or_else(|| invalid("CPersistence control cursor is missing"))?,
        )?;
        // The stores take any bit pattern; this checks only what this
        // frame's PrepareForRendering would read. +97 is set from the first
        // painted frame on (207680), so the warp sprite counts as drawn.
        // Draw compiles separately with the real TEX1.
        candidate.compile(true, 0x61)?;
        self.persistence = Some(candidate);
        Ok(changed)
    }

    fn store(&mut self, bits: u32, flags_174: &mut u8) -> io::Result<()> {
        let serial = self
            .writer_serial
            .checked_add(1)
            .ok_or_else(|| invalid("AA writer serial overflow"))?;
        self.blend_bits = bits;
        self.enabled = ee_nonzero(bits); // 2D7A10 c.eq.s against zero.
        self.rebuild_requested = true;
        self.writer_serial = serial;
        *flags_174 |= 2; // 2D7A48..64 and ResetParameter preserve busy bit0.
        Ok(())
    }

    /// Actual ResetParameter AA stores at 2B49E0/+4 and request at +8..F8.
    /// A readiness assertion does not call this method implicitly.
    pub fn reset_parameter(&mut self, flags_174: &mut u8) -> io::Result<()> {
        self.store(0, flags_174)
    }

    /// Explicit CDB construction/configuration seam. This is not called by
    /// normal game admission until its native video configuration is proved.
    pub fn install_config(&mut self, config: CopyConfig) -> io::Result<()> {
        if self.config.is_some() || self.event_serial != 0 {
            return Err(invalid("AA copy configuration requires a fresh owner"));
        }
        let initial = if config.builds() {
            Some(CopyPlan::compile(config, self.blend_bits, 1, 0)?)
        } else {
            None
        };
        self.config = Some(config);
        self.plans[0] = initial;
        self.build_serial = u64::from(initial.is_some());
        Ok(())
    }

    /// Source order 2B5358 -> 2B5374 -> 2B5454 -> 2B5474. Native Swap
    /// selects the old active packet before a requested rebuild changes the
    /// bank. This CPU hook performs no Draw, Copy, VSync or painting admission.
    pub fn begin_main_loop(&mut self, flags_174: &mut u8) -> io::Result<MainLoopPlan> {
        let config = self
            .config
            .ok_or_else(|| invalid("AA MainLoop has no configuration"))?;
        config.validate_ordinary()?;
        let serial = self
            .main_loop_serial
            .checked_add(1)
            .ok_or_else(|| invalid("AA MainLoop serial overflow"))?;
        let mut candidate = self.clone();
        let swap_plan = candidate.plans[usize::from(candidate.active_bank)];
        if let Some(plan) = swap_plan {
            plan.validate()?;
        }
        let requested = candidate.rebuild_requested || *flags_174 & 2 != 0;
        let rebuilt = if !requested {
            RebuildResult::NotRequested
        } else if config.builds() {
            let generation = candidate
                .build_serial
                .checked_add(1)
                .ok_or_else(|| invalid("AA build serial overflow"))?;
            let bank = candidate.active_bank ^ 1;
            let plan = CopyPlan::compile(config, candidate.blend_bits, generation, bank)?;
            candidate.plans[usize::from(bank)] = Some(plan);
            candidate.active_bank = bank;
            candidate.build_serial = generation;
            RebuildResult::Built { generation, bank }
        } else {
            RebuildResult::NoBuffer
        };
        let result = MainLoopPlan {
            serial,
            swap_plan,
            rebuilt,
        };
        candidate.main_loop_serial = serial;
        candidate.main_loop = Some(result);
        candidate.rebuild_requested = false;
        *self = candidate;
        if requested {
            *flags_174 &= !2;
        }
        Ok(result)
    }

    /// Swap OLD active packet, then MakeAntialiasBuffer and clear only app
    /// request bit1. This runs on an admitted MainLoop phase, not Task pause.
    pub fn main_loop_swap(
        &mut self,
        admission: SwapAdmission,
        flags_174: &mut u8,
    ) -> io::Result<VisualBoundary> {
        if admission.event_serial
            != self
                .event_serial
                .checked_add(1)
                .ok_or_else(|| invalid("AA event serial overflow"))?
            || admission.native_field > 1
        {
            return Err(invalid(
                "AA video event is duplicated, missing or has an invalid field",
            ));
        }
        if self.config.is_some_and(|config| !config.progressive) {
            return Err(unsupported(
                "interlaced Swap/AutoDisp admission needs native VSync/FinishPainting evidence",
            ));
        }
        let mut candidate = self.clone();
        let queued = if admission.queue_primary {
            let plan = candidate.plans[usize::from(candidate.active_bank)]
                .ok_or_else(|| unsupported("AA Swap has no compiled ordinary packet"))?;
            if admission.source_generation == 0 || admission.prepared_identity == [0; 32] {
                return Err(invalid("AA Swap has no completed source identity"));
            }
            candidate.copy_serial = candidate
                .copy_serial
                .checked_add(1)
                .ok_or_else(|| invalid("AA copy serial overflow"))?;
            Some(CopyOperation {
                sequence: candidate.copy_serial,
                source_generation: admission.source_generation,
                source_tick: admission.source_tick,
                prepared_identity: admission.prepared_identity,
                plan,
                field: 0,
            })
        } else {
            None
        };
        let requested = candidate.rebuild_requested || *flags_174 & 2 != 0;
        let rebuilt = if !requested {
            RebuildResult::NotRequested
        } else if let Some(config) = candidate.config.filter(|config| config.builds()) {
            let generation = candidate
                .build_serial
                .checked_add(1)
                .ok_or_else(|| invalid("AA build serial overflow"))?;
            let bank = candidate.active_bank ^ 1;
            let plan = CopyPlan::compile(config, candidate.blend_bits, generation, bank)?;
            candidate.plans[usize::from(bank)] = Some(plan);
            candidate.active_bank = bank;
            candidate.build_serial = generation;
            RebuildResult::Built { generation, bank }
        } else {
            RebuildResult::NoBuffer
        };
        candidate.event_serial = admission.event_serial;
        candidate.last_queued = queued;
        candidate.rebuild_requested = false;
        *self = candidate;
        if requested {
            *flags_174 &= !2;
        }
        Ok(VisualBoundary { queued, rebuilt })
    }

    pub fn fold_digest(&self, mut word: impl FnMut(u32)) {
        for value in [
            self.blend_bits,
            u32::from(self.enabled),
            u32::from(self.rebuild_requested),
        ] {
            word(value);
        }
        for value in [
            self.writer_serial,
            self.build_serial,
            self.event_serial,
            self.copy_serial,
        ] {
            fold_u64(value, &mut word);
        }
        word(u32::from(self.active_bank));
        word(u32::from(self.config.is_some()));
        if let Some(config) = self.config {
            config.fold(&mut word);
        }
        for plan in self.plans {
            word(u32::from(plan.is_some()));
            if let Some(plan) = plan {
                plan.fold_digest(&mut word);
            }
        }
        word(u32::from(self.last_queued.is_some()));
        if let Some(queued) = self.last_queued {
            queued.fold_digest(&mut word);
        }
        if self.main_loop_serial != 0 || self.main_loop.is_some() {
            word(0x4d4c_4141);
            fold_u64(self.main_loop_serial, &mut word);
            word(u32::from(self.main_loop.is_some()));
            if let Some(phase) = self.main_loop {
                fold_u64(phase.serial, &mut word);
                word(u32::from(phase.swap_plan.is_some()));
                if let Some(plan) = phase.swap_plan {
                    plan.fold_digest(&mut word);
                }
                match phase.rebuilt {
                    RebuildResult::NotRequested => word(0),
                    RebuildResult::NoBuffer => word(1),
                    RebuildResult::Built { generation, bank } => {
                        word(2);
                        fold_u64(generation, &mut word);
                        word(u32::from(bank));
                    }
                }
            }
        }
        if let Some(provider) = self.video_provider {
            word(0x5647_5331);
            for bytes in provider.as_chunks::<4>().0 {
                word(u32::from_le_bytes(*bytes));
            }
        }
        if let Some(persistence) = self.persistence {
            word(0x5052_5354);
            persistence.fold_digest(&mut word);
        }
        if let Some(main_loop) = self.reset_graph {
            word(0x5253_4752);
            fold_u64(main_loop, &mut word);
        }
    }
}

impl super::World {
    /// Bootstrap admission, after the source-backed application task starts.
    /// InitializeDB2B5D38 qualifies the AA packet compiler before Command68.
    /// Ordinary play consumes those packets at host resolution; native S/H
    /// video events remain an explicit reference-mode opt-in. Separate receipts
    /// keep a persistence-only provider from granting either AA consumer.
    pub(crate) fn install_native_persistence_main_loop(
        &mut self,
        assets: &dyn super::EventAssets,
    ) -> io::Result<bool> {
        if !self.application.installed {
            return Ok(false);
        }
        self.install_source_visual_main_loop(assets)
    }

    /// The isolated seeded event entry has a MainLoop but no field/title
    /// process task. Admit only the provider's original Main/step0 receipts;
    /// display capabilities do not register or start an application task.
    pub(crate) fn install_source_visual_main_loop(
        &mut self,
        assets: &dyn super::EventAssets,
    ) -> io::Result<bool> {
        let mut candidate = self.global_visual.clone();
        let mut installed = false;
        if let Some(identity) = assets.persistence_main_loop_identity() {
            installed |= candidate.install_persistence_main_loop(identity)?;
        }
        if let Some(identity) = assets.native_video_main_loop_identity() {
            installed |= candidate.install_host_aa(identity)?;
        }
        self.global_visual = candidate;
        Ok(installed)
    }
}

/// The CPersistence control follows the AA handler's eight-byte cursor
/// advance. Trailing operands are unread when every control selector is zero.
pub(crate) fn command_persistence_is_noop(command: &DecodedCommand) -> bool {
    command.opcode == 0x68
        && command.argument & 2 != 0
        && command
            .operands
            .get(if command.argument & 1 != 0 { 2 } else { 0 })
            == Some(&0)
}

/// EE c.eq.s reads exponent-zero patterns (zeros and denormals) as zero.
fn ee_nonzero(bits: u32) -> bool {
    bits & 0x7f80_0000 != 0
}

fn fold_u64(value: u64, word: &mut dyn FnMut(u32)) {
    word(value as u32);
    word((value >> 32) as u32);
}
fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
fn unsupported(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, message)
}

#[cfg(test)]
#[path = "../../tests/unit/world/global_visual/tests.rs"]
mod tests;
