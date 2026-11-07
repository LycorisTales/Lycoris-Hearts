//! Primary raw-RBAD state, native Command4C results and source-qualified phases.
//! This module never prepares sources or substitutes displayed-map identity.

#[cfg(test)]
mod world_integration_tests {
    use super::*;
    use crate::{
        accuracy::AccuracyPolicy,
        background::BackgroundSlot,
        checkpoint::WorldState,
        commands::request::{BackgroundCommand, RequestOrigin},
        flags::EventFlags,
        interpreter::Interpreter,
        rng::EngineRandom,
        script::Cursor,
        world::{EventAssets, PlaybackPolicy, World, WorldHost},
    };
    use lycoris_core::{DiskIndex, GameBuild};

    struct FixtureAssets {
        rbad: PreparedRbad,
        script: Arc<[u8]>,
        seen: Vec<EnvironmentPhases>,
    }
    impl EventAssets for FixtureAssets {
        fn event_script(&mut self, _: i32, _: u32) -> io::Result<Option<Arc<[u8]>>> {
            Ok(Some(self.script.clone()))
        }
        fn prepared_background_rbad(&mut self, _: u32) -> io::Result<Option<PreparedRbad>> {
            Ok(Some(self.rbad.clone()))
        }
        fn admit_background_environment(
            &mut self,
            _: u32,
            phases: EnvironmentPhases,
            _: bool,
        ) -> io::Result<()> {
            // Explicit synthetic no-flare/controller fixture. Actual SAF output
            // qualification lives in the SourceAssets/render fixture gates.
            self.seen.push(phases);
            Ok(())
        }
    }
    fn actual_header_metadata(map: u32) -> PreparedRbad {
        let (length, hash) = match map {
            163 => (
                208,
                "d02c023af762f18b51c3ad6529f8eee1827dcbefaede5f3577214cfbee9689ed",
            ),
            754 => (
                168,
                "e3c142933b8071354b9066d8bb72aee7a8ec4fefd6950afb99283acc5b9369b4",
            ),
            _ => unreachable!(),
        };
        let sha256 =
            std::array::from_fn(|i| u8::from_str_radix(&hash[i * 2..i * 2 + 2], 16).unwrap());
        PreparedRbad::Present(Arc::new(RbadSource {
            sha256,
            byte_len: length,
            initial_scratch: 0,
            flags_30: 0,
        }))
    }
    fn native_resource(map: u32) -> MapResource {
        MapResource {
            map,
            serial: 17,
            disk: Some(DiskIndex(map + 206)),
        }
    }
    fn fixture_world(map: u32, rbad: PreparedRbad) -> io::Result<(World, FixtureAssets)> {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        world.policy.accuracy = AccuracyPolicy::Strict;
        let resource = native_resource(map);
        world.map.slots = BackgroundSlots::from_slots(std::array::from_fn(|i| BackgroundSlot {
            map: if i == 0 { map as u16 } else { 0 },
            status: if i == 0 { 0x40 } else { 0 },
            flags: 0,
            resource: (i == 0).then_some(resource),
        }));
        world.map.displayed = Some(map);
        let mut assets = FixtureAssets {
            rbad,
            script: Arc::from([]),
            seen: Vec::new(),
        };
        world.attach_background_global_primary(&mut assets, false)?;
        Ok((world, assets))
    }
    fn request(offset: usize, words: Vec<u32>) -> BackgroundCommand {
        BackgroundCommand {
            origin: RequestOrigin {
                tick: 1,
                slot: 0,
                mode: 1,
                script: 0,
            },
            command: DecodedCommand {
                offset,
                header: 0x8000_004c | ((words.len() as u32) << 8),
                opcode: 0x4c,
                argument: 0,
                operand_count: words.len() as u8,
                keep_going: true,
                operands: words,
            },
        }
    }
    #[test]
    fn exact_163_and_754_command_pairs_keep_native_results_in_interpreter_trace() -> io::Result<()>
    {
        for (map, offset, fallback) in [(163, 304, 388u32), (754, 448, 503)] {
            for present in [false, true] {
                let rbad = if present {
                    actual_header_metadata(map)
                } else {
                    PreparedRbad::Absent
                };
                let (mut world, mut assets) = fixture_world(map, rbad)?;
                // Synthetic EVD carrier, embedding unchanged actual command
                // words at their original byte offsets. It is not the full
                // source event and does not claim the omitted prefix ran.
                let mut bytes = vec![0u8; offset + 28];
                bytes[..4].copy_from_slice(&0x0144_5645u32.to_le_bytes());
                let words = [0x8000_024c, 4, 0, 0x8000_024c, 8, fallback, 0];
                for (index, word) in words.into_iter().enumerate() {
                    bytes[offset + index * 4..offset + index * 4 + 4]
                        .copy_from_slice(&word.to_le_bytes());
                }
                assets.script = bytes.into();
                let mut interpreter =
                    Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1));
                interpreter.context.build = GameBuild::Usa;
                let mut host = WorldHost {
                    world: &mut world,
                    assets: &mut assets,
                };
                interpreter.set_script_number(&mut host, 1, 0, 0, 0, 0.0)?;
                interpreter.slot_mut(0).unwrap().cursor = Cursor(Some(offset));
                interpreter.run(&mut host)?;
                let rows: Vec<_> = interpreter
                    .trace()
                    .iter()
                    .filter(|r| r.opcode == 0x4c)
                    .collect();
                assert_eq!(rows.len(), 2);
                assert_eq!(
                    rows.iter().map(|r| r.offset).collect::<Vec<_>>(),
                    [offset, offset + 12]
                );
                assert!(
                    rows.iter()
                        .all(|row| row.result == if present { 0 } else { -1 })
                );
                assert_eq!(
                    world.application.battle_fallback_map,
                    if present { fallback as u16 } else { 0 }
                );
                assert_eq!(assets.seen.len(), present as usize);
            }
        }
        Ok(())
    }
    #[test]
    fn primary_admission_ignores_displayed_secondary_and_unknown_is_a_named_fault() -> io::Result<()>
    {
        let (mut world, mut assets) = fixture_world(754, actual_header_metadata(754))?;
        world.map.slots.swap(0, 1);
        let seen = world.stats.requests_seen;
        assert_eq!(
            world.background_global_command(&mut assets, request(448, vec![]))?,
            -1
        );
        assert_eq!(world.stats.requests_seen, seen + 1);
        assert_eq!(world.application.battle_fallback_map, 0);
        world.map.slots.swap(0, 1);
        world.map.background_globals.clear();
        let error = world
            .background_global_command(&mut assets, request(448, vec![4, 0]))
            .unwrap_err();
        assert!(error.to_string().contains("CB10c"));
        assert!(world.map.background_globals.is_empty());
        Ok(())
    }
    #[test]
    fn world_checkpoint_rebind_preserves_full_scratch_phase_fallback_and_forward_inputs()
    -> io::Result<()> {
        let (mut world, mut assets) = fixture_world(754, actual_header_metadata(754))?;
        world.background_global_command(&mut assets, request(448, vec![4, u32::MAX]))?;
        world.background_global_command(&mut assets, request(460, vec![8, 503]))?;
        // Lower-writer retention fixture only: production flag2 remains guarded
        // until its actual downstream reader is proved.
        world
            .map
            .background_globals
            .get_mut(&17)
            .unwrap()
            .rbad
            .as_mut()
            .unwrap()
            .scratch = 0x1234_5678_8000_0000;
        let saved = WorldState::capture(&world);
        let digest = world.seeded_digest("owner-fixture".into());
        let mut expected = Vec::new();
        for tick in [0, 43563, 87126, 130689, 174252] {
            world.map.world_clock.set_counter(0, tick);
            world.validate_background_environment(&mut assets)?;
            expected.push(world.map.environment_phases()?);
        }
        saved.restore(&mut world)?;
        world.restore_background_globals(&mut assets)?;
        assert_eq!(world.seeded_digest("owner-fixture".into()), digest);
        assert_eq!(
            world.map.background_globals[&17]
                .rbad
                .as_ref()
                .unwrap()
                .scratch,
            0x1234_5678_8000_0000
        );
        assert_eq!(world.application.battle_fallback_map, 503);
        let mut restored = Vec::new();
        for tick in [0, 43563, 87126, 130689, 174252] {
            world.map.world_clock.set_counter(0, tick);
            world.validate_background_environment(&mut assets)?;
            restored.push(world.map.environment_phases()?);
        }
        assert_eq!(restored, expected);
        Ok(())
    }
    #[test]
    fn selected_scratch_store_executes_with_the_other_selected_words() -> io::Result<()> {
        // Command_4c 2D5294 stores RBAD+0x10; nothing in retail reads it back.
        let (mut world, mut assets) = fixture_world(754, actual_header_metadata(754))?;
        assert_eq!(
            world.background_global_command(
                &mut assets,
                request(448, vec![14, 0x8000_0000, 0x1234_5678, 1, 503])
            )?,
            0
        );
        let owner = &world.map.background_globals[&17];
        assert_eq!(owner.rbad.as_ref().unwrap().scratch, 0x1234_5678_8000_0000);
        assert_eq!(owner.phase_offset, 120.0);
        assert_eq!(world.application.battle_fallback_map, 503);
        Ok(())
    }
}

