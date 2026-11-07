pub mod collision;
pub mod modifiers;
use lycoris_formats::kods::Kods;
use std::{io, sync::Arc};

#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PrecreatedSourceTable {
    /// One native slot retains the allocation backing every source pointer.
    #[serde_as(as = "crate::snapshot::SharedBytes")]
    source: Arc<[u8]>,
    /// Distinct controller rows even when multiple rows alias source bytes.
    /// None is GetKodsAddress==-1, never an omitted/compacted row.
    offsets: Vec<Option<usize>>,
    /// Native slot+0x0C. A table exists only in mode 1 or 2.
    mode: u8,
    /// Native controller+0x6E and object lifetime, parallel to offsets.
    states: Vec<PrecreatedRowState>,
    /// Per-row logical bindings prepared during a qualified constructor call.
    /// Active main/sub bindings are separate and may select another row.
    plans: Vec<Option<crate::animation_colour::PreparedColourControllerRow>>,
    /// Raw HFAS +0x10/+0x11 captured with successful component construction.
    flags: Vec<Option<[u8; 2]>>,
    /// Exact IDOM entry owners retained for each successfully built row.
    modifiers: Vec<Option<Vec<modifiers::ModifierEntryBinding>>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PrecreatedRowState {
    Missing,
    Bare,
    ComponentsReady,
    Deleted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum RowAcquisition {
    Missing,
    Constructed,
    Reused,
    /// Native would dereference a deleted object still named by the table.
    Dangling,
}
impl PrecreatedSourceTable {
    pub fn new(source: Arc<[u8]>) -> io::Result<Self> {
        let table = Kods::parse(&source, 0)?;
        let count = (table.count + 1) / 2;
        let mut offsets = Vec::new();
        offsets.try_reserve_exact(count).map_err(io::Error::other)?;
        for index in 0..count {
            // GetKodsAddress (USA 0x304DD0) resolves each row on its own; a
            // row pointing past the table's bytes has nothing here and stays
            // missing rather than failing every other row.
            offsets.push(table.internal_address(index * 2).ok().flatten());
        }
        let mut states = Vec::new();
        states.try_reserve_exact(count).map_err(io::Error::other)?;
        for offset in &offsets {
            states.push(if offset.is_some() {
                PrecreatedRowState::Bare
            } else {
                PrecreatedRowState::Missing
            });
        }
        let mut plans = Vec::new();
        plans.try_reserve_exact(count).map_err(io::Error::other)?;
        plans.resize_with(count, || None);
        let mut flags = Vec::new();
        flags.try_reserve_exact(count).map_err(io::Error::other)?;
        flags.resize_with(count, || None);
        let mut modifiers = Vec::new();
        modifiers
            .try_reserve_exact(count)
            .map_err(io::Error::other)?;
        modifiers.resize_with(count, || None);
        Ok(Self {
            source,
            offsets,
            mode: 1,
            states,
            plans,
            flags,
            modifiers,
        })
    }
    pub fn mode(&self) -> u8 {
        self.mode
    }
    pub fn row_plan(
        &self,
        index: usize,
    ) -> Option<&crate::animation_colour::PreparedColourControllerRow> {
        self.plans.get(index).and_then(Option::as_ref)
    }
    pub fn row_modifiers(&self, index: usize) -> Option<&[modifiers::ModifierEntryBinding]> {
        self.modifiers.get(index).and_then(Option::as_deref)
    }
    pub fn row_flags(&self, index: usize) -> Option<[u8; 2]> {
        self.flags.get(index).copied().flatten()
    }
    pub fn row_state(&self, index: usize) -> Option<PrecreatedRowState> {
        self.states.get(index).copied()
    }

    pub fn prepare_mode2(
        &mut self,
        mut create: impl FnMut(usize, usize, &Arc<[u8]>) -> io::Result<bool>,
    ) -> io::Result<()> {
        if self.states.contains(&PrecreatedRowState::Deleted) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "cached controller table contains a deleted object",
            ));
        }
        // Host/provider refusal is not a native false return. Stage all rows
        // so a typed unsupported result cannot publish half a mode change.
        let mut candidate = self.clone();
        for index in 0..candidate.offsets.len() {
            let Some(offset) = candidate.offsets[index] else {
                continue;
            };
            if create(index, offset, &candidate.source)? {
                candidate.states[index] = PrecreatedRowState::ComponentsReady;
                candidate.plans[index] = None;
                candidate.flags[index] = None;
                candidate.modifiers[index] = None;
            } else {
                candidate.offsets[index] = None;
                candidate.states[index] = PrecreatedRowState::Missing;
                candidate.plans[index] = None;
                candidate.flags[index] = None;
                candidate.modifiers[index] = None;
            }
        }
        candidate.mode = 2;
        *self = candidate;
        Ok(())
    }
    /// The production construction path also retains the exact per-row
    /// logical bindings and raw HFAS flags. None is a native failed constructor;
    /// Unsupported is a host qualification stop before publishing any rows.
    pub fn prepare_mode2_qualified(
        &mut self,
        mut create: impl FnMut(
            usize,
            usize,
            &Arc<[u8]>,
        ) -> io::Result<
            Option<(
                crate::animation_colour::PreparedColourControllerRow,
                [u8; 2],
            )>,
        >,
    ) -> io::Result<()> {
        if self.states.contains(&PrecreatedRowState::Deleted) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "cached controller table contains a deleted object",
            ));
        }
        let mut candidate = self.clone();
        for index in 0..candidate.offsets.len() {
            let Some(offset) = candidate.offsets[index] else {
                continue;
            };
            match create(index, offset, &candidate.source)? {
                Some((plan, flags)) => {
                    candidate.states[index] = PrecreatedRowState::ComponentsReady;
                    candidate.plans[index] = Some(plan);
                    candidate.flags[index] = Some(flags);
                    candidate.modifiers[index] = None;
                }
                None => {
                    candidate.offsets[index] = None;
                    candidate.states[index] = PrecreatedRowState::Missing;
                    candidate.plans[index] = None;
                    candidate.flags[index] = None;
                    candidate.modifiers[index] = None;
                }
            }
        }
        candidate.mode = 2;
        *self = candidate;
        Ok(())
    }

    pub fn prepare_mode2_native(
        &mut self,
        mut create: impl FnMut(
            usize,
            usize,
            &Arc<[u8]>,
        )
            -> io::Result<Option<(modifiers::PreparedNativeModifierRow, [u8; 2])>>,
    ) -> io::Result<()> {
        let mut candidate = self.clone();
        for index in 0..candidate.offsets.len() {
            let Some(offset) = candidate.offsets[index] else {
                continue;
            };
            // A row a stopped cached sub freed (StopSubAnimation 28DB90) gets
            // CreateControllers on the freed object (28E6A0), whose own
            // allocations may land in that block: what it builds is
            // unknowable, so the row stays deleted and the others are built.
            if candidate.states[index] == PrecreatedRowState::Deleted {
                continue;
            }
            match create(index, offset, &candidate.source)? {
                Some((row, flags)) => {
                    candidate.states[index] = PrecreatedRowState::ComponentsReady;
                    candidate.plans[index] = Some(row.controller);
                    candidate.flags[index] = Some(flags);
                    candidate.modifiers[index] = Some(row.modifiers);
                }
                None => {
                    candidate.offsets[index] = None;
                    candidate.states[index] = PrecreatedRowState::Missing;
                    candidate.plans[index] = None;
                    candidate.flags[index] = None;
                    candidate.modifiers[index] = None;
                }
            }
        }
        candidate.mode = 2;
        *self = candidate;
        Ok(())
    }

    /// Mode 2 -> 1 (28E5F8..28E624) calls CSafController::DeleteControllers
    /// directly on every row. On a row a stopped cached sub freed,
    /// ~CSafController zeroed +0x40 (22BEE0), so it returns at once
    /// (229AB8..229ABC) and the row stays deleted.
    pub fn downgrade_to_mode1(&mut self) -> io::Result<()> {
        self.states.iter_mut().for_each(|state| {
            if *state == PrecreatedRowState::ComponentsReady {
                *state = PrecreatedRowState::Bare;
            }
        });
        self.plans.iter_mut().for_each(|plan| *plan = None);
        self.flags.iter_mut().for_each(|flags| *flags = None);
        self.modifiers
            .iter_mut()
            .for_each(|bindings| *bindings = None);
        self.mode = 1;
        Ok(())
    }

    pub fn acquire(
        &mut self,
        index: usize,
        mut create: impl FnMut(usize, usize, &Arc<[u8]>) -> io::Result<bool>,
    ) -> io::Result<RowAcquisition> {
        let Some(state) = self.states.get(index).copied() else {
            return Ok(RowAcquisition::Missing);
        };
        match state {
            PrecreatedRowState::Missing => Ok(RowAcquisition::Missing),
            PrecreatedRowState::Deleted => Ok(RowAcquisition::Dangling),
            PrecreatedRowState::ComponentsReady if self.mode == 2 => Ok(RowAcquisition::Reused),
            PrecreatedRowState::Bare | PrecreatedRowState::ComponentsReady => {
                let offset = self.offsets[index].expect("nonnull controller row");
                if create(index, offset, &self.source)? {
                    self.states[index] = PrecreatedRowState::ComponentsReady;
                    Ok(RowAcquisition::Constructed)
                } else {
                    self.states[index] = PrecreatedRowState::Bare;
                    Ok(RowAcquisition::Missing)
                }
            }
        }
    }
    /// Acquire a row with its bound constructor result. Mode2 reuse returns
    /// the plan retained at precreation; mode1 rebuilds on every acquisition.
    pub fn acquire_qualified(
        &mut self,
        index: usize,
        mut create: impl FnMut(
            usize,
            usize,
            &Arc<[u8]>,
        ) -> io::Result<
            Option<(
                crate::animation_colour::PreparedColourControllerRow,
                [u8; 2],
            )>,
        >,
    ) -> io::Result<RowAcquisition> {
        let mut prepared = None;
        let result = self.acquire(index, |index, offset, source| {
            prepared = create(index, offset, source)?;
            Ok(prepared.is_some())
        })?;
        if result == RowAcquisition::Constructed {
            let (plan, flags) = prepared.expect("successful constructor result");
            self.plans[index] = Some(plan);
            self.flags[index] = Some(flags);
            self.modifiers[index] = None;
        } else if result == RowAcquisition::Missing && index < self.plans.len() {
            self.plans[index] = None;
            self.flags[index] = None;
            self.modifiers[index] = None;
        }
        Ok(result)
    }

    pub fn acquire_native(
        &mut self,
        index: usize,
        mut create: impl FnMut(
            usize,
            usize,
            &Arc<[u8]>,
        )
            -> io::Result<Option<(modifiers::PreparedNativeModifierRow, [u8; 2])>>,
    ) -> io::Result<RowAcquisition> {
        let mut prepared = None;
        let result = self.acquire(index, |index, offset, source| {
            prepared = create(index, offset, source)?;
            Ok(prepared.is_some())
        })?;
        if result == RowAcquisition::Constructed {
            let (row, flags) = prepared.expect("successful native constructor result");
            self.plans[index] = Some(row.controller);
            self.flags[index] = Some(flags);
            self.modifiers[index] = Some(row.modifiers);
        } else if result == RowAcquisition::Missing && index < self.plans.len() {
            self.plans[index] = None;
            self.flags[index] = None;
            self.modifiers[index] = None;
        }
        Ok(result)
    }

    pub fn stop_main(&mut self, index: usize) -> io::Result<()> {
        let Some(state) = self.states.get_mut(index) else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "controller row out of range",
            ));
        };
        if *state == PrecreatedRowState::Deleted {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "main controller row was already deleted",
            ));
        }
        if self.mode == 1 && *state == PrecreatedRowState::ComponentsReady {
            *state = PrecreatedRowState::Bare;
            self.plans[index] = None;
            self.flags[index] = None;
            self.modifiers[index] = None;
        }
        Ok(())
    }

    pub fn delete_cached_sub(&mut self, index: usize) -> io::Result<()> {
        let Some(state) = self.states.get_mut(index) else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "controller row out of range",
            ));
        };
        if *state == PrecreatedRowState::Missing {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "controller row absent",
            ));
        }
        *state = PrecreatedRowState::Deleted;
        self.plans[index] = None;
        self.flags[index] = None;
        self.modifiers[index] = None;
        Ok(())
    }
    pub fn source(&self) -> &Arc<[u8]> {
        &self.source
    }
    pub fn rows(&self) -> &[Option<usize>] {
        &self.offsets
    }
    pub fn source_offset(&self, index: usize) -> Option<usize> {
        self.offsets.get(index).copied().flatten()
    }
    pub fn retained_bytes(&self) -> usize {
        self.source.len()
            + self.offsets.capacity() * std::mem::size_of::<Option<usize>>()
            + self.states.capacity() * std::mem::size_of::<PrecreatedRowState>()
            + self.plans.capacity()
                * std::mem::size_of::<Option<crate::animation_colour::PreparedColourControllerRow>>(
                )
            + self.flags.capacity() * std::mem::size_of::<Option<[u8; 2]>>()
            + self.modifiers.capacity()
                * std::mem::size_of::<Option<Vec<modifiers::ModifierEntryBinding>>>()
            + self
                .modifiers
                .iter()
                .flatten()
                .map(|bindings| {
                    bindings.capacity() * std::mem::size_of::<modifiers::ModifierEntryBinding>()
                })
                .sum::<usize>()
            + self
                .plans
                .iter()
                .flatten()
                .map(|plan| plan.retained_bytes())
                .sum::<usize>()
    }
    pub(crate) fn fold_content_digest(
        &self,
        hasher: &mut lycoris_core::digest::Digest,
        cache: &mut crate::immutable_digest::ImmutableDigestCache,
    ) {
        hasher.update(&(self.source.len() as u64).to_le_bytes());
        hasher.update(&cache.digest(&self.source));
        hasher.update(&(self.offsets.len() as u64).to_le_bytes());
        for offset in &self.offsets {
            hasher.update(&[u8::from(offset.is_some())]);
            if let Some(offset) = offset {
                hasher.update(&(*offset as u64).to_le_bytes());
            }
        }
        hasher.update(&[self.mode]);
        for (((state, plan), flags), modifiers) in self
            .states
            .iter()
            .zip(&self.plans)
            .zip(&self.flags)
            .zip(&self.modifiers)
        {
            hasher.update(&[
                *state as u8,
                u8::from(plan.is_some()),
                u8::from(flags.is_some()),
            ]);
            if let Some(plan) = plan {
                plan.fold_digest(&mut |word| hasher.update(&word.to_le_bytes()));
            }
            if let Some(flags) = flags {
                hasher.update(flags);
            }
            hasher.update(&[u8::from(modifiers.is_some())]);
            if let Some(modifiers) = modifiers {
                hasher.update(&(modifiers.len() as u64).to_le_bytes());
                for binding in modifiers {
                    for value in [
                        binding.track,
                        binding.channel,
                        binding.owner.mesh.tree_offset,
                        binding.owner.mesh.node,
                        binding.owner.modifier.tree_offset,
                        binding.owner.modifier.node,
                    ] {
                        hasher.update(&(value as u64).to_le_bytes());
                    }
                    match binding.owner.value {
                        modifiers::ModifierValue::Morph {
                            id,
                            initial,
                            low,
                            high,
                        } => {
                            for word in [1, id, initial, low, high] {
                                hasher.update(&word.to_le_bytes());
                            }
                        }
                        modifiers::ModifierValue::Rgba { initial } => {
                            hasher.update(&2u32.to_le_bytes());
                            for word in initial {
                                hasher.update(&word.to_le_bytes());
                            }
                        }
                    }
                }
            }
        }
    }
}

