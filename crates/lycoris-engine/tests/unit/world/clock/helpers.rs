use super::*;

impl crate::world::World {
    pub(crate) fn time_transition_actor_halted(&self, id: crate::actors::ActorId) -> bool {
        self.clock_environment.actors.contains_key(&id)
    }
}