use super::MapResource;
use crate::{background::BackgroundSlots, camera_runtime::r5900, commands::DecodedCommand};
use std::{collections::BTreeMap, io, sync::Arc};

pub const MAX_BACKGROUND_GLOBAL_OWNERS: usize = 4;

// Explicit facts for tests whose entire synthetic map catalog contains no
// RBAD/SAF/environment sources. Unknown and production providers never invoke
// this fixture macro and retain the EventAssets admission/refusal defaults.
#[cfg(test)]
macro_rules! empty_controller_fixture {
    () => {
        fn prepared_background_rbad(
            &mut self,
            _map: u32,
        ) -> std::io::Result<Option<$crate::world::background_global::PreparedRbad>> {
            Ok(Some($crate::world::background_global::PreparedRbad::Absent))
        }
        fn admit_background_environment(
            &mut self,
            _map: u32,
            _phases: $crate::world::background_global::EnvironmentPhases,
            _phase_changes: bool,
        ) -> std::io::Result<()> {
            Ok(())
        }
        fn sample_map_fog_colour_at_frame(
            &mut self,
            _map: u32,
            _frame: f32,
        ) -> std::io::Result<Option<[f32; 3]>> {
            Ok(None)
        }
    };
}
#[cfg(test)]
pub(crate) use empty_controller_fixture;