/// A short-lived view of a controller's source. The slot remains the owner;
/// cloning this view only retains the allocation across a provider call.
#[serde_with::serde_as]
#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct ControllerSource(
    #[serde_as(as = "Option<crate::snapshot::SharedBytes>")] Option<Arc<[u8]>>,
);
impl crate::animation_driver::ActorAnimation {
    pub fn precreated_mode(&self, slot: u8) -> Option<u8> {
        self.precreated_sources
            .get(usize::from(slot))
            .and_then(Option::as_ref)
            .map(PrecreatedSourceTable::mode)
    }
    pub fn precreated_row_state(&self, slot: u8, index: usize) -> Option<PrecreatedRowState> {
        self.precreated_sources
            .get(usize::from(slot))
            .and_then(Option::as_ref)
            .and_then(|table| table.row_state(index))
    }
    pub(crate) fn controller_source(
        &self,
        address: crate::animation_driver::ClipAddress,
    ) -> ControllerSource {
        ControllerSource(
            self.precreated_sources
                .get(usize::from(address.slot))
                .and_then(Option::as_ref)
                .map(|table| table.source().clone())
                .or_else(|| {
                    self.loaded_sources
                        .get(usize::from(address.slot))
                        .cloned()
                        .flatten()
                }),
        )
    }
}
impl ControllerSource {
    pub(crate) fn facts(
        &self,
        assets: &mut dyn crate::world::EventAssets,
        address: crate::animation_driver::ClipAddress,
        frame: f32,
        had: bool,
    ) -> io::Result<Option<crate::animation_driver::ResolvedClip>> {
        match &self.0 {
            Some(source) => assets.retained_clip_facts(address, source.clone(), frame, had),
            None => assets.clip_facts_at(address, frame, had),
        }
    }
    pub(crate) fn sample(
        &self,
        assets: &mut dyn crate::world::EventAssets,
        request: crate::animation_driver::PoseRequest<'_>,
        pose: &mut crate::animation_driver::ActorPose,
    ) -> io::Result<Option<crate::animation_driver::PoseOutcome>> {
        match &self.0 {
            Some(source) => assets.sample_retained_pose(request, source.clone(), pose),
            None => assets.sample_pose(request, pose),
        }
    }
    pub(crate) fn bindings(
        &self,
        assets: &mut dyn crate::world::EventAssets,
        address: crate::animation_driver::ClipAddress,
    ) -> io::Result<Option<Vec<crate::animation_colour::ColourControllerTrack>>> {
        match &self.0 {
            Some(source) => assets.retained_animation_binding_tracks(address, source.clone()),
            None => assets.animation_binding_tracks(address),
        }
    }
    pub(crate) fn flags(
        &self,
        assets: &mut dyn crate::world::EventAssets,
        address: crate::animation_driver::ClipAddress,
    ) -> io::Result<Option<[u8; 2]>> {
        match &self.0 {
            Some(source) => assets.retained_animation_controller_flags(address, source.clone()),
            None => assets.animation_controller_flags(address),
        }
    }
    pub(crate) fn script(
        &self,
        assets: &mut dyn crate::world::EventAssets,
        address: crate::animation_driver::ClipAddress,
    ) -> io::Result<Option<Arc<[u8]>>> {
        match &self.0 {
            Some(source) => assets.retained_animation_script(address, source.clone()),
            None => assets.animation_script(address),
        }
    }
    pub(crate) fn signal(
        &self,
        assets: &mut dyn crate::world::EventAssets,
        address: crate::animation_driver::ClipAddress,
        name: &[u8],
        frame: f32,
    ) -> io::Result<Option<f32>> {
        match &self.0 {
            Some(source) => assets.retained_animation_signal(address, source.clone(), name, frame),
            None => assets.animation_signal(address, name, frame),
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/animation_precreate/tests.rs"]
mod tests;
