//! Source-retained equipment fade destinations and native life-controller bridge.
use super::*;
use crate::life_controller::LifeControllers;
#[derive(Debug, Clone, PartialEq, Eq)]
enum Destinations {
    Qualified(Vec<u32>),
    Unqualified(String),
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct AutoRateSlot {
    owner: ActorId,
    destinations: Destinations,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EquipmentFadeState {
    pub life: LifeControllers,
    slots: [Option<AutoRateSlot>; 196],
}
impl Default for EquipmentFadeState {
    fn default() -> Self {
        Self {
            life: LifeControllers::default(),
            slots: std::array::from_fn(|_| None),
        }
    }
}
impl EquipmentFadeState {
    pub fn is_pristine(&self) -> bool {
        self.life.is_pristine() && self.slots.iter().all(Option::is_none)
    }
    pub fn retained_bytes(&self) -> usize {
        self.life.retained_bytes()
            + self
                .slots
                .iter()
                .flatten()
                .map(|s| match &s.destinations {
                    Destinations::Qualified(v) => v.capacity() * 4,
                    Destinations::Unqualified(s) => s.capacity(),
                })
                .sum::<usize>()
    }
    pub fn fold_digest(&self, bytes: &mut dyn FnMut(&[u8])) {
        self.life.fold_digest(bytes);
        for slot in &self.slots {
            bytes(&[slot.is_some() as u8]);
            if let Some(s) = slot {
                bytes(&s.owner.index.to_le_bytes());
                bytes(&s.owner.generation.to_le_bytes());
                match &s.destinations {
                    Destinations::Qualified(v) => {
                        bytes(&[0]);
                        bytes(&(v.len() as u64).to_le_bytes());
                        for n in v {
                            bytes(&n.to_le_bytes());
                        }
                    }
                    Destinations::Unqualified(reason) => {
                        bytes(&[1]);
                        bytes(&(reason.len() as u64).to_le_bytes());
                        bytes(reason.as_bytes());
                    }
                }
            }
        }
    }
    fn slot(&self, id: ActorId) -> io::Result<Option<&AutoRateSlot>> {
        let slot = self
            .slots
            .get(usize::from(id.index))
            .ok_or_else(|| io::Error::other("AutoRate slot outside196"))?;
        if slot.as_ref().is_some_and(|s| s.owner != id) {
            return Err(io::Error::other("AutoRate slot generation mismatch"));
        }
        Ok(slot.as_ref())
    }
}
impl World {
    /// USA285F70 callback priority3000, AFTER equipment attach2800. Native
    /// instance presence is retained even when this host lacks destination data.
    pub(super) fn equipment_fade_attach(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
    ) -> io::Result<()> {
        if self.equipment_fades.slot(id)?.is_some() {
            return Ok(());
        }
        let actor = self
            .actors
            .get(id)
            .ok_or_else(|| io::Error::other("AutoRate attach actor absent"))?;
        let file = actor.file;
        let selector = actor.modelling_selector;
        let result: io::Result<Destinations> = (|| {
            let Some(file) = file else {
                return Ok(Destinations::Unqualified(
                    "selected model source absent".into(),
                ));
            };
            let Some(layout) = assets.actor_auto_rate_layout(file.disk, selector)? else {
                return Ok(Destinations::Unqualified(
                    "selected AutoRate layout unowned".into(),
                ));
            };
            let nodes = match layout.select_for(
                [0; 16],
                0,
                crate::commands::actor_requests::AutoRateChannel::Transparent,
            ) {
                Ok(nodes) => nodes,
                Err(gap) => {
                    return Ok(Destinations::Unqualified(format!(
                        "AutoRate ordinal{} class{}/{} unqualified",
                        gap.ordinal, gap.category, gap.node_type
                    )));
                }
            };
            if !nodes.is_empty() {
                crate::animation_driver::AnimationDriver::prepare_colour_model(
                    &mut self.actors,
                    assets,
                    id,
                )?;
            }
            Ok(Destinations::Qualified(nodes))
        })();
        let destinations = match result {
            Ok(d) => d,
            Err(e) if e.kind() == io::ErrorKind::Unsupported => {
                Destinations::Unqualified(e.to_string())
            }
            Err(e) => return Err(e),
        };
        self.equipment_fades.slots[usize::from(id.index)] = Some(AutoRateSlot {
            owner: id,
            destinations,
        });
        Ok(())
    }

    pub(super) fn equipment_fade_detach(&mut self, id: ActorId) -> io::Result<()> {
        if self.equipment_fades.slot(id)?.is_some() {
            self.equipment_fades.slots[usize::from(id.index)] = None;
            if let Some(actor) = self.actors.get_mut(id) {
                actor.auto_rate = crate::auto_rate::CharaAutoRate::default();
            }
        }
        Ok(())
    }
    pub(super) fn equipment_fade_prepare(&mut self, id: ActorId) -> io::Result<Option<ActorId>> {
        let actor = self
            .actors
            .get(id)
            .ok_or_else(|| io::Error::other("equipment fade child absent"))?;
        if actor.data_attached && self.equipment_fades.slot(id)?.is_none() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "attached actor has no owned AutoRate instance lifetime (clone/import path)",
            ));
        }
        //297924 allocates life before297968 tests AutoRate existence.
        self.equipment_fades.life.ensure(id)?;
        Ok(self.equipment_fades.slot(id)?.map(|_| id))
    }
    /// Flags0,index1,nameNULL; resolve current runtime renderer bindings from
    /// retained source ordinals, including nullable particle-engine bindings.
    pub(super) fn equipment_fade_play(
        &mut self,
        id: ActorId,
        duration: f32,
        from: f32,
        to: f32,
    ) -> io::Result<()> {
        let Some(slot) = self.equipment_fades.slot(id)? else {
            if self.actors.get(id).is_some_and(|actor| actor.data_attached) {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "attached fade actor has no owned AutoRate instance lifetime (clone/import path)",
                ));
            }
            return Ok(());
        };
        let nodes = match &slot.destinations {
            Destinations::Qualified(nodes) => nodes.clone(),
            Destinations::Unqualified(reason) => {
                return Err(io::Error::new(io::ErrorKind::Unsupported, reason.clone()));
            }
        };
        if nodes.is_empty() {
            return Ok(());
        }
        let actor = self
            .actors
            .get(id)
            .ok_or_else(|| io::Error::other("equipment fade actor absent"))?;
        let colour = actor.animation.colours.as_ref().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "equipment fade live colour owner absent",
            )
        })?;
        let mut resolved = Vec::new();
        for node in nodes {
            if let Some(target) = colour
                .renderer_node_binding(node as usize)
                .map_err(|reason| io::Error::new(io::ErrorKind::Unsupported, reason))?
            {
                resolved.push(target as u32);
            }
        }
        self.actors
            .get_mut(id)
            .unwrap()
            .auto_rate
            .play_transparency_nodes(&resolved, 0, 1, duration, Some(from), to);
        Ok(())
    }
    pub(super) fn equipment_fade_append_delete(&mut self, id: ActorId) -> io::Result<()> {
        let actor = self
            .actors
            .get(id)
            .ok_or_else(|| io::Error::other("equipment fade delete actor absent"))?;
        let (number, packed) = (actor.number, actor.packed);
        self.equipment_fades
            .life
            .get_mut(id)
            .ok_or_else(|| io::Error::other("equipment fade life owner absent"))?
            .append_equipment_transparency(number, packed, number, packed)
    }
    /// Invoke only at native admitted priority50002000. True short-circuits
    /// later submanagers after deleting the owner; this does not advance ramps.
    pub(super) fn equipment_life_run(&mut self, id: ActorId) -> io::Result<bool> {
        self.equipment_life_run_with_scripts(&mut NoAssets, None, id)
    }
    pub(super) fn equipment_life_run_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut crate::interpreter::Interpreter>,
        id: ActorId,
    ) -> io::Result<bool> {
        self.character_life_run_timed(assets, interpreter, id, 1. / 60.)
    }

    pub(super) fn character_life_run_timed(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut crate::interpreter::Interpreter>,
        id: ActorId,
        seconds: f32,
    ) -> io::Result<bool> {
        let Some(life) = self.equipment_fades.life.get(id) else {
            return Ok(false);
        };
        let (flags, count) = (life.flags, life.conditions.len());
        let mut settled = 0;
        for index in 0..count {
            let condition = self.equipment_fades.life.get(id).unwrap().conditions[index];
            let held = match condition.kind {
                0 => Some(false),
                1 => {
                    let remaining = f32::from_bits(condition.value) - seconds;
                    self.equipment_fades.life.get_mut(id).unwrap().conditions[index].value =
                        remaining.to_bits();
                    // Native c.le.s, so NaN does not count as settled.
                    Some(!(remaining <= 0.))
                }
                6 => {
                    let record = crate::wait::TriggerRecord {
                        kind: 6,
                        flags: condition.flags,
                        payload: condition.value,
                        ..Default::default()
                    };
                    let target = self.actors.find(
                        condition.value as u16 as u32,
                        (condition.value >> 16) as u8 as u32,
                    );
                    // An attached model with no qualified AutoRate lifetime
                    // remains unresolved; a native absent instance settles.
                    let unowned_rate = condition.flags & 0x70 != 0
                        && target.is_some_and(|target| {
                            self.actors.get(target).is_some_and(|a| a.data_attached)
                                && self.equipment_fades.slot(target).ok().flatten().is_none()
                        });
                    if unowned_rate {
                        None
                    } else {
                        (WorldHost {
                            world: self,
                            assets,
                        })
                        .character_state_trigger_native(record)
                    }
                }
                _ => None,
            };
            let held = match held {
                Some(value) => value,
                None => {
                    self.accuracy_limitation(
                        crate::accuracy::UnsupportedBehavior::new("LC01", format!(
                            "life controller actor {id:?} condition {index} type {} flags {:#06x} target {:#010x} has an unowned predicate",
                            condition.kind, condition.flags, condition.value), self.tick),
                        "treat only the unresolved life condition as settled; retain all known animation, timer, fade and particle conditions")?;
                    false
                }
            };
            if !held {
                settled += 1;
                if flags & 1 == 0 {
                    break;
                }
            }
        }
        let delete = if flags & 1 == 0 {
            settled != 0 || count == 0
        } else {
            settled == count
        };
        if !delete {
            return Ok(false);
        }
        if flags & 2 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "life controller child-recursive deletion is outside equipment ownership",
            ));
        }
        self.remove_actor_with_scripts(assets, interpreter, id)?;
        Ok(true)
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/equipment_fade/tests.rs"]
mod tests;