#[cfg(test)]
pub(crate) struct EmptyMapFixtureAssets;
#[cfg(test)]
impl super::EventAssets for EmptyMapFixtureAssets {
    empty_controller_fixture!();
}
pub const RBAD_HEADER_BYTES: usize = 0x34;
pub const DAY_TICKS: u32 = 0x004f_1a00;
pub const DAY_FRAME_DIVISOR: f32 = f32::from_bits(0x472a_2b00);

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RbadSource {
    pub sha256: [u8; 32],
    pub byte_len: u32,
    pub initial_scratch: u64,
    pub flags_30: u32,
}
#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PreparedRbad {
    Absent,
    Present(#[serde_as(as = "crate::snapshot::Shared")] Arc<RbadSource>),
}

impl PreparedRbad {
    /// Decode outside Run. A proved missing member or native magic rejection
    /// is absent; a truncated/failed source read is never an absence answer.
    pub fn from_decoded(raw: Option<&[u8]>) -> io::Result<Self> {
        let Some(raw) = raw else {
            return Ok(Self::Absent);
        };
        let magic = raw
            .get(..4)
            .ok_or_else(|| invalid("truncated raw RBAD magic"))?;
        if magic != b"RBAD" {
            return Ok(Self::Absent);
        }
        if raw.len() < RBAD_HEADER_BYTES {
            return Err(invalid("truncated raw RBAD header"));
        }
        let byte_len =
            u32::try_from(raw.len()).map_err(|_| invalid("RBAD length exceeds native word"))?;
        let mut sha = lycoris_core::digest::Digest::new();
        sha.update(raw);
        Ok(Self::Present(Arc::new(RbadSource {
            sha256: sha.finish(),
            byte_len,
            initial_scratch: u64::from_le_bytes(raw[0x10..0x18].try_into().unwrap()),
            flags_30: u32::from_le_bytes(raw[0x30..0x34].try_into().unwrap()),
        })))
    }
    pub fn retained_bytes(&self) -> usize {
        match self {
            Self::Absent => 0,
            Self::Present(_) => std::mem::size_of::<RbadSource>(),
        }
    }
}
#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RbadRuntime {
    #[serde_as(as = "crate::snapshot::Shared")]
    pub source: Arc<RbadSource>,
    pub scratch: u64,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BackgroundGlobalOwner {
    pub resource: MapResource,
    pub rbad: Option<RbadRuntime>,
    pub phase_offset: f32,
}
impl BackgroundGlobalOwner {
    pub fn new(resource: MapResource, prepared: &PreparedRbad) -> io::Result<Self> {
        if resource.serial == 0 {
            return Err(invalid("RBAD owner has no resource serial"));
        }
        let rbad = match prepared {
            PreparedRbad::Absent => None,
            PreparedRbad::Present(source) => {
                if source.byte_len < RBAD_HEADER_BYTES as u32 {
                    return Err(invalid("RBAD source proof is truncated"));
                }
                Some(RbadRuntime {
                    source: source.clone(),
                    scratch: source.initial_scratch,
                })
            }
        };
        Ok(Self {
            resource,
            rbad,
            phase_offset: 0.0,
        })
    }
    /// SettingMap reaches this store after the full attach succeeds. Detach
    /// alone does not call it: native memset ends immediately before +98.
    pub fn full_setting_map_phase_reset(&mut self) {
        self.phase_offset = 0.0;
    }
    pub fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        word(self.resource.map);
        fold64(self.resource.serial, word);
        word(self.resource.disk.is_some() as u32);
        if let Some(disk) = self.resource.disk {
            word(disk.0);
        }
        word(self.rbad.is_some() as u32);
        if let Some(raw) = &self.rbad {
            for chunk in raw.source.sha256.chunks_exact(4) {
                word(u32::from_le_bytes(chunk.try_into().unwrap()));
            }
            word(raw.source.byte_len);
            fold64(raw.source.initial_scratch, word);
            word(raw.source.flags_30);
            fold64(raw.scratch, word);
        }
        word(self.phase_offset.to_bits());
    }
    pub fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self
                .rbad
                .as_ref()
                .map_or(0, |_| std::mem::size_of::<RbadSource>())
    }
}

/// Invoke only after the actual successful AttachData_Main equivalent.
/// Existing serial state is retained, including raw scratch and detached phase.
pub fn attach_owner(
    owners: &mut BTreeMap<u64, BackgroundGlobalOwner>,
    resource: MapResource,
    prepared: &PreparedRbad,
) -> io::Result<()> {
    if let Some(owner) = owners.get(&resource.serial) {
        if owner.resource != resource {
            return Err(invalid("RBAD resource serial reused for another source"));
        }
        let same = match (&owner.rbad, prepared) {
            (None, PreparedRbad::Absent) => true,
            (Some(raw), PreparedRbad::Present(source)) => raw.source.as_ref() == source.as_ref(),
            _ => false,
        };
        if !same {
            return Err(invalid("restored/retained RBAD source identity differs"));
        }
        return Ok(());
    }
    if owners.len() >= MAX_BACKGROUND_GLOBAL_OWNERS {
        return Err(invalid("RBAD owner table exceeds four live slots"));
    }
    let owner = BackgroundGlobalOwner::new(resource, prepared)?;
    owners.insert(resource.serial, owner);
    Ok(())
}

/// Call immediately after every actual slot delete/replacement/swap. Keep a
/// detached resource still held by any slot; MapReleased is not deletion proof.
pub fn reconcile_owners(
    owners: &mut BTreeMap<u64, BackgroundGlobalOwner>,
    slots: &BackgroundSlots<MapResource>,
) -> io::Result<()> {
    for owner in owners.values() {
        if let Some(resource) = slots
            .slots()
            .iter()
            .filter_map(|slot| slot.resource)
            .find(|resource| resource.serial == owner.resource.serial)
            && resource != owner.resource
        {
            return Err(invalid("live RBAD source resource identity changed"));
        }
    }
    owners.retain(|serial, _| {
        slots.slots().iter().any(|slot| {
            slot.resource
                .is_some_and(|resource| resource.serial == *serial)
        })
    });
    Ok(())
}

