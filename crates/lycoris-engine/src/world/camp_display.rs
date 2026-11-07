use super::World;
use crate::actors::ACTOR_SLOTS;

#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampDisplay {
    map_visible: Option<bool>,
    #[serde_as(as = "[_; ACTOR_SLOTS]")]
    actor_hidden: [bool; ACTOR_SLOTS],
}

impl CampDisplay {
    pub fn push(world: &mut World) -> Self {
        let saved = Self {
            map_visible: world.map.visibility.display(0),
            actor_hidden: std::array::from_fn(|index| {
                world
                    .actors
                    .id_at_index(index)
                    .and_then(|id| world.actors.get(id))
                    .is_some_and(|actor| !actor.data_attached || actor.render.no_render)
            }),
        };
        for actor in world.actors.iter_mut() {
            actor.render.no_render = true;
        }

        world.map.visibility.set_display(0, false);
        saved
    }

    pub fn restore(self, world: &mut World) {
        for (index, hidden) in self.actor_hidden.into_iter().enumerate() {
            if let Some(id) = world.actors.id_at_index(index)
                && let Some(actor) = world.actors.get_mut(id)
            {
                actor.render.no_render = hidden;
            }
        }
        world.map.visibility.restore_display(0, self.map_visible);
    }

    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(self.map_visible.map_or(0, |value| 1 + u32::from(value)));
        fold(self.actor_hidden.len() as u32);
        for hidden in self.actor_hidden {
            fold(u32::from(hidden));
        }
    }

    pub fn retained_bytes(&self) -> usize {
        0 // Fixed inline snapshot; its bytes are counted by CampEnvironment.
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/camp_display/tests.rs"]
mod tests;
