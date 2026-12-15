use crate::{
    actors::{ACTOR_SLOTS, ActorId, ActorStore},
    placement::Attachment,
};

const DECIDED: u8 = 0x01;
const LEFT: u8 = 0x02;
const FADING: u8 = 0x04;
const ATTACHED_DURING_EVENT: u8 = 0x08;
const DEFERRED: u8 = 0x10;
const MANAGER_HID: u8 = 0x20;

#[serde_with::serde_as]
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct EventLeaveManager {
    enter: Vec<(u32, u8)>,
    #[serde_as(as = "[_; ACTOR_SLOTS]")]
    slots: [u8; ACTOR_SLOTS],
    #[serde(default)]
    pending_pauses: Vec<(ActorId, bool)>,
    fade_mode: bool,
    last_flag: bool,
    dirty: bool,
}

impl Default for EventLeaveManager {
    fn default() -> Self {
        Self {
            enter: Vec::with_capacity(ACTOR_SLOTS),
            slots: [0; ACTOR_SLOTS],
            pending_pauses: Vec::new(),
            fade_mode: false,
            last_flag: false,
            dirty: false,
        }
    }
}

impl EventLeaveManager {
    pub fn check_leave(&self, number: u32, variant: u32) -> bool {
        !self.enter.is_empty() && !self.enter.contains(&(number, variant as u8))
    }

    /// Heap bytes held by the bounded enter-character identity list.
    /// Fixed slot verdicts and fade counters live inline in the manager.
    pub(crate) fn retained_bytes(&self) -> usize {
        self.enter.capacity() * std::mem::size_of::<(u32, u8)>()
    }

    pub fn set_fade_mode(&mut self, enabled: bool) {
        self.fade_mode = enabled;
    }

    pub fn add(&mut self, number: u32, variant: u32) {
        let key = (number & 0x00ff_ffff, variant as u8);
        if !self.enter.contains(&key) && self.enter.len() < ACTOR_SLOTS {
            self.enter.push(key);
            self.dirty |= self.last_flag;
        }
    }

    pub fn release(&mut self, number: u32, variant: u32) {
        let key = (number & 0x00ff_ffff, variant as u8);
        if let Some(index) = self.enter.iter().position(|entry| *entry == key) {
            self.enter.remove(index);
            self.dirty |= self.last_flag;
        }
    }

    pub fn script_list_write(
        &mut self,
        actors: &mut ActorStore,
        number: u32,
        variant: u32,
        release: bool,
    ) {
        if release {
            self.release(number, variant);
        } else {
            self.add(number, variant);
        }
        if let Some(id) = actors.find(number, variant)
            && let Some(actor) = actors.get_mut(id)
        {
            actor.event_entered = !release;
        }
    }

    pub fn enter_all(&mut self, actors: &mut ActorStore) {
        self.enter.clear();
        for index in 0..ACTOR_SLOTS {
            self.enter_one(actors, index);
            self.slots[index] = DECIDED;
        }
        self.fade_mode = false;
    }

    pub fn character_attach(&mut self, actors: &mut ActorStore, id: ActorId) {
        let index = usize::from(id.index);
        self.slots[index] &= !(DECIDED | LEFT | MANAGER_HID | FADING);
        if self.last_flag && !self.enter.is_empty() {
            self.slots[index] |= ATTACHED_DURING_EVENT;
            self.check_one(actors, id);
        }
    }

    pub fn character_parent_changed(&mut self) {
        // A parent link changes eligibility for the next field check. Keep the
        // existing decision: a parent show can expose an excluded child, and
        // its own character callback must still be able to hide it again.
        self.dirty |= self.last_flag;
    }

    pub fn character_run(&mut self, actors: &mut ActorStore, id: ActorId) {
        if self.enter.is_empty() {
            return;
        }
        let Some(actor) = actors.get(id) else { return };
        let index = usize::from(id.index);
        let bits = self.slots[index];
        if bits & FADING != 0 {
            if !actor.auto_rate.transparency_is_working(2) {
                self.slots[index] &= !FADING;
                self.leave_one(actors, id);
            }
        } else if bits & LEFT != 0 && actor.data_attached && !actor.render.no_render {
            actors.set_no_render_with_children(id, true);
        }
    }