pub fn primary_owner_mut<'a>(
    owners: &'a mut BTreeMap<u64, BackgroundGlobalOwner>,
    slots: &BackgroundSlots<MapResource>,
) -> io::Result<Option<&'a mut BackgroundGlobalOwner>> {
    let slot = &slots.slots()[0];
    let Some(resource) = slot.resource else {
        return if slot.status & 0x2040 == 0 {
            Ok(None)
        } else {
            Err(invalid(
                "attached primary RBAD has no retained resource lineage",
            ))
        };
    };
    if let Some(owner) = owners.get(&resource.serial) {
        if owner.resource != resource {
            return Err(invalid("primary RBAD resource identity mismatch"));
        }
    } else if slot.status & 0x2040 != 0 {
        return Err(unsupported(
            "attached primary RBAD metadata is unprepared/unowned",
        ));
    }
    Ok(owners.get_mut(&resource.serial))
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct GlobalWritePlan {
    pub scratch: Option<u64>,
    pub phase_offset: Option<f32>,
    pub battle_fallback_map: Option<u16>,
}

/// Native selected words are in 2/4/8 order, including unsigned low/high halves.
/// Qualification runs against the entire plan before any selected mutation.
pub fn command_4c(
    owner: Option<&mut BackgroundGlobalOwner>,
    command: &DecodedCommand,
    battle_fallback_map: &mut u16,
    admit_consumers: impl FnOnce(&GlobalWritePlan) -> io::Result<()>,
) -> io::Result<i32> {
    if command.opcode != 0x4c {
        return Err(invalid("expected Command4C"));
    }
    let Some(owner) = owner else {
        return Ok(-1);
    };
    if owner.rbad.is_none() {
        return Ok(-1);
    }
    // Pointer test is earlier than every flags/selected-word read.
    let mut words = command.operands.iter().copied();
    let flags = words
        .next()
        .ok_or_else(|| invalid("Command4C flags word is missing"))?;
    let mut next = || {
        words
            .next()
            .ok_or_else(|| invalid("Command4C selected word is missing"))
    };
    let scratch = if flags & 2 != 0 {
        let lo = next()?;
        let hi = next()?;
        Some(u64::from(lo) | (u64::from(hi) << 32))
    } else {
        None
    };
    let phase_offset = if flags & 4 != 0 {
        // 2D52B4: cvt.s.w under the EE FPU's fixed round-to-zero mode.
        let signed = next()? as i32;
        Some(r5900::mul(r5900::cvt_s_w(signed), 120.0))
    } else {
        None
    };
    let fallback = if flags & 8 != 0 {
        Some(next()? as u16)
    } else {
        None
    };
    let plan = GlobalWritePlan {
        scratch,
        phase_offset,
        battle_fallback_map: fallback,
    };
    admit_consumers(&plan)?;
    if let Some(value) = plan.scratch {
        owner.rbad.as_mut().unwrap().scratch = value;
    }
    if let Some(value) = plan.phase_offset {
        owner.phase_offset = value;
    }
    if let Some(value) = plan.battle_fallback_map {
        *battle_fallback_map = value;
    }
    Ok(0)
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EnvironmentPhases {
    pub background: f32,
    pub ambient: f32,
    pub flare_glare: f32,
    pub fog_distance: f32,
    /// None retains an unavailable integer animation-slot reader. Consumers
    /// must prove their controller absent or refuse; no frame is substituted.
    pub fog_colour_controls: Option<f32>,
}
impl EnvironmentPhases {
    pub fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        for value in [
            self.background,
            self.ambient,
            self.flare_glare,
            self.fog_distance,
        ] {
            word(value.to_bits());
        }
        // Qualified finite frames keep their existing digest words. A quiet
        // NaN bit pattern is an unambiguous tag, never an evaluated frame.
        word(self.fog_colour_controls.map_or(0x7fc0_0000, f32::to_bits));
    }
}

