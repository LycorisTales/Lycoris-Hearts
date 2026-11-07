//! USA CBackGround+1470 position vibration and the pre-SAF Root store.
//!
//! Command4A (2D5370) changes the embedded oscillator, independently of map
//! resource lifetime. BackGroundProcess (272170..2721E0) runs it after object
//! display/collision, then calls the named Root hierarchy object's SetPosition
//! before CSafController::SetValues. That store replaces the local position;
//! later SAF position channels may replace individual lanes or the whole value.

use super::{MapResource, World};
use crate::{
    camera_runtime::{VibrationNoise, VibrationVector},
    commands::DecodedCommand,
};
use std::io;

/// A loader-qualified result of the native SearchName("Root") call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum RootPositionTarget {
    Missing,
    Node(usize),
}

/// Absolute local position installed before this resource's SAF controllers.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RootPosition {
    pub node: usize,
    pub position: [f32; 3],
}

impl RootPosition {
    pub fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        word(self.node as u32);
        word((self.node as u64 >> 32) as u32);
        for value in self.position {
            word(value.to_bits());
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
struct RootWrite {
    resource: MapResource,
    value: RootPosition,
}

/// The native oscillator survives DetachData/DeleteData/SettingMap. The last
/// hierarchy stores belong to the four actual map allocations, not map numbers.
#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BackgroundVibration {
    pub vector: VibrationVector,
    installed: bool,
    roots: [Option<RootWrite>; 4],
}

impl BackgroundVibration {
    pub fn installed(&self) -> bool {
        self.installed
    }

    pub fn command(&mut self, command: &DecodedCommand) -> io::Result<()> {
        if command.opcode != 0x4a {
            return Err(invalid("expected Command4A"));
        }
        let life = *command
            .operands
            .first()
            .ok_or_else(|| invalid("Command4A life word is missing"))?;
        if life == 0 {
            // USA 2D53D4..2D53EC clears life and output only. Existing hierarchy
            // positions are changed by a later eligible Background.Run.
            self.vector.life = 0.0;
            self.vector.output = [0.0; 4];
        } else {
            let words = command
                .operands
                .get(1..8)
                .ok_or_else(|| invalid("Command4A attribute/parameters are truncated"))?;
            self.vector = VibrationVector::from_script_words(
                words[0],
                life,
                std::array::from_fn(|lane| f32::from_bits(words[lane + 1])),
            );
        }
        self.installed = true;
        Ok(())
    }

    /// Retire only stores whose actual allocation is no longer held by a slot.
    /// The embedded oscillator is unaffected by any individual map release.
    pub fn reconcile(&mut self, resources: &[Option<MapResource>; 4]) {
        for write in &mut self.roots {
            if write.is_some_and(|write| !resources.contains(&Some(write.resource))) {
                *write = None;
            }
        }
    }

    pub fn root(&self, resource: MapResource) -> Option<RootPosition> {
        self.roots
            .iter()
            .flatten()
            .find(|write| write.resource == resource)
            .map(|write| write.value)
    }

    /// Call only after source lookup qualification and the native settled/halt
    /// gate. FastRandom is the shared EE stream; no other RNG is consumed here.
    fn run(
        &mut self,
        resource: MapResource,
        target: RootPositionTarget,
        sync: f32,
        seed: &mut u32,
    ) -> io::Result<()> {
        let slot = match target {
            RootPositionTarget::Missing => None,
            RootPositionTarget::Node(_) => Some(
                self.roots
                    .iter()
                    .position(|write| write.is_some_and(|w| w.resource == resource))
                    .or_else(|| self.roots.iter().position(Option::is_none))
                    .ok_or_else(|| invalid("background Root stores exceed four live resources"))?,
            ),
        };
        let mut noise = VibrationNoise(*seed);
        self.vector.run(sync, &mut noise, &mut Vec::new());
        *seed = noise.0;
        if let (Some(slot), RootPositionTarget::Node(node)) = (slot, target) {
            self.roots[slot] = Some(RootWrite {
                resource,
                value: RootPosition {
                    node,
                    position: [
                        self.vector.output[0],
                        self.vector.output[1],
                        self.vector.output[2],
                    ],
                },
            });
        }
        Ok(())
    }

    pub fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        word(self.installed as u32);
        self.vector.fold_digest(word);
        for write in self.roots {
            word(write.is_some() as u32);
            if let Some(write) = write {
                word(write.resource.map);
                word(write.resource.serial as u32);
                word((write.resource.serial >> 32) as u32);
                word(write.resource.disk.is_some() as u32);
                if let Some(disk) = write.resource.disk {
                    word(disk.0);
                }
                write.value.fold_digest(word);
            }
        }
    }
}

impl World {
    pub(super) fn run_background_vibration(
        &mut self,
        assets: &mut dyn super::EventAssets,
        sync: f32,
    ) -> io::Result<()> {
        self.reconcile_background_vibration();
        let resource = self.map.slots.slots()[0].resource;
        if self.map.animation.settled
            && self.map.animation.halt_byte() == 0
            && let Some(resource) = resource
        {
            let target = assets.background_root_position_target(resource.map)?;
            let target = match target {
                Some(target) => Some(target),
                None if !self.map.background_vibration.installed() => None,
                None => {
                    return Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        format!(
                            "Command4A Root hierarchy binding for map {} is not prepared",
                            resource.map
                        ),
                    ));
                }
            };
            if let Some(target) = target {
                let mut seed = self.faces.fast_random_state().seed();
                self.map
                    .background_vibration
                    .run(resource, target, sync, &mut seed)?;
                let fast = crate::particles::random::FastRandom::from_seed(seed);
                self.faces.set_fast_random_state(fast);
                self.particles.random_mut().set_fast_state(fast);
                self.camera_system.system.set_noise_seed(seed);
            }
        }
        self.reset_background_pose_to_primary();
        Ok(())
    }

    pub(super) fn reconcile_background_vibration(&mut self) {
        let resources = std::array::from_fn(|index| self.map.slots.slots()[index].resource);
        self.map.background_vibration.reconcile(&resources);
    }

    pub(super) fn reset_background_pose_to_primary(&mut self) {
        let resource = self.map.slots.slots()[0].resource;
        if self.map.background_pose.resource != resource {
            self.map.background_pose = super::BackgroundPoseState {
                map: resource.map(|resource| resource.map),
                resource,
                ..Default::default()
            };
        }
        self.map.background_pose.position_before_animation =
            resource.and_then(|resource| self.map.background_vibration.root(resource));
    }
}

impl super::MapState {
    pub fn root_position_before_animation(&self) -> Option<RootPosition> {
        self.slots.slots()[0]
            .resource
            .and_then(|resource| self.background_vibration.root(resource))
    }
}

fn invalid(reason: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

#[cfg(test)]
#[path = "../../tests/unit/world/background_vibration.rs"]
mod tests;