    pub(crate) fn apply_pauses(
        &mut self,
        actors: &ActorStore,
        scripts: &mut crate::interpreter::Interpreter,
    ) {
        for (id, paused) in self.pending_pauses.drain(..) {
            if let Some(actor) = actors.get(id) {
                crate::world::clip_out::pause_character_script(
                    scripts,
                    actor.number,
                    actor.packed,
                    if paused { 4 } else { 0 },
                    4,
                );
            }
        }
    }

    fn fade(actors: &mut ActorStore, id: ActorId, entering: bool) {
        if !actors
            .get(id)
            .is_some_and(|a| a.data_attached && !a.render.no_render)
        {
            return;
        }
        for child in actors.descendants_native(id) {
            if let Some(actor) = actors.get_mut(child) {
                actor.auto_rate.play_transparency(
                    crate::auto_rate::TRANSPARENT_FLAG_KEEP_RUNNING,
                    2,
                    12.0,
                    entering.then_some(0.0),
                    if entering { 1.0 } else { 0.0 },
                );
            }
        }
    }

    pub fn field_run(&mut self, actors: &mut ActorStore, flag: bool) {
        self.dirty |= flag != self.last_flag;
        if !self.dirty {
            return;
        }
        self.dirty = false;
        if flag || !self.last_flag {
            let ids: Vec<_> = (0..ACTOR_SLOTS)
                .filter_map(|i| actors.id_at_index(i))
                .collect();
            for id in ids {
                self.check_one(actors, id);
            }
        } else {
            self.enter_all(actors);
        }
        self.last_flag = flag;
    }

    fn check_one(&mut self, actors: &mut ActorStore, id: ActorId) {
        let index = usize::from(id.index);
        let Some(actor) = actors.get(id) else { return };

        if !actor.data_attached
            || matches!(actor.attachment, Some(Attachment::CharacterBone { .. }))
            || (4001..4300).contains(&actor.number)
            || actor.packed & !0xff != 0
        {
            return;
        }

        let leave = !self.enter.is_empty()
            && !self
                .enter
                .contains(&(actor.number, (actor.packed & 0xff) as u8));
        let bits = self.slots[index];
        if bits & DECIDED != 0 && (bits & LEFT != 0) == leave {
            return;
        }
        if leave {
            if actor.event_leave_hold {
                self.dirty = true;
                self.slots[index] = bits | DEFERRED;
                return;
            }
            if (self.fade_mode && bits & ATTACHED_DURING_EVENT == 0) || bits & DEFERRED != 0 {
                self.slots[index] = bits | FADING;
                Self::fade(actors, id, false);
            } else {
                self.slots[index] = bits & !ATTACHED_DURING_EVENT;
                self.leave_one(actors, id);
            }
            self.slots[index] &= !DEFERRED;
        } else if bits & LEFT != 0 {
            self.slots[index] &= !(FADING | ATTACHED_DURING_EVENT);
            self.enter_one(actors, index);
        }
        self.slots[index] = (self.slots[index] | DECIDED) & !LEFT;
        if leave {
            self.slots[index] |= LEFT;
        }
    }

    fn leave_one(&mut self, actors: &mut ActorStore, id: ActorId) {
        let index = usize::from(id.index);
        if actors
            .get(id)
            .is_some_and(|a| a.data_attached && !a.render.no_render)
        {
            self.slots[index] |= MANAGER_HID;
            actors.set_no_render_with_children(id, true);
        }
        if let Some(actor) = actors.get_mut(id) {
            actor.event_leave_paused = true;
            self.pending_pauses.push((id, true));
        }
    }

    fn enter_one(&mut self, actors: &mut ActorStore, index: usize) {
        let Some(id) = actors.id_at_index(index) else {
            return;
        };
        if self.slots[index] & MANAGER_HID != 0 {
            self.slots[index] &= !MANAGER_HID;
            actors.set_no_render_with_children(id, false);
        }
        if let Some(actor) = actors.get_mut(id) {
            actor.event_leave_paused = false;
            self.pending_pauses.push((id, false));
        }
        if self.fade_mode && self.slots[index] & LEFT != 0 {
            Self::fade(actors, id, true);
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/event_leave/tests.rs"]
mod tests;