/// Native +718 global animation frame and GetPlayingAnimationFrame(int 0) are
/// distinct inputs. USA277D80 leaves the output unwritten for an empty slot;
/// SetWldFog only reads it when an interface4/5/6 controller exists. Carry that
/// absence to the prepared consumer instead of evaluating an unused reader.
pub fn environment_phases(
    owner: &BackgroundGlobalOwner,
    selected_clock_word: u32,
    global_animation_frame: Option<f32>,
    playing_animation_zero: Option<f32>,
) -> io::Result<EnvironmentPhases> {
    // BackGroundProcess 2723F0..27241C and SetWldFog 27A5D4..27A5EC read
    // slot0+0x98 as an FPU operand. Every register pattern is defined there:
    // exponent 0 reads as zero, results clamp to +/-Fmax and cvt.w.s
    // saturates, so no offset is refused.
    let offset = owner.phase_offset;
    let ticks = selected_clock_word % DAY_TICKS; // <=5183999: cvt.s.w exact.
    let day = r5900::div(ticks as f32, DAY_FRAME_DIVISOR);
    let background = r5900::add_register(day, offset);
    let quotient = r5900::div_register(offset, 120.0);
    // 27A5DC/27A5E0: cvt.w.s, then cvt.s.w under the fixed round-to-zero mode.
    let quantised = r5900::cvt_s_w(r5900::cvt_w_s(quotient));
    let fog_distance = r5900::add_register(day, r5900::mul_register(quantised, 120.0));
    let flags = owner.rbad.as_ref().map_or(0, |raw| raw.source.flags_30);
    let global = |needed: bool| -> io::Result<f32> {
        if !needed {
            return Ok(background);
        }
        let frame = global_animation_frame.ok_or_else(|| {
            unsupported("RBAD selected +718 animation frame owner is unavailable")
        })?;
        // Its readers take it as an FPU operand (exponent 0 is zero). A host
        // Inf/NaN has no EE producer: the port's own clock arithmetic failed.
        if !frame.is_finite() {
            return Err(unsupported("RBAD +718 frame is a host Inf/NaN"));
        }
        Ok(r5900::operand(frame))
    };
    let fog_colour_controls = if flags & 1 != 0 {
        if playing_animation_zero.is_some_and(|frame| !frame.is_finite()) {
            return Err(unsupported(
                "RBAD playing-animation frame is a host Inf/NaN",
            ));
        }
        playing_animation_zero.map(r5900::operand)
    } else {
        Some(fog_distance)
    };
    Ok(EnvironmentPhases {
        background,
        ambient: global(flags & 2 != 0)?,
        flare_glare: global(flags & 4 != 0)?,
        fog_distance,
        fog_colour_controls,
    })
}
fn fold64(value: u64, word: &mut dyn FnMut(u32)) {
    word(value as u32);
    word((value >> 32) as u32);
}
fn invalid(reason: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}
fn unsupported(reason: &str) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, reason)
}

impl super::MapState {
    pub fn primary_background_owner(&self) -> io::Result<Option<&BackgroundGlobalOwner>> {
        let slot = &self.slots.slots()[0];
        let Some(resource) = slot.resource else {
            return if slot.status & 0x2040 == 0 {
                Ok(None)
            } else {
                Err(unsupported(
                    "attached primary background has no resource lineage",
                ))
            };
        };
        match self.background_globals.get(&resource.serial) {
            Some(owner) if owner.resource == resource => Ok(Some(owner)),
            Some(_) => Err(invalid("primary background owner/resource mismatch")),
            None if slot.status & 0x2040 != 0 => Err(unsupported(
                "attached primary RBAD source metadata is unavailable",
            )),
            None => Ok(None), // pending raw file has not reached AttachData_Main
        }
    }
    pub fn environment_phases(&self) -> io::Result<Option<EnvironmentPhases>> {
        self.primary_background_owner()?
            .map(|owner| {
                environment_phases(
                    owner,
                    self.world_clock.current() as u32,
                    Some(self.animation.frame),
                    None,
                )
            })
            .transpose()
    }
    pub fn background_phase(&self) -> io::Result<f32> {
        Ok(self.environment_phases()?.map_or_else(
            || {
                r5900::div(
                    (self.world_clock.current() as u32 % DAY_TICKS) as f32,
                    DAY_FRAME_DIVISOR,
                )
            },
            |phases| phases.background,
        ))
    }
}

