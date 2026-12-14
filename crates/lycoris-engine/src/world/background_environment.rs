//! The background's mutable ambient quad and the object manager's glare and
//! flare light state.
//!
//! Static environments and animated AmbientColor quads with known values are
//! handled here. Other SAF lanes keep the existing Picture sampler; presence
//! is never guessed absent and no quad with unknown values is written to the
//! saved environment.
use super::{MapResource, World};
use crate::commands::DecodedCommand;
use std::io;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PreparedEnvironment {
    /// The tree's last opcode-4 RGB after its lower clamp. No record leaves
    /// the manager's preceding value installed; it is not an invented black.
    pub seed_rgb: Option<[u32; 3]>,
    pub ambient_writer: bool,
    pub light_writer: bool,
    /// The tree's last opcode-8/9 writes, in source order. No record leaves
    /// the corresponding live controller untouched; it does not reset it.
    pub glare_write: Option<LightState>,
    pub flare_write: Option<LightState>,
}

/// Seven fields the light push and pop copy; float bits survive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LightState {
    pub strength_a0: u32,
    pub falloff_a4: u32,
    pub colour_a8: u32,
    pub bytes_ac_af: [u8; 4],
}
impl LightState {
    fn constructed(colour_a8: u32) -> Self {
        Self {
            strength_a0: 0.5f32.to_bits(),
            falloff_a4: 0,
            colour_a8,
            bytes_ac_af: [3, 0, 0, 0],
        }
    }
    fn fold(&self, word: &mut impl FnMut(u32)) {
        word(self.strength_a0);
        word(self.falloff_a4);
        word(self.colour_a8);
        word(u32::from_le_bytes(self.bytes_ac_af));
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LightSnapshot {
    pub glare: Option<LightState>,
    pub flare: Option<LightState>,
}
impl Default for LightSnapshot {
    fn default() -> Self {
        // The object manager creates both irrespective of map tracks.
        Self {
            glare: Some(LightState::constructed(0x8080_8080)),
            flare: Some(LightState::constructed(0x00f0_f0f0)),
        }
    }
}
impl LightSnapshot {
    pub fn fold_digest(&self, word: &mut impl FnMut(u32)) {
        for state in [self.glare, self.flare] {
            word(u32::from(state.is_some()));
            if let Some(state) = state {
                state.fold(word);
            }
        }
    }
    pub fn enabled(&self) -> bool {
        [self.glare, self.flare]
            .into_iter()
            .flatten()
            .any(|s| s.bytes_ac_af[3] != 0)
    }
    pub fn push(&mut self, glare: u32, flare: u32) -> Self {
        let saved = *self;
        for (state, mode) in [(&mut self.glare, glare), (&mut self.flare, flare)] {
            if mode != 0
                && let Some(state) = state
            {
                state.bytes_ac_af[3] = ((mode - 1) & 1) as u8;
            }
        }
        saved
    }
    pub fn restore(self, current: &mut Self) {
        // Saved presence and present-time presence are both required.
        for (saved, live) in [
            (self.glare, &mut current.glare),
            (self.flare, &mut current.flare),
        ] {
            if let (Some(saved), Some(live)) = (saved, live.as_mut()) {
                *live = saved;
            }
        }
    }
    fn detach(&mut self) {
        for state in [&mut self.glare, &mut self.flare].into_iter().flatten() {
            state.bytes_ac_af[3] = 0;
        }
    }
}

/// Pushing the ambient copies the background's raw ambient quad and clear
/// colour unconditionally; popping restores both.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AmbientSnapshot {
    /// `None` only while the live quad is unknown at Push. The clear colour
    /// beside it is always known and is still saved.
    pub raw_1460: Option<[u32; 4]>,
    pub clear_14b0: u32,
}
impl AmbientSnapshot {
    pub fn fold_digest(&self, word: &mut impl FnMut(u32)) {
        word(u32::from(self.raw_1460.is_some()));
        for value in self.raw_1460.into_iter().flatten() {
            word(value);
        }
        word(self.clear_14b0);
    }
}

/// An auto-rate controller with two keys at times 0 and duration. The
/// background reads it at the stored time 0, without the run camera fog
/// makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct AmbientAnimation {
    flags: u32,
    duration: u32,
    from: [u32; 3],
    to: [u32; 3],
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BackgroundEnvironment {
    pub raw_1460: [u32; 4],
    pub manager_310: [u32; 4],
    pub lights: LightSnapshot,
    pub light_qualified: bool,
    /// Whether the full quad is known, separate from whether the renderer RGB is.
    pub ambient_quad_qualified: bool,
    static_ambient: bool,
    manager_rgb_qualified: bool,
    manager_owned: bool,
    source: Option<MapResource>,
    #[serde(default)]
    pub(super) tree_detached: bool,
    animation: Option<AmbientAnimation>,
    /// This Run's background step rewrote the manager ambient RGB from the
    /// raw quad (an AmbientColor controller or the ambient animation), which
    /// happens after the camera SAF stores.
    day_written: bool,
    /// The light manager's hemisphere colours, as SAF value types 332-335
    /// stored them over what the tree's hemisphere node installed; the
    /// hemisphere coefficients derive from both. `None` leaves the tree's.
    pub hemisphere_370: Option<[u32; 3]>,
    pub hemisphere_380: Option<[u32; 3]>,
}
impl Default for BackgroundEnvironment {
    fn default() -> Self {
        Self {
            raw_1460: [0; 4],
            manager_310: [0, 0, 0, 1.0f32.to_bits()],
            lights: Default::default(),
            light_qualified: true,
            ambient_quad_qualified: true,
            static_ambient: true,
            manager_rgb_qualified: true,
            manager_owned: false,
            source: None,
            tree_detached: false,
            animation: None,
            day_written: false,
            hemisphere_370: None,
            hemisphere_380: None,
        }
    }
}
impl BackgroundEnvironment {
    pub fn attach(
        &mut self,
        resource: MapResource,
        source: Option<PreparedEnvironment>,
        new_tree: bool,
    ) {
        self.tree_detached = false;
        self.source = Some(resource);
        let Some(source) = source else {
            self.static_ambient = false;
            self.light_qualified = false;
            self.ambient_quad_qualified = false;
            self.manager_rgb_qualified = false;
            self.manager_owned = false;
            return;
        };
        self.static_ambient = !source.ambient_writer;
        // Detach changes AF only. A preceding untracked light writer may
        // have changed the six other saved fields, even on a static new map.
        self.light_qualified &= !source.light_writer;
        if new_tree {
            // Tree creation writes all seven fields, including AF.
            // Existing-tree attachment executes neither FSS initializer.
            for (write, live) in [
                (source.glare_write, &mut self.lights.glare),
                (source.flare_write, &mut self.lights.flare),
            ] {
                if let (Some(write), Some(live)) = (write, live.as_mut()) {
                    *live = write;
                }
            }
            if let Some(seed) = source.seed_rgb {
                self.manager_310[..3].copy_from_slice(&seed);
                self.manager_rgb_qualified = true;
            }
            // Both tree-creation arms copy the manager ambient. The already
            // attached arm performs neither operation.
            self.raw_1460 = self.manager_310;
            // A new tree installs its hemisphere.
            self.hemisphere_370 = None;
            self.hemisphere_380 = None;
        }
        // Attach copies a known manager quad before any SAF writer runs.
        // Existing-tree attachment performs no ambient write at all.
        self.ambient_quad_qualified =
            self.manager_rgb_qualified && (new_tree || self.ambient_quad_qualified);
        self.manager_owned = self.ambient_quad_qualified;
    }
    pub fn detach_primary(&mut self) {
        // Detaching changes AF only. It does not cancel the ambient animation.
        self.lights.detach();
    }
    fn propagate_ambient(&mut self) {
        for lane in 0..3 {
            let value = f32::from_bits(self.raw_1460[lane]);
            self.manager_310[lane] = if value < 0.0 { 0 } else { value.to_bits() };
        }
        self.manager_rgb_qualified = true;
        self.manager_owned = true;
    }
    /// Popping the ambient: the raw quad, then its clamped manager copy.
    pub fn restore_ambient(&mut self, raw_1460: [u32; 4]) {
        self.raw_1460 = raw_1460;
        self.ambient_quad_qualified = true;
        self.propagate_ambient();
        // Popping copies neither the live controller nor its ownership.
    }
    pub fn manager_colour(&self) -> Option<[f32; 4]> {
        self.manager_owned
            .then(|| self.manager_310.map(f32::from_bits))
    }
    /// SAF value types 79-81 on the manager ambient, already clamped. The
    /// camera SAF stores precede the background step's raw-quad copy, so
    /// once this Run's copy has written the colour lanes only the fourth
    /// lane, which it leaves, still changes.
    pub fn store_saf_ambient(&mut self, lanes: [Option<f32>; 4]) {
        let mut rgb = 0;
        for (lane, value) in lanes.into_iter().enumerate() {
            let Some(value) = value else { continue };
            if lane < 3 {
                if self.day_written {
                    continue;
                }
                rgb += 1;
            }
            self.manager_310[lane] = value.to_bits();
        }
        if rgb == 3 {
            self.manager_rgb_qualified = true;
        }
        if rgb != 0 && self.manager_rgb_qualified {
            self.manager_owned = true;
        }
    }
    /// SAF value types 332/333 and 334/335 on the light manager's hemisphere
    /// colours, in store order.
    pub fn store_saf_hemisphere(&mut self, sky: Option<[f32; 3]>, ground: Option<[f32; 3]>) {
        if let Some(sky) = sky {
            self.hemisphere_370 = Some(sky.map(f32::to_bits));
        }
        if let Some(ground) = ground {
            self.hemisphere_380 = Some(ground.map(f32::to_bits));
        }
    }
    /// The background step has not reached its raw-quad copy this Run.
    pub(super) fn begin_run(&mut self) {
        self.day_written = false;
    }
    pub fn run(&mut self, saf_ambient: Option<[u32; 4]>) {
        // An AmbientColor controller or the ambient animation rewrites the
        // manager RGB after this Run's SAF stores.
        self.day_written = self.animation.is_some() || !self.static_ambient;
        if let Some(animation) = self.animation {
            self.raw_1460[..3].copy_from_slice(&animation.from);
            // Adding a control point overwrites the key quad's fourth lane with 0.
            self.raw_1460[3] = 0;
            self.ambient_quad_qualified = true;
            self.propagate_ambient();
        } else if let Some(raw) = saf_ambient {
            self.raw_1460 = raw;
            self.ambient_quad_qualified = true;
            self.propagate_ambient();
        } else if !self.static_ambient {
            // Leave this to the Picture SAF sampler, which has its own checks.
            self.ambient_quad_qualified = false;
            self.manager_rgb_qualified = false;
            self.manager_owned = false;
        }
    }
    pub fn play(
        &mut self,
        flags: u32,
        duration: f32,
        from: Option<[f32; 3]>,
        to: [f32; 3],
    ) -> io::Result<()> {
        if !duration.is_finite() || from.into_iter().flatten().chain(to).any(|x| !x.is_finite()) {
            return Err(unsupported("nonfinite ambient animation input"));
        }
        if self.animation.is_some() && flags & 0x0100_0000 != 0 {
            return Ok(());
        }
        if duration < 0.0 {
            self.animation = None;
            return Ok(());
        }
        let from = match from {
            Some(from) => from.map(f32::to_bits),
            None if self.ambient_quad_qualified => {
                [self.raw_1460[0], self.raw_1460[1], self.raw_1460[2]]
            }
            None => {
                return Err(unsupported(
                    "SAF ambient animation: current ambient unknown",
                ));
            }
        };
        self.animation = Some(AmbientAnimation {
            flags,
            duration: if duration == 0.0 {
                1.0f32.to_bits()
            } else {
                duration.to_bits()
            },
            from,
            to: to.map(f32::to_bits),
        });
        if duration == 0.0 {
            self.raw_1460[..3].copy_from_slice(&to.map(f32::to_bits));
            // Command 0x59's scratch fourth lane is not initialized. RGB is
            // exact; do not invent a quad that an ambient push could then save.
            self.ambient_quad_qualified = false;
            self.propagate_ambient();
        }
        Ok(())
    }
    pub fn fold_digest(&self, word: &mut impl FnMut(u32)) {
        for value in self.raw_1460.into_iter().chain(self.manager_310) {
            word(value);
        }
        word(u32::from(self.light_qualified));
        word(u32::from(self.ambient_quad_qualified));
        word(u32::from(self.static_ambient));
        word(u32::from(self.manager_rgb_qualified));
        word(u32::from(self.manager_owned));
        if self.tree_detached {
            word(0x4445_5443);
        }
        word(u32::from(self.source.is_some()));
        if let Some(source) = self.source {
            word(source.map);
            word(source.serial as u32);
            word((source.serial >> 32) as u32);
        }
        self.lights.fold_digest(word);
        for hemisphere in [self.hemisphere_370, self.hemisphere_380]
            .into_iter()
            .flatten()
        {
            word(0x4845_4d49);
            for value in hemisphere {
                word(value);
            }
        }
        word(u32::from(self.animation.is_some()));
        if let Some(animation) = self.animation {
            word(animation.flags);
            word(animation.duration);
            for value in animation.from.into_iter().chain(animation.to) {
                word(value);
            }
        }
    }
}

impl World {
    pub(super) fn run_background_environment(
        &mut self,
        assets: &mut dyn super::EventAssets,
    ) -> io::Result<()> {
        self.map.environment.begin_run();
        if !self.map.animation.settled || self.map.animation.halt != 0 {
            return Ok(());
        }
        let mut saf = None;
        // Without a stored source and its phase state the quad stays unknown.
        // Never borrow another map's clock.
        if !self.map.environment.static_ambient
            && let Some(resource) = self.map.environment.source
            && self.map.slots.slots()[0].resource == Some(resource)
            && let Some(owner) = self.map.background_globals.get(&resource.serial)
            && owner.resource == resource
        {
            let phases = super::background_global::environment_phases(
                owner,
                self.map.world_clock.current() as u32,
                // The evaluated frame is saved before the run advances the clock.
                self.map.animation.evaluated_frame(),
                None,
            )?;
            saf = assets.sample_background_ambient_quad(resource.map, phases.ambient)?;
        }
        // The ambient animation runs after the day writer and takes precedence.
        self.map.environment.run(saf);
        Ok(())
    }

    pub(super) fn ambient_colour_command(&mut self, command: &DecodedCommand) -> io::Result<()> {
        let mut cursor = 0;
        let colour = |word: u32| {
            std::array::from_fn(|lane| {
                crate::camera_runtime::r5900::mul(
                    f32::from((word >> (lane * 8)) as u8),
                    crate::camera_runtime::SCRIPT_COLOUR_SCALE,
                )
            })
        };
        let from = if command.argument & 8 != 0 {
            cursor += 1;
            Some(colour(command.word(0)?))
        } else {
            None
        };
        let to = colour(command.word(cursor)?);
        let duration = f32::from_bits(command.word(cursor + 1)?);
        match self
            .map
            .environment
            .play(u32::from((command.argument >> 1) & 1), duration, from, to)
        {
            Ok(()) => self.executed(),
            Err(error) => {
                self.note_once(
                    "session.background.ambient_partial",
                    error.to_string(),
                    Some(0x59),
                );
                self.diagnosed();
            }
        }
        Ok(())
    }
}
fn unsupported(reason: &str) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, reason)
}

#[cfg(test)]
#[path = "../../tests/unit/world/background_environment.rs"]
mod tests;