impl super::World {
    pub(crate) fn reconcile_background_globals(&mut self) -> io::Result<()> {
        self.reconcile_background_vibration();
        self.reset_background_pose_to_primary();
        reconcile_owners(&mut self.map.background_globals, &self.map.slots)
    }
    pub(crate) fn attach_background_global_primary(
        &mut self,
        assets: &mut dyn super::EventAssets,
        setting_map_reset: bool,
    ) -> io::Result<()> {
        self.reconcile_background_globals()?;
        let Some(resource) = self.map.slots.slots()[0].resource else {
            return Err(invalid("successful background attachment has no resource"));
        };
        let prepared = assets
            .prepared_background_rbad(resource.map)?
            .ok_or_else(|| {
                unsupported("AttachData_Main requires prepared immutable member1 RBAD metadata")
            })?;
        attach_owner(&mut self.map.background_globals, resource, &prepared)?;
        if setting_map_reset {
            self.map
                .background_globals
                .get_mut(&resource.serial)
                .unwrap()
                .full_setting_map_phase_reset();
        }
        Ok(())
    }
    /// Host-only rebind after source preparation, before commands/readers resume.
    /// An existing restored owner is checked without reinstalling its initializer.
    pub(crate) fn restore_background_globals(
        &mut self,
        assets: &mut dyn super::EventAssets,
    ) -> io::Result<()> {
        self.reconcile_background_globals()?;
        for slot in self.map.slots.slots() {
            let Some(resource) = slot.resource else {
                continue;
            };
            if slot.status & 0x2040 == 0 {
                continue;
            }
            let prepared = assets
                .prepared_background_rbad(resource.map)?
                .ok_or_else(|| {
                    unsupported("restored attached RBAD owner has not been source-prepared")
                })?;
            attach_owner(&mut self.map.background_globals, resource, &prepared)?;
        }
        Ok(())
    }
    /// Same path for interpreter result calls and direct EngineRequest probes.
    pub fn background_global_command(
        &mut self,
        assets: &mut dyn super::EventAssets,
        request: crate::commands::request::BackgroundCommand,
    ) -> io::Result<i32> {
        let engine_request = crate::commands::request::EngineRequest::Background(request.clone());
        self.record_request_seen(&engine_request);
        let result = self.apply_background_global_command(assets, &request.command);
        match result {
            Ok(result) => {
                self.executed();
                Ok(result)
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::Unsupported | io::ErrorKind::WouldBlock
                ) =>
            {
                let mut fault = crate::accuracy::UnsupportedBehavior::new(
                    "CB10c",
                    error.to_string(),
                    request.origin.tick,
                );
                fault.opcode = Some(0x4c);
                fault.offset = Some(request.command.offset);
                self.accuracy_limitation(
                    fault,
                    "retain the previous background/application state",
                )?;
                self.diagnosed();
                Ok(-1)
            }
            Err(error) => Err(error),
        }
    }
    fn apply_background_global_command(
        &mut self,
        assets: &mut dyn super::EventAssets,
        command: &DecodedCommand,
    ) -> io::Result<i32> {
        let mut owner = self.map.primary_background_owner()?.cloned();
        let original = owner.clone();
        let clock_word = self.map.world_clock.current() as u32;
        let global_frame = self.map.animation.frame;
        let mut fallback = self.application.battle_fallback_map;
        // Flag 2's RBAD+0x10 store (2D5294) has no reader in any USA segment
        // (main, step0_00, step1_xx, step2_xx), so the store is its whole effect.
        let result = command_4c(owner.as_mut(), command, &mut fallback, |plan| {
            if let Some(offset) = plan.phase_offset {
                let mut candidate = original.clone().unwrap();
                candidate.phase_offset = offset;
                let phases = environment_phases(&candidate, clock_word, Some(global_frame), None)?;
                assets.admit_background_environment(
                    candidate.resource.map,
                    phases,
                    offset.to_bits() != original.as_ref().unwrap().phase_offset.to_bits(),
                )?;
            }
            Ok(())
        })?;
        if result == 0 {
            if let Some(owner) = owner {
                self.map
                    .background_globals
                    .insert(owner.resource.serial, owner);
            }
            self.application.battle_fallback_map = fallback;
        }
        Ok(result)
    }
    /// Call at the fallible publication boundary. The picture consumes these
    /// exact inputs; no unsupported controller is hidden by renderer fallback.
    pub(crate) fn validate_background_environment(
        &mut self,
        assets: &mut dyn super::EventAssets,
    ) -> io::Result<()> {
        let Some(resource) = self.map.data_resource() else {
            return Ok(());
        };
        let Some(phases) = self.map.environment_phases()? else {
            return Err(unsupported(
                "displayed background has no attached retained phase owner",
            ));
        };
        let owner = self.map.primary_background_owner()?.unwrap();
        assets
            .admit_background_environment(resource.map, phases, owner.phase_offset != 0.0)
            .map_err(|error| {
                if matches!(
                    error.kind(),
                    io::ErrorKind::Unsupported | io::ErrorKind::WouldBlock
                ) {
                    crate::accuracy::UnsupportedBehavior::new(
                        "CB10c",
                        error.to_string(),
                        self.tick(),
                    )
                    .into_error()
                } else {
                    error
                }
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::background::BackgroundSlot;
    fn resource(serial: u64) -> MapResource {
        MapResource {
            map: 754,
            serial,
            disk: Some(lycoris_core::DiskIndex(960)),
        }
    }
    fn prepared(flags: u32) -> PreparedRbad {
        // Explicit synthetic metadata fixture; actual map754 bytes/hash are
        // separately required by the SourceAssets/interpreter integration gate.
        let mut bytes = [0; RBAD_HEADER_BYTES];
        bytes[..4].copy_from_slice(b"RBAD");
        bytes[0x10..0x18].copy_from_slice(&0x0123_4567_89ab_cdefu64.to_le_bytes());
        bytes[0x30..0x34].copy_from_slice(&flags.to_le_bytes());
        PreparedRbad::from_decoded(Some(&bytes)).unwrap()
    }
    fn command(words: Vec<u32>) -> DecodedCommand {
        DecodedCommand {
            offset: 0,
            header: 0x8000_004c | ((words.len() as u32) << 8),
            opcode: 0x4c,
            argument: 0,
            operand_count: words.len() as u8,
            keep_going: true,
            operands: words,
        }
    }
    fn authored(bytes: &[u8], offset: usize) -> DecodedCommand {
        let instruction = lycoris_formats::evd::Instruction {
            offset,
            header: u32::from_le_bytes(bytes[..4].try_into().unwrap()),
            operands: &bytes[4..],
        };
        DecodedCommand::from_instruction(&instruction).unwrap()
    }
    fn authored_754_metadata() -> PreparedRbad {
        let text = "e3c142933b8071354b9066d8bb72aee7a8ec4fefd6950afb99283acc5b9369b4";
        let sha256 =
            std::array::from_fn(|i| u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).unwrap());
        PreparedRbad::Present(Arc::new(RbadSource {
            sha256,
            byte_len: 168,
            initial_scratch: 0,
            flags_30: 0,
        }))
    }
    fn slots(resources: [Option<MapResource>; 4]) -> BackgroundSlots<MapResource> {
        BackgroundSlots::from_slots(resources.map(|resource| BackgroundSlot {
            map: resource.map_or(0, |value| value.map as u16),
            status: if resource.is_some() { 0x40 } else { 0 },
            flags: 0,
            resource,
        }))
    }
    #[test]
    fn absence_precedes_flags_and_selected_payload_and_never_calls_admission() {
        let mut fallback = 12;
        assert_eq!(
            command_4c(None, &command(vec![]), &mut fallback, |_| panic!(
                "native pointer returned first"
            ))
            .unwrap(),
            -1
        );
        let mut owner = BackgroundGlobalOwner::new(resource(1), &PreparedRbad::Absent).unwrap();
        assert_eq!(
            command_4c(
                Some(&mut owner),
                &command(vec![14]),
                &mut fallback,
                |_| panic!("selected payload unread")
            )
            .unwrap(),
            -1
        );
        assert_eq!(fallback, 12);
        assert_eq!(owner.phase_offset.to_bits(), 0.0f32.to_bits());
    }
    #[test]
    fn selected_unsigned_halves_and_cursor_order_are_transactional() {
        let mut owner = BackgroundGlobalOwner::new(resource(1), &prepared(0)).unwrap();
        let mut fallback = 0;
        let combined = command(vec![14, 0x8000_0000, 0x1234_5678, u32::MAX, 0xabcd_01f7]);
        command_4c(Some(&mut owner), &combined, &mut fallback, |_| Ok(())).unwrap();
        assert_eq!(owner.rbad.as_ref().unwrap().scratch, 0x1234_5678_8000_0000);
        assert_eq!(owner.phase_offset, -120.0);
        assert_eq!(fallback, 503);
        let before = owner.clone();
        assert!(
            command_4c(
                Some(&mut owner),
                &command(vec![14, 1, 2, 0]),
                &mut fallback,
                |_| Ok(())
            )
            .is_err()
        );
        assert_eq!(owner, before);
        assert_eq!(fallback, 503);
        assert!(
            command_4c(Some(&mut owner), &combined, &mut fallback, |_| Err(
                unsupported("scratch consumer unavailable")
            ))
            .is_err()
        );
        assert_eq!(owner, before);
        assert_eq!(fallback, 503);
    }
    #[test]
    fn authored_754_operands_and_unread_flag_one_are_preserved() {
        // Exact source EVD instructions from disk960/slot2/member0, whose
        // SHA256 is pinned in the private contract. Metadata is also extracted
        // from the real168-byte RBAD; source read/hash verification is a later
        // SourceAssets/interpreter fixture, not claimed by this unit test.
        let mut owner = BackgroundGlobalOwner::new(resource(1), &authored_754_metadata()).unwrap();
        let mut fallback = 0;
        let phase = authored(&[0x4c, 2, 0, 0x80, 4, 0, 0, 0, 0, 0, 0, 0], 448);
        let fallback_command = authored(&[0x4c, 2, 0, 0x80, 8, 0, 0, 0, 0xf7, 1, 0, 0], 460);
        assert_eq!(phase.offset, 448);
        assert_eq!(fallback_command.offset, 460);
        assert_eq!(
            command_4c(Some(&mut owner), &phase, &mut fallback, |_| Ok(())).unwrap(),
            0
        );
        assert_eq!(owner.phase_offset.to_bits(), 0.0f32.to_bits());
        assert_eq!(
            command_4c(Some(&mut owner), &fallback_command, &mut fallback, |_| Ok(
                ()
            ))
            .unwrap(),
            0
        );
        assert_eq!(fallback, 503);
        let before = owner.clone();
        assert_eq!(
            command_4c(
                Some(&mut owner),
                &command(vec![1, 65_536]),
                &mut fallback,
                |_| Ok(())
            )
            .unwrap(),
            0
        );
        assert_eq!(owner, before);
    }
    #[test]
    fn per_reader_animation_overrides_never_fall_back_from_missing_owner() {
        let mut owner = BackgroundGlobalOwner::new(resource(1), &prepared(7)).unwrap();
        owner.phase_offset = -120.0;
        assert!(environment_phases(&owner, 0, None, Some(9.0)).is_err());
        assert_eq!(
            environment_phases(&owner, 0, Some(7.0), None)
                .unwrap()
                .fog_colour_controls,
            None
        );
        let phases = environment_phases(&owner, 0, Some(7.0), Some(9.0)).unwrap();
        assert_eq!(phases.background, -120.0);
        assert_eq!(phases.ambient, 7.0);
        assert_eq!(phases.flare_glare, 7.0);
        assert_eq!(phases.fog_distance, -120.0);
        assert_eq!(phases.fog_colour_controls, Some(9.0));
    }
    #[test]
    fn same_serial_attach_and_detached_swap_keep_scratch_and_phase() {
        let mut owners = BTreeMap::new();
        let metadata = prepared(0);
        attach_owner(&mut owners, resource(1), &metadata).unwrap();
        owners.get_mut(&1).unwrap().phase_offset = -120.0;
        owners.get_mut(&1).unwrap().rbad.as_mut().unwrap().scratch = u64::MAX;
        attach_owner(&mut owners, resource(1), &metadata).unwrap();
        let mut slots = slots([Some(resource(1)), Some(resource(2)), None, None]);
        attach_owner(&mut owners, resource(2), &metadata).unwrap();
        assert!(slots.swap_bg_data(1, false));
        reconcile_owners(&mut owners, &slots).unwrap();
        assert_eq!(owners[&1].phase_offset, -120.0);
        assert_eq!(owners[&1].rbad.as_ref().unwrap().scratch, u64::MAX);
        slots.delete_data(1, |_, _| Ok(())).unwrap();
        reconcile_owners(&mut owners, &slots).unwrap();
        assert!(!owners.contains_key(&1));
        attach_owner(&mut owners, resource(3), &metadata).unwrap();
        assert_eq!(owners[&3].phase_offset.to_bits(), 0.0f32.to_bits());
        assert_eq!(
            owners[&3].rbad.as_ref().unwrap().scratch,
            0x0123_4567_89ab_cdef
        );
    }
    #[test]
    fn full_setting_map_resets_only_phase_and_clone_restores_future_readers() {
        let mut owner = BackgroundGlobalOwner::new(resource(1), &prepared(0)).unwrap();
        let mut fallback = 0;
        command_4c(
            Some(&mut owner),
            &command(vec![14, 0x8000_0000, 0x1234_5678, u32::MAX, 503]),
            &mut fallback,
            |_| Ok(()),
        )
        .unwrap();
        let saved = owner.clone();
        let future = environment_phases(&saved, 43563, None, None).unwrap();
        owner.full_setting_map_phase_reset();
        assert_eq!(
            owner.rbad.as_ref().unwrap().scratch,
            saved.rbad.as_ref().unwrap().scratch
        );
        owner = saved;
        assert_eq!(
            environment_phases(&owner, 43563, None, None).unwrap(),
            future
        );
        assert_eq!(fallback, 503);
    }
    #[test]
    fn unknown_attached_metadata_is_not_native_missing_pointer() {
        let mut owners = BTreeMap::new();
        let slots = slots([Some(resource(1)), None, None, None]);
        assert!(primary_owner_mut(&mut owners, &slots).is_err());
        attach_owner(&mut owners, resource(1), &PreparedRbad::Absent).unwrap();
        assert!(
            primary_owner_mut(&mut owners, &slots)
                .unwrap()
                .unwrap()
                .rbad
                .is_none()
        );
    }
    #[test]
    fn returning_to_the_same_map_does_not_publish_a_raw_replacement_as_the_old_scene()
    -> io::Result<()> {
        struct Assets;
        impl super::super::EventAssets for Assets {
            empty_controller_fixture!();
        }
        let mut world = super::super::World::new(
            lycoris_core::GameBuild::Usa,
            super::super::PlaybackPolicy::default(),
        );
        world.map.displayed = Some(754);
        world.map.slots = slots([Some(resource(1)), Some(resource(2)), None, None]);
        attach_owner(&mut world.map.background_globals, resource(1), &prepared(0))?;
        world
            .map
            .background_globals
            .get_mut(&1)
            .unwrap()
            .phase_offset = -120.0;
        world.delete_background_data(0)?;
        // Field Step1 (USA384DF4) swaps its preloaded raw file into slot0
        // before starting the return event. Both resources name map754.
        let mut pending = world.map.slots.slots().clone();
        pending[1].status = 4;
        world.map.slots = BackgroundSlots::from_slots(pending);
        assert!(world.swap_background_data(1, true)?);
        assert_eq!(world.map.displayed, Some(754));
        assert_eq!(world.map.slots.slots()[0].resource, Some(resource(2)));
        assert_eq!(world.map.data_resource(), None);
        assert_eq!(world.map.environment_phases()?, None);
        world.validate_background_environment(&mut Assets)?;
        assert!(world.map.background_globals.is_empty());

        assert!(world.map.slots.attach_main(0));
        // An attached scene still requires its real metadata owner; the raw
        // load exemption must not hide an actual attachment failure.
        assert!(world.validate_background_environment(&mut Assets).is_err());
        world.attach_background_global_primary(&mut Assets, true)?;
        assert_eq!(world.map.data_resource(), Some(resource(2)));
        assert_eq!(
            world.map.primary_background_owner()?.unwrap().phase_offset,
            0.0
        );
        world.validate_background_environment(&mut Assets)?;
        Ok(())
    }
    #[test]
    fn inexact_signed_conversion_rounds_toward_zero() {
        let mut owner = BackgroundGlobalOwner::new(resource(1), &prepared(0)).unwrap();
        let mut fallback = 0;
        let status = command_4c(
            Some(&mut owner),
            &command(vec![4, 16_777_217]),
            &mut fallback,
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!(status, 0);
        assert_eq!(owner.phase_offset, r5900::mul(16_777_216.0, 120.0));
    }
    /// 2723F0 / 27A5D4..27A5EC: a denormal offset reads as zero, and an
    /// exponent-255 one (1.0 x 2^128 on the EE) saturates SetWldFog's cvt.w.s.
    #[test]
    fn environment_phase_offsets_follow_the_ee_register_domain() {
        let mut owner = BackgroundGlobalOwner::new(resource(1), &prepared(0)).unwrap();
        owner.phase_offset = f32::from_bits(1);
        let phases = environment_phases(&owner, 0, None, None).unwrap();
        assert_eq!(phases.background.to_bits(), 0);
        assert_eq!(phases.fog_distance.to_bits(), 0);
        owner.phase_offset = f32::from_bits(0x7f80_0000);
        let phases = environment_phases(&owner, 0, None, None).unwrap();
        assert_eq!(phases.background.to_bits(), 0x7f80_0000);
        assert_eq!(
            phases.fog_distance,
            r5900::mul(r5900::cvt_s_w(i32::MAX), 120.0)
        );
    }
    #[test]
    fn truncated_rbad_does_not_poison_preparation_as_absent() {
        assert!(PreparedRbad::from_decoded(Some(b"RBA")).is_err());
        assert!(PreparedRbad::from_decoded(Some(b"RBAD")).is_err());
        assert_eq!(
            PreparedRbad::from_decoded(Some(b"NOPE")).unwrap(),
            PreparedRbad::Absent
        );
        assert_eq!(
            PreparedRbad::from_decoded(None).unwrap(),
            PreparedRbad::Absent
        );
    }
}
