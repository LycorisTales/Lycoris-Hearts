use super::{World, game_mode::CampSound};
use lycoris_formats::item_parameters::ItemParameters;
use std::io;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct EquipRow {
    pub item: u16,
    pub index: u8,
    pub subslot: u8,
    pub equipped: bool,
    /// HP maximum, attack, defense, evasion, luck. None is an unresolved
    /// P24 effect preview; it must not be presented as an unchanged result.
    pub delta: Option<[i32; 5]>,
}

/// A list's scroll hand. Its travel is the list's last anchor row minus its
/// first, plus the inclusive endpoint: 225 for the equipment PAF 140 rows
/// 5..12. The PAF 364 hand is 32 wide.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct EquipmentScrollHand {
    pub x_bits: u32,
    pub y_bits: u32,
    target_bits: u32,
    speed_bits: u32,
    selected: u8,
    pub animation: u8,
    pub clock_bits: u32,
    paused: bool,
    changed: bool,
    #[serde(default = "equipment_span_bits")]
    span_bits: u32,
}
const fn equipment_span_bits() -> u32 {
    225.0f32.to_bits()
}
impl Default for EquipmentScrollHand {
    fn default() -> Self {
        Self::with_span(225)
    }
}
impl EquipmentScrollHand {
    /// A hand whose rows travel `span`.
    #[must_use]
    pub const fn with_span(span: u16) -> Self {
        Self {
            x_bits: (-42.0f32).to_bits(),
            y_bits: 0,
            target_bits: 0,
            speed_bits: 0,
            selected: u8::MAX,
            animation: 4,
            clock_bits: 0,
            paused: false,
            changed: true,
            span_bits: (span as f32).to_bits(),
        }
    }
    /// A list's reset binds new rows: the travel changes, the selection is
    /// forgotten and the speed stops; the position stays.
    pub fn rebind(&mut self, span: u16) {
        self.span_bits = f32::from(span).to_bits();
        self.selected = u8::MAX;
        self.speed_bits = 0;
    }
    fn play(&mut self, animation: u8) {
        if self.animation != animation {
            self.animation = animation;
            self.clock_bits = 0;
            self.paused = false;
        }
    }
    pub(crate) fn tick(
        &mut self,
        count: u8,
        selected: u8,
        moving: bool,
        working: bool,
        delta: f32,
    ) {
        let mut x = f32::from_bits(self.x_bits);
        let mut y = f32::from_bits(self.y_bits);
        if self.selected != selected {
            // R5900 uses finite saturation for division by zero. At the
            // sole/empty stop its multiplied index is zero, hence y=0.
            let target = if count > 1 {
                f32::from_bits(self.span_bits) / f32::from(count - 1) * f32::from(selected)
            } else {
                0.0
            };
            self.target_bits = target.to_bits();
            self.speed_bits = f32::from_bits(self.speed_bits)
                .max((target - y).abs() / 10.0)
                .to_bits();
            if x == -42.0 {
                y = target;
            }
            // The animation plays only when the previous index is -1.
            if self.selected == u8::MAX && count != 0 {
                self.play(2);
            }
            self.selected = selected;
            self.changed = true;
            self.paused = false;
        }
        if working {
            if !moving {
                x = (x + 4.0 * delta).min(0.0);
            }
        } else {
            x = (x - 4.0 * delta).max(-42.0);
        }
        let target = f32::from_bits(self.target_bits);
        let step = f32::from_bits(self.speed_bits) * delta;
        if y < target {
            self.play(2);
            y = (y + step).min(target);
        } else if y > target {
            self.play(0);
            y = (y - step).max(target);
        } else if selected == 0 || selected + 1 == count {
            self.play(4);
            self.changed = true;
        }
        if y == target {
            self.speed_bits = 0;
        }
        if !self.changed {
            self.paused = true;
        }
        self.changed = false;
        if !self.paused {
            self.clock_bits = (f32::from_bits(self.clock_bits) + delta).to_bits();
        }
        self.x_bits = x.to_bits();
        self.y_bits = y.to_bits();
    }
    pub(crate) fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        for value in [
            self.x_bits,
            self.y_bits,
            self.target_bits,
            self.speed_bits,
            u32::from(self.selected),
            u32::from(self.animation),
            self.clock_bits,
            u32::from(self.paused),
            u32::from(self.changed),
        ] {
            fold(value);
        }
    }
}

#[serde_with::serde_as]
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PersonalEquipment {
    #[serde_as(as = "[_; crate::inventory::TOTAL_CAPACITY]")]
    pub rows: [EquipRow; crate::inventory::TOTAL_CAPACITY],
    pub count: u8,
    pub selected: u8,
    pub top: u8,
    pub slot: u8,
    pub kind: u8,
    pub old_item: u16,
    pub working: bool,
    pub commit_pending: bool,
    pub clock_bits: u32,
    pub exit_bits: Option<u32>,
    pub move_bits: u32,
    pub detail_bits: Option<u32>,
    pub detail_exit_bits: Option<u32>,
    /// An older detail still playing its exit when a newer one closed (the
    /// Square guard lets one open while another leaves).
    #[serde(default)]
    pub detail_exit_older_bits: Option<u32>,
    /// The item each detail window holds (it takes the row's item when it
    /// opens): open, exiting, older exiting.
    #[serde(default)]
    pub detail_items: [u16; 3],
    /// Which detail window each of `detail_items` is (open, exit, older),
    /// kept through its exit, so its Camp text stays its own.
    #[serde(default)]
    pub detail_serials: [u32; 3],
    /// Where each exiting detail's entry stood when it was deleted (older,
    /// newer): its exit plays on from that pose.
    #[serde(default)]
    detail_exit_entries: [u32; 2],
    pub scroll: Option<(u8, bool, u32)>,
    pub hand: EquipmentScrollHand,
}
impl PersonalEquipment {
    /// A cursor-stop list without equipment contents. Skills and Commands
    /// use the same navigation rules.
    pub(super) fn navigation(count: u8, selected: u8, top: u8) -> Self {
        Self {
            rows: [EquipRow::default(); crate::inventory::TOTAL_CAPACITY],
            count,
            selected,
            top,
            slot: 0,
            kind: 0,
            old_item: 0,
            working: true,
            commit_pending: false,
            clock_bits: 0,
            exit_bits: None,
            move_bits: 0,
            detail_bits: None,
            detail_exit_bits: None,
            detail_exit_older_bits: None,
            detail_items: [0; 3],
            detail_serials: [0; 3],
            detail_exit_entries: [0; 2],
            scroll: None,
            hand: EquipmentScrollHand::default(),
        }
    }
    pub fn open(
        inventory: &crate::inventory::PersonalInventory,
        table: &ItemParameters<'_>,
        slot: u8,
        old_item: u16,
    ) -> io::Result<Self> {
        let kind = if old_item == 0 {
            *[1, 2, 3, 3]
                .get(usize::from(slot))
                .ok_or_else(|| io::Error::other("invalid equipment slot"))?
        } else {
            table.record(u32::from(old_item))?.kind()
        };
        let mut list = Self {
            rows: [EquipRow::default(); crate::inventory::TOTAL_CAPACITY],
            count: 0,
            selected: 0,
            top: 0,
            slot,
            kind,
            old_item,
            working: true,
            commit_pending: false,
            clock_bits: 0,
            exit_bits: None,
            move_bits: 6.0f32.to_bits(),
            detail_bits: None,
            detail_exit_bits: None,
            detail_exit_older_bits: None,
            detail_items: [0; 3],
            detail_serials: [0; 3],
            detail_exit_entries: [0; 2],
            scroll: None,
            hand: EquipmentScrollHand::default(),
        };
        for index in 0..crate::inventory::TOTAL_CAPACITY as u32 {
            if let Some(item) = inventory.get(index) {
                if table.record(u32::from(item.item()))?.kind() == kind {
                    list.rows[usize::from(list.count)] = EquipRow {
                        item: item.item(),
                        index: index as u8,
                        subslot: item.0[3] >> 7,
                        equipped: item.equipped(),
                        delta: item.equipped().then_some([0; 5]),
                    };
                    list.count += 1;
                }
            }
        }
        Ok(list)
    }
    pub fn selected(&self) -> Option<EquipRow> {
        (self.selected < self.count).then(|| self.rows[usize::from(self.selected)])
    }
    /// The row under the cursor as the press handling reads it. Reloading the
    /// list zeroes every row and an empty list keeps one cursor point, so
    /// there it is row 0, zeros.
    pub fn cursor_row(&self) -> EquipRow {
        self.rows[usize::from(self.selected).min(self.rows.len() - 1)]
    }
    pub fn row(&self) -> u8 {
        self.selected - self.top
    }
    pub fn clock(&self) -> f32 {
        f32::from_bits(self.clock_bits)
    }
    pub fn exit_clock(&self) -> Option<f32> {
        self.exit_bits.map(f32::from_bits)
    }
    /// Where each exiting detail's entry stood when it was deleted: older,
    /// then newer (`detail_exit_older_bits`, `detail_exit_bits`).
    #[must_use]
    pub fn detail_exit_entries(&self) -> [f32; 2] {
        self.detail_exit_entries.map(f32::from_bits)
    }
    /// Closes the open detail: it plays its exit from where its entry stood.
    pub fn close_detail(&mut self) {
        let Some(entry) = self.detail_bits.take() else {
            return;
        };
        self.detail_exit_older_bits = self.detail_exit_bits.take();
        self.detail_exit_bits = Some(0);
        self.detail_exit_entries = [self.detail_exit_entries[1], entry];
        self.detail_items = [0, self.detail_items[0], self.detail_items[1]];
        self.detail_serials = [0, self.detail_serials[0], self.detail_serials[1]];
    }
    /// Detail windows this list holds in the window list (open or exiting).
    #[must_use]
    pub fn detail_windows(&self) -> usize {
        [
            self.detail_bits,
            self.detail_exit_bits,
            self.detail_exit_older_bits,
        ]
        .iter()
        .flatten()
        .count()
    }
    pub fn accepts_input(&self) -> bool {
        self.working
            && !self.commit_pending
            && self.scroll.is_none()
            && f32::from_bits(self.move_bits) <= 0.0
    }
    pub fn tick(&mut self, delta: f32) {
        self.hand.tick(
            self.count,
            self.selected,
            self.clock() < 9.0 || self.scroll.is_some(),
            self.working,
            delta,
        );
        // Deleted, the list's and info window's entries stop where they are.
        if self.exit_bits.is_none() {
            self.clock_bits = (self.clock() + delta).to_bits();
        }
        self.move_bits = (f32::from_bits(self.move_bits) - delta).max(0.0).to_bits();
        if let Some((top, down, clock)) = self.scroll {
            let clock = f32::from_bits(clock) + delta;
            self.scroll = (clock < 8.0).then_some((top, down, clock.to_bits()));
        }
        for clock in [
            &mut self.exit_bits,
            &mut self.detail_bits,
            &mut self.detail_exit_bits,
            &mut self.detail_exit_older_bits,
        ]
        .into_iter()
        .flatten()
        {
            *clock = (f32::from_bits(*clock) + delta).to_bits();
        }
        for exit in [&mut self.detail_exit_bits, &mut self.detail_exit_older_bits] {
            if exit.is_some_and(|clock| f32::from_bits(clock) >= 9.0) {
                *exit = None;
            }
        }
    }
    pub fn move_row(&mut self, down: bool, fresh: bool) -> bool {
        if self.count < 2 {
            return false;
        }
        let old = self.selected;
        let old_top = self.top;
        if self.count < 8 {
            self.selected = if down {
                (old + 1) % self.count
            } else {
                (old + self.count - 1) % self.count
            };
        } else {
            // Wrapping at a scroll boundary requires a fresh direction edge,
            // not the cursor's held repeat.
            self.selected = if down {
                if old + 1 == self.count && fresh {
                    0
                } else {
                    (old + 1).min(self.count - 1)
                }
            } else if old == 0 && fresh {
                self.count - 1
            } else {
                old.saturating_sub(1)
            };
        }
        self.top = self
            .top
            .min(self.selected)
            .max(self.selected.saturating_sub(7));
        if old.abs_diff(self.selected) == 1 && old_top != self.top {
            self.scroll = Some((old_top, down, 0));
        }
        if old != self.selected {
            self.move_bits = 6.0f32.to_bits();
        }
        old != self.selected
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        self.hand.fold_digest(fold);
        fold(u32::from(self.scroll.is_some()));
        if let Some((top, down, clock)) = self.scroll {
            fold(u32::from(top));
            fold(u32::from(down));
            fold(clock);
        }
        for value in [
            u32::from(self.count),
            u32::from(self.selected),
            u32::from(self.top),
            u32::from(self.slot),
            u32::from(self.kind),
            u32::from(self.old_item),
            u32::from(self.working),
            u32::from(self.commit_pending),
            self.clock_bits,
            self.exit_bits.unwrap_or(u32::MAX),
            self.move_bits,
            self.detail_bits.unwrap_or(u32::MAX),
            self.detail_exit_bits.unwrap_or(u32::MAX),
            self.detail_exit_older_bits.unwrap_or(u32::MAX),
            u32::from(self.detail_items[0]),
            u32::from(self.detail_items[1]),
            u32::from(self.detail_items[2]),
            self.detail_exit_entries[0],
            self.detail_exit_entries[1],
        ] {
            fold(value);
        }
        for row in &self.rows[..usize::from(self.count)] {
            fold(u32::from(row.item));
            fold(u32::from(row.index));
            fold(u32::from(row.subslot));
            fold(u32::from(row.equipped));
            fold(u32::from(row.delta.is_some()));
            if let Some(delta) = row.delta {
                for value in delta {
                    fold(value as u32);
                }
            }
        }
    }
    /// The shared camp pager on eight rows: a page keeps the
    /// visible cursor row; at the last/first page it first moves to the
    /// end/start, then only a fresh press wraps. True (a single row too)
    /// plays the cursor sound.
    pub fn page(&mut self, next: bool, fresh: bool) -> bool {
        let Some((top, selected)) = crate::message::list_navigation::scroll_page(
            usize::from(self.top),
            usize::from(self.selected),
            usize::from(self.count),
            8,
            next,
            fresh,
        ) else {
            return false;
        };
        let before = (self.top, self.selected);
        self.top = top as u8;
        self.selected = selected as u8;
        if before != (self.top, self.selected) {
            self.move_bits = 6.0f32.to_bits();
        }
        true
    }
}

impl World {
    fn camp_equipment_in_battle(&self) -> bool {
        self.session_seed
            .as_ref()
            .is_some_and(|seed| seed.state.flags.get(220))
    }

    /// Camp's disarm and display of special effects use the same main effect
    /// owner as battle scripts. Only the live instance-zero actor receives the
    /// effect; the field collection is a different owner.
    fn camp_battle_equipment_effect(
        &mut self,
        character: u16,
        id: u32,
        value: u32,
        abort: bool,
        mut random: Option<&mut crate::rng::EngineRandom>,
    ) -> io::Result<()> {
        if id == 0 {
            return Ok(());
        }
        let actor = self
            .battle
            .characters
            .iter()
            .find(|actor| {
                actor.order.character == u32::from(character) && actor.order.instance as u8 == 0
            })
            .map(|actor| actor.actor)
            .ok_or_else(|| {
                io::Error::other("battle equipment effect has no instance-zero actor")
            })?;
        let output = if abort {
            self.battle_abort_special_effect(
                actor,
                id,
                0xffff,
                Some(value),
                self.battle
                    .plugins
                    .get(&actor)
                    .is_some_and(|plugin| plugin.attached),
            )?
        } else {
            let subject = super::battle_effects::effect_subject(
                &self.battle.characters,
                &self.battle.parameters,
                &self.battle.progression,
                actor,
            )?;
            let frame = self.battle_effect_frame(false);
            self.battle.effects.execute_equipment(
                crate::combat::effects::EffectRequest {
                    id,
                    value,
                    executor: Some(subject.identity),
                    target: subject.identity,
                    damage: 0,
                    // Displaying the effect zeroes all nine parameter words
                    // before assigning its two identities, ID and value.
                    aux: 0,
                    result_flags: [0; 2],
                },
                &subject,
                frame,
                random
                    .as_deref_mut()
                    .ok_or_else(|| io::Error::other("battle equipment effect needs shared RNG"))?,
            )?
        };
        self.battle_apply_effect_output_with_random(output, random)?;
        Ok(())
    }

    fn camp_apply_equipment_effect(
        &mut self,
        assets: &mut dyn super::EventAssets,
        interpreter: Option<&mut crate::interpreter::Interpreter>,
        character: u16,
        effect: (u32, u32),
        abort: bool,
    ) -> io::Result<()> {
        if effect.0 == 0 {
            return Ok(());
        }
        if self.camp_equipment_in_battle() {
            match interpreter {
                Some(interpreter) => {
                    self.camp_battle_equipment_effect(
                        character,
                        effect.0,
                        effect.1,
                        abort,
                        Some(&mut interpreter.random),
                    )?;
                    // Execute/Abort invokes its effect hooks synchronously,
                    // before the following compact-index or model operation.
                    self.battle_flush_effects_with_scripts(assets, interpreter)?;
                }
                None => {
                    self.camp_battle_equipment_effect(character, effect.0, effect.1, abort, None)?;
                    if !self.battle.progression.pending_effects.is_empty() {
                        return Err(io::Error::other(
                            "battle equipment hooks need the live interpreter",
                        ));
                    }
                }
            }
        } else {
            // With no effect manager both calls skip the effect and the equip
            // goes on; neither has a refusing arm. An effect whose class is
            // not implemented is left out the same way, so a mod-authored
            // ID never blocks the equip.
            let owned = self
                .special_effects
                .as_ref()
                .is_some_and(|manager| manager.equipment_owned);
            if !owned || !super::equipment_effects::supported(effect.0) {
                self.note_once_dynamic(
                    format!("camp.equipment.effect_left_out:{:#06x}:{owned}", effect.0),
                    "camp.equipment.effect_left_out",
                    format!(
                        "equipment special effect {:#06x} is not {} for character {character}: {}; the item is equipped without it",
                        effect.0,
                        if abort { "aborted" } else { "installed" },
                        if owned {
                            "its field class is not ported"
                        } else {
                            "this session has no owned field effect manager"
                        },
                    ),
                    None,
                );
                return Ok(());
            }
            // The equipment special effect shares the global random stream
            // and the 2082 forms with every other effect caller.
            let random = interpreter.map(|interpreter| &mut interpreter.random);
            let mut host = self.field_effect_host(assets, random);
            let state = &mut self.session_seed.as_mut().unwrap().state;
            state.config.set_world_clock(self.map.world_clock);
            let effects = self
                .special_effects
                .as_mut()
                .ok_or_else(|| io::Error::other("field equipment effect manager absent"))?;
            if abort {
                effects.abort_equipment_effect(state, u32::from(character), effect.0, effect.1)?;
            } else {
                effects.execute_equipment_effect(
                    state,
                    u32::from(character),
                    effect.0,
                    effect.1,
                    &mut host,
                )?;
            }
        }
        Ok(())
    }

    pub(super) fn normalize_camp_accessories(&mut self) -> io::Result<()> {
        let Some(child) = self.game_mode.menu.status_personal else {
            return Ok(());
        };
        let Some(seed) = self.session_seed.as_mut() else {
            return Ok(());
        };
        if child.character != seed.state.config.current_character() {
            return Ok(());
        }
        let table = ItemParameters::parse(&seed.resources.item_parameters, 1024)?;
        let Some(person) = seed.state.people.get_mut(u32::from(child.character)) else {
            return Ok(());
        };
        let mut indices = Vec::new();
        for (index, item) in person.inventory.entries().enumerate() {
            if item.equipped() && table.record(u32::from(item.item()))?.kind() == 3 {
                indices.push((index as u32, item.0[3] >> 7));
                if indices.len() == 2 {
                    break;
                }
            }
        }
        match indices.as_slice() {
            [(first, bit)] if *bit != 0 => person.inventory.get_mut(*first).unwrap().0[3] &= !0x80,
            [(first, a), (second, b)] if a == b => {
                if *a == 1 {
                    person.inventory.get_mut(*first).unwrap().0[3] &= !0x80;
                } else {
                    person.inventory.get_mut(*second).unwrap().0[3] |= 0x80;
                }
            }
            _ => {}
        }
        Ok(())
    }
    #[cfg(test)]
    pub(super) fn open_camp_equipment(&mut self) -> io::Result<()> {
        self.open_camp_equipment_with_random(None)
    }

    pub(super) fn open_camp_equipment_with_scripts(
        &mut self,
        interpreter: &mut crate::interpreter::Interpreter,
    ) -> io::Result<()> {
        self.open_camp_equipment_with_random(Some(&mut interpreter.random))
    }

    fn open_camp_equipment_with_random(
        &mut self,
        mut random: Option<&mut crate::rng::EngineRandom>,
    ) -> io::Result<()> {
        let in_battle = self.camp_equipment_in_battle();
        if !in_battle {
            self.require_field_effect_context()?;
        }
        let Some(personal) = self.game_mode.menu.status_personal else {
            return Ok(());
        };
        let Some(facts) = self.game_mode.menu.personal_facts.as_ref() else {
            return Ok(());
        };
        let seed = self
            .session_seed
            .as_ref()
            .ok_or_else(|| io::Error::other("equipment needs session inventory"))?;
        let person = seed
            .state
            .people
            .get(u32::from(personal.character))
            .ok_or_else(|| io::Error::other("equipment person absent"))?;
        let table = ItemParameters::parse(&seed.resources.item_parameters, 1024)?;
        let slot = personal.focus - 3;
        let mut list = PersonalEquipment::open(
            &person.inventory,
            &table,
            slot,
            facts.equipment[usize::from(slot)].unwrap_or(0),
        )?;
        let old_index = list.rows[..usize::from(list.count)]
            .iter()
            .find(|old| {
                old.equipped
                    && old.item == list.old_item
                    && (list.kind != 3 || old.subslot + 2 == list.slot)
            })
            .map(|old| u32::from(old.index));
        let old_parameter = table.record(u32::from(list.old_item))?;
        let stats = |person: &crate::personal::PersonalData| -> io::Result<[i32; 5]> {
            let value = super::party_roster_entry(
                personal.character,
                person,
                &table,
                None,
                None,
                true,
                false,
            )?
            .info;
            Ok([
                value.max_hp as i32,
                value.strength as i32,
                value.defense as i32,
                value.evasion as i32,
                value.luck as i32,
            ])
        };
        let before = stats(person)?;
        for row in &mut list.rows[..usize::from(list.count)] {
            if row.equipped {
                continue;
            }
            let new_parameter = table.record(u32::from(row.item))?;
            let mut preview_state = seed.state.clone();
            preview_state.config.set_world_clock(self.map.world_clock);
            if old_parameter.special_effect() != 0 || new_parameter.special_effect() != 0 {
                if in_battle {
                    let mut preview = self.clone();
                    preview.camp_battle_equipment_effect(
                        personal.character,
                        u32::from(old_parameter.special_effect()),
                        old_parameter.effect_parameter(),
                        true,
                        random.as_deref_mut(),
                    )?;
                    preview.camp_battle_equipment_effect(
                        personal.character,
                        u32::from(new_parameter.special_effect()),
                        new_parameter.effect_parameter(),
                        false,
                        random.as_deref_mut(),
                    )?;
                    preview_state = preview
                        .session_seed
                        .take()
                        .ok_or_else(|| io::Error::other("equipment preview lost its session seed"))?
                        .state;
                } else {
                    let Some(mut effects) =
                        self.special_effects.clone().filter(|e| e.equipment_owned)
                    else {
                        continue;
                    };
                    // The status difference temporarily removes the old effect
                    // and installs the previewed one. Isolate this preview
                    // so even HP clamping/element-list churn cannot leak to play.
                    let mut host =
                        super::equipment_effects::FieldEffectHost::new(random.as_deref_mut(), None);
                    if effects
                        .abort_equipment_effect(
                            &mut preview_state,
                            u32::from(personal.character),
                            u32::from(old_parameter.special_effect()),
                            old_parameter.effect_parameter(),
                        )
                        .is_err()
                        || effects
                            .execute_equipment_effect(
                                &mut preview_state,
                                u32::from(personal.character),
                                u32::from(new_parameter.special_effect()),
                                new_parameter.effect_parameter(),
                                &mut host,
                            )
                            .is_err()
                    {
                        continue;
                    }
                }
            }
            let preview = preview_state
                .people
                .get_mut(u32::from(personal.character))
                .unwrap();
            if let Some(index) = old_index {
                preview.inventory.get_mut(index).unwrap().0[3] &= !1;
            }
            preview.inventory.get_mut(u32::from(row.index)).unwrap().0[3] |= 1;
            let after = stats(preview)?;
            row.delta = Some(std::array::from_fn(|i| after[i] - before[i]));
        }
        self.game_mode
            .menu
            .status_personal
            .as_mut()
            .unwrap()
            .open_equipment(list);

        self.play_camp_sound(CampSound::Ok);
        Ok(())
    }
    /// The status page and its equipment list share the item-description child.
    /// Consume the closing input here so it cannot also leave the status page.
    pub(super) fn run_camp_personal_detail(&mut self, pressed: u16) -> bool {
        let menu = &mut self.game_mode.menu;
        let windows = menu.camp_detail_windows();
        let Some(personal) = menu.status_personal.as_mut() else {
            return false;
        };
        // Only an open detail takes the press; one playing its exit no longer
        // holds the window.
        if personal.info.detail_open() {
            if pressed & !4 != 0 && personal.info.close_detail() && pressed & 0xef0f != 0 {
                self.play_camp_sound(CampSound::Ok);
            }
            return true;
        }
        // The equipment selection tests confirm before Square; confirm on a slot
        // always acts (equip list or Warning).
        if pressed & crate::pad::SQUARE == 0
            || pressed & crate::pad::confirm_button() != 0
            || !matches!(personal.focus, 3..=6)
            || personal.focus_move() > 0.0
        {
            return false;
        }
        let item = menu
            .personal_facts
            .as_ref()
            // Square inspects the selected member's gear.
            // The hero/flag530 restrictions only guard confirm's equip branch.
            .and_then(|facts| facts.equipment[usize::from(personal.focus - 3)])
            .unwrap_or(0);
        // An empty slot (item 0) returns silently, and so does a window list
        // already holding two detail windows; only a created detail plays OK.
        if windows < 2 && personal.info.open_detail(item) {
            self.play_camp_sound(CampSound::Ok);
        }
        true
    }

    pub(super) fn run_camp_equipment(
        &mut self,
        pressed: u16,
        directions: u16,
        fresh: u16,
    ) -> io::Result<()> {
        use crate::pad::*;
        let windows = self.game_mode.menu.camp_detail_windows();
        // The character manager's loading test walks every character slot
        // (with its person children); while any read is pending confirm is not
        // taken and the press goes on to the cancel/Square/L2/R2 tests.
        let loading = self
            .actors
            .iter()
            .any(|actor| !self.battle_loader_resources_ready(actor.id));
        let Some(list) = self
            .game_mode
            .menu
            .status_personal
            .as_mut()
            .and_then(|p| p.equipment.as_mut())
        else {
            return Ok(());
        };
        if !list.accepts_input() {
            return Ok(());
        }
        let mut sounds = Vec::new();
        if list.detail_bits.is_some() {
            if pressed & !4 != 0 {
                list.close_detail();
                if pressed & 0xef0f != 0 {
                    sounds.push(CampSound::Ok);
                }
            }
        } else {
            // The equipment list's press handling is an else-if chain on the
            // new press: Confirm, cancel and Square return before the fits guard
            // and L2/R2. From eight rows the camp scroll pages, and the camp
            // cursor pages on the repeat word (`directions`) after the press
            // unless it stopped the window. A warning confirm keeps the page.
            let bound = list.count >= 8;
            let slot = list.selected.saturating_sub(list.top);
            // Up at the top point and Down at the bottom point scroll a row
            // before L2/R2.
            let edge =
                bound && (directions & UP != 0 && slot == 0 || directions & DOWN != 0 && slot == 7);
            let page = if edge {
                None
            } else {
                crate::message::list_navigation::shoulder_page_bound(bound, pressed, directions)
            };
            let (pushed, kept) = if pressed & confirm_button() != 0 && !loading {
                // Only the row's equipped byte warns; an empty list's zero row
                // commits.
                if list.cursor_row().equipped {
                    sounds.push(CampSound::Warning);
                    (true, true)
                } else {
                    list.commit_pending = true;
                    (true, false)
                }
            } else if pressed & cancel_button() != 0 {
                list.working = false;
                sounds.push(CampSound::Cancel);
                (true, false)
            } else if pressed & SQUARE != 0 {
                // Item 0 warns; the list and the detail entry return silently
                // while two detail windows exist.
                if let Some(row) = list.selected().filter(|row| row.item != 0) {
                    if windows < 2 {
                        list.detail_bits = Some(0);
                        list.detail_items[0] = row.item;
                        list.detail_serials[0] = list
                            .detail_serials
                            .iter()
                            .max()
                            .map_or(0, |serial| serial.wrapping_add(1));
                        sounds.push(CampSound::Ok);
                        // The cursor stays free here and keeps paging behind
                        // the detail, which holds its own item.
                        (true, true)
                    } else {
                        (true, true)
                    }
                } else {
                    sounds.push(CampSound::Warning);
                    (true, true)
                }
            } else {
                (false, true)
            };
            if let Some((next, new_press)) = page {
                // A page takes the frame's directions; a true page plays the
                // camp cursor sound.
                if crate::message::list_navigation::page_survives(bound, pushed, kept)
                    && list.page(next, new_press)
                {
                    sounds.push(CampSound::Cursor);
                }
            } else if !pushed
                && directions & (UP | DOWN) != 0
                && list.move_row(directions & DOWN != 0, fresh & (UP | DOWN) != 0)
            {
                sounds.push(CampSound::Cursor);
            }
        }
        for sound in sounds {
            self.play_camp_sound(sound);
        }
        Ok(())
    }
    /// Asset-aware continuation in the same scene Run, before any inventory
    /// mutation. A missing P24 effect/model owner remains an explicit stop.
    fn camp_effect_aliases_from_interpreter(
        &mut self,
        interpreter: Option<&crate::interpreter::Interpreter>,
    ) {
        if let (Some(interpreter), Some(seed)) = (interpreter, self.session_seed.as_mut()) {
            seed.state
                .set_hero_speed_setting(interpreter.values.global[52] as i32);
            for flag in super::special_effects::field_effect_flags() {
                seed.state
                    .set_config_event_flag(flag, interpreter.flags.get(flag));
            }
        }
    }

    fn camp_effect_aliases_to_interpreter(
        &self,
        interpreter: Option<&mut crate::interpreter::Interpreter>,
    ) {
        if let (Some(interpreter), Some(seed)) = (interpreter, self.session_seed.as_ref()) {
            interpreter.values.global[52] = seed.state.global_values[52];
            for flag in super::special_effects::field_effect_flags() {
                interpreter.flags.set(flag, seed.state.flags.get(flag));
            }
        }
    }

    fn camp_equipment_transaction(
        &mut self,
        assets: &mut dyn super::EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
        operation: impl FnOnce(
            &mut World,
            &mut dyn super::EventAssets,
            Option<&mut crate::interpreter::Interpreter>,
        ) -> io::Result<()>,
    ) -> io::Result<()> {
        let snapshot = interpreter.as_deref().map(|interpreter| {
            (
                interpreter.transaction_snapshot(),
                interpreter.trace().len(),
            )
        });
        let mut staged = self.clone();
        staged.camp_effect_aliases_from_interpreter(interpreter.as_deref());
        let defaults = staged.slot_defaults;
        let family = staged.current_family;
        match operation(&mut staged, assets, interpreter.as_deref_mut()) {
            Ok(()) => {
                staged.camp_effect_aliases_from_interpreter(interpreter.as_deref());
                staged.slot_defaults = defaults;
                staged.current_family = family;
                *self = staged;
                Ok(())
            }
            Err(error) => {
                if let (Some(interpreter), Some((saved, trace_len))) = (interpreter, snapshot) {
                    interpreter.rollback(saved, trace_len);
                }
                assets.set_packing_files(&self.packing_files);
                Err(error)
            }
        }
    }

    pub fn commit_camp_equipment(&mut self, assets: &mut dyn super::EventAssets) -> io::Result<()> {
        self.commit_camp_equipment_with_scripts(assets, None)
    }

    pub fn commit_camp_equipment_with_scripts(
        &mut self,
        assets: &mut dyn super::EventAssets,
        interpreter: Option<&mut crate::interpreter::Interpreter>,
    ) -> io::Result<()> {
        if !self
            .game_mode
            .menu
            .status_personal
            .and_then(|p| p.equipment)
            .is_some_and(|list| list.commit_pending)
        {
            return Ok(());
        }
        // The press performs inventory, effect and model work in one call.
        // Resource errors are host failures, not successful game selections.
        // Publish the complete world only after that call succeeds; source
        // asset caches may warm, but no inventory/actor/event escapes on error.
        self.camp_equipment_transaction(assets, interpreter, |staged, assets, interpreter| {
            staged.commit_camp_equipment_inner(assets, interpreter)
        })
    }

    fn commit_camp_equipment_inner(
        &mut self,
        assets: &mut dyn super::EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
    ) -> io::Result<()> {
        let in_battle = self.camp_equipment_in_battle();
        if !in_battle {
            self.require_field_effect_context()?;
        }
        let Some(personal) = self.game_mode.menu.status_personal else {
            return Ok(());
        };
        let Some(list) = personal.equipment.filter(|list| list.commit_pending) else {
            return Ok(());
        };
        let row = list.cursor_row();
        let seed = self
            .session_seed
            .as_ref()
            .ok_or_else(|| io::Error::other("equipment seed absent"))?;
        let item_source = seed.resources.item_parameters.clone();
        let table = ItemParameters::parse(&item_source, 1024)?;
        let person = seed
            .state
            .people
            .get(u32::from(personal.character))
            .ok_or_else(|| io::Error::other("equipment person absent"))?;
        let old_index = list.rows[..usize::from(list.count)]
            .iter()
            .find(|old| {
                old.equipped
                    && old.item == list.old_item
                    && (list.kind != 3 || old.subslot + 2 == list.slot)
            })
            .map(|old| u32::from(old.index));
        let new_parameter = table.record(u32::from(row.item))?;
        let old_parameter = table.record(u32::from(list.old_item))?;
        // The press never tests an effect before or after the equip: disarm
        // and display return nothing it reads. An effect that cannot run here
        // is left out below, per item.
        let armor = (personal.character == 1
            && list.kind == 2
            && new_parameter.modeling_value() != u16::from(person.armor_model()))
        .then_some((new_parameter.modeling_value(), person.armor_model()));
        let old_effect = (
            u32::from(old_parameter.special_effect()),
            old_parameter.effect_parameter(),
        );
        let new_effect = (
            u32::from(new_parameter.special_effect()),
            new_parameter.effect_parameter(),
        );
        // Each compact index is mutated before that item's effect callback.
        // The surrounding World transaction makes host errors atomic without
        // combining these two mutation phases. Only a nonzero old item
        // unequips and disarms. The row search leaves index 0 when no equipped
        // row holds the old item, and index 0 is then unequipped.
        if list.old_item != 0 {
            crate::equipment::set_equipped_index(
                self.session_seed
                    .as_mut()
                    .ok_or_else(|| io::Error::other("equipment commit lost its session seed"))?
                    .state
                    .people
                    .get_mut(u32::from(personal.character))
                    .map(|person| &mut person.inventory),
                &table,
                u32::from(personal.character),
                old_index.unwrap_or(0),
                0,
                false,
                |_| Ok(()),
            )?;
            self.camp_apply_equipment_effect(
                assets,
                interpreter.as_deref_mut(),
                personal.character,
                old_effect,
                true,
            )?;
        }
        let result = crate::equipment::set_equipped_index(
            self.session_seed
                .as_mut()
                .ok_or_else(|| io::Error::other("equipment commit lost its session seed"))?
                .state
                .people
                .get_mut(u32::from(personal.character))
                .map(|person| &mut person.inventory),
            &table,
            u32::from(personal.character),
            u32::from(row.index),
            2,
            false,
            |_| Ok(()),
        )?;
        // The equip's result is not read: an empty row 0 (-1) or a
        // non-equippable one (-2) changes nothing and the commit goes on
        // (display the effect, equip every type, close with OK).
        let _ = result;
        self.camp_apply_equipment_effect(
            assets,
            interpreter.as_deref_mut(),
            personal.character,
            new_effect,
            false,
        )?;
        // Effects precede the model callbacks, so expose their aliases now.
        self.camp_effect_aliases_to_interpreter(interpreter.as_deref_mut());
        self.apply_equipment_with_scripts(
            assets,
            interpreter.as_deref_mut(),
            crate::equipment::EquipmentRequest {
                character: personal.character,
                variant: 0,
                item: row.item,
                update_inventory_equipment: false,
                equipment_flags: 0,
                display_type: list.kind,
                // Battle weapons pass direct display mode 1 and others mode 2.
                // EquipmentRequest encodes that display mode plus one (the EVD
                // zero means no call).
                display_operation: if in_battle && list.kind == 1 { 2 } else { 3 },
            },
        )?;
        // An accessory writes its slot bit only for the current character,
        // into whatever inventory row the list row names; no item info (an
        // empty row 0) skips it.
        let current = self
            .session_seed
            .as_ref()
            .map(|seed| seed.state.config.current_character());
        if list.kind == 3
            && current == Some(personal.character)
            && let Some(item) = self
                .session_seed
                .as_mut()
                .and_then(|seed| seed.state.people.get_mut(u32::from(personal.character)))
                .and_then(|person| person.inventory.get_mut(u32::from(row.index)))
        {
            item.0[3] = (item.0[3] & !0x80) | ((list.slot.saturating_sub(2) & 1) << 7);
        }
        if let Some((model, worn)) = armor {
            if in_battle {
                // The low byte is stored, then the field detach/load/idle
                // branch is skipped while config flag 220 is set.
                self.session_seed
                    .as_mut()
                    .ok_or_else(|| io::Error::other("battle armor commit lost its session seed"))?
                    .state
                    .people
                    .get_mut(1)
                    .ok_or_else(|| io::Error::other("battle armor commit hero is absent"))?
                    .set_armor_model(model as u8);
            } else {
                self.reload_camp_armor(assets, interpreter.as_deref_mut(), model, worn)?;
            }
        }
        self.camp_effect_aliases_from_interpreter(interpreter.as_deref());
        let list = self
            .game_mode
            .menu
            .status_personal
            .as_mut()
            .unwrap()
            .equipment
            .as_mut()
            .unwrap();
        list.commit_pending = false;
        list.working = false;
        self.play_camp_sound(CampSound::Ok);
        Ok(())
    }

    fn camp_actor_call(
        &mut self,
        assets: &mut dyn super::EventAssets,
        interpreter: Option<&mut crate::interpreter::Interpreter>,
        call: crate::commands::actor_semantics::Call,
    ) -> io::Result<()> {
        if !self.camp_actor_call_result(assets, interpreter, call)? {
            return Err(crate::accuracy::UnsupportedBehavior::new(
                "FL02",
                "camp equipment character call has no live owner",
                self.tick,
            )
            .into_error());
        }
        Ok(())
    }

    /// The call with the game's success flag, for callers that drop it.
    fn camp_actor_call_result(
        &mut self,
        assets: &mut dyn super::EventAssets,
        interpreter: Option<&mut crate::interpreter::Interpreter>,
        call: crate::commands::actor_semantics::Call,
    ) -> io::Result<bool> {
        let origin = super::RequestOrigin {
            tick: self.tick,
            slot: 0,
            mode: 0,
            script: 0,
        };
        let defaults = self.slot_defaults;
        let family = self.current_family;
        let result =
            self.apply_call_with_scripts(assets, origin, 0x20, call, &mut None, None, interpreter);
        self.slot_defaults = defaults;
        self.current_family = family;
        result
    }

    /// Reloads the hero's armour model. Kept inside the staged World commit
    /// above. `worn` is the armour model byte read before the commit.
    fn reload_camp_armor(
        &mut self,
        assets: &mut dyn super::EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
        model: u16,
        worn: u8,
    ) -> io::Result<()> {
        use crate::commands::actor_semantics::{ActorRef, Call};
        let Some(id) = self.actors.find(1, 0) else {
            return Ok(());
        };
        let actor = ActorRef {
            index: u16::MAX,
            number: 1,
            variant: 0,
        };
        let mut detached = false;
        let loaded = camp_armor_selectors(model, worn, |selector| {
            // The armour model byte is stored before the load and not undone.
            self.session_seed
                .as_mut()
                .unwrap()
                .state
                .people
                .get_mut(1)
                .unwrap()
                .set_armor_model(selector as u8);
            // Detaching the data zeroed slot 1's set on the first pass, so the
            // retry reads 0 from the same word.
            let animation = if selector == 3 {
                3
            } else {
                self.actors
                    .get(id)
                    .unwrap()
                    .animation_slot(1)
                    .map_or(u32::from(!detached), |set| set & 0x3ff)
            };
            self.camp_actor_call(
                assets,
                interpreter.as_deref_mut(),
                Call::DetachData {
                    actor,
                    mode: u32::MAX,
                },
            )?;
            detached = true;
            let code = self.camp_armor_load(assets, interpreter.as_deref_mut(), id, selector)?;
            if code == 0 {
                // The animation load's return is not read.
                self.camp_actor_call_result(
                    assets,
                    interpreter.as_deref_mut(),
                    Call::LoadAnimationData {
                        actor,
                        slot: 1,
                        set: (0x800 | animation) as u16,
                    },
                )?;
            }
            Ok(code)
        })?;
        // The equipment-return bit is set only after a pending load.
        if loaded {
            self.game_mode.equipment_return_pending = true;
        }
        Ok(())
    }

    /// Loads the hero's model for `selector`, returning 0 pending, 1 same or
    /// resident, -1 no such selection in the character file, -2 clone.
    fn camp_armor_load(
        &mut self,
        assets: &mut dyn super::EventAssets,
        interpreter: Option<&mut crate::interpreter::Interpreter>,
        id: crate::actors::ActorId,
        selector: u16,
    ) -> io::Result<i32> {
        use crate::commands::actor_semantics::{ActorRef, Call, ModellingSelector};
        let tick = self.tick;
        let live = self.actors.get(id).unwrap();
        let file = live
            .file
            .ok_or_else(|| io::Error::other("camp armor has no character file"))?;
        let shared = assets.character_file_source_owned() || live.shared_model_load.is_some();
        // Selectors are bytes; a wider item-parameter modeling
        // value names no selection of the hero file.
        let Ok(byte) = u8::try_from(selector) else {
            return Ok(-1);
        };
        let exists = assets.model_selection_exists(file.disk, byte)?;
        // Warm the actual model bytes inside the staged transaction. The game's
        // pending-load completion still occurs at the next character stage.
        // A host read failure stays an error; it is not the game's -1.
        if exists == Some(true) && assets.model_read_complete(file.disk, byte)? != Some(true) {
            return Err(crate::accuracy::UnsupportedBehavior::new(
                "FL02",
                "camp armor model read not complete",
                tick,
            )
            .into_error());
        }
        if shared {
            return self.load_shared_actor_model_with_scripts(
                assets,
                interpreter,
                id,
                byte,
                1,
                false,
            );
        }
        match exists {
            Some(true) => {
                self.camp_actor_call(
                    assets,
                    interpreter,
                    Call::LoadModelingData {
                        actor: ActorRef {
                            index: u16::MAX,
                            number: 1,
                            variant: 0,
                        },
                        modelling: ModellingSelector::Literal(byte),
                        second: 1,
                        attach: false,
                    },
                )?;
                Ok(0)
            }
            Some(false) => Ok(-1),
            None => Err(crate::accuracy::UnsupportedBehavior::new(
                "FL02",
                "camp armor model existence unknown",
                tick,
            )
            .into_error()),
        }
    }

    /// Prepares the equipment return before the camp task publishes its
    /// release.
    pub fn prepare_camp_equipment_return(
        &mut self,
        assets: &mut dyn super::EventAssets,
    ) -> io::Result<()> {
        self.prepare_camp_equipment_return_with_scripts(assets, None)
    }

    pub fn prepare_camp_equipment_return_with_scripts(
        &mut self,
        assets: &mut dyn super::EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
    ) -> io::Result<()> {
        // The reload task is independent of the character run, which camp
        // holds. Continue this owner while exit 2 waits for attachment.
        self.battle_run_equipment_reload_tasks(assets, interpreter.as_deref_mut())?;
        if (!self.game_mode.equipment_return_pending && !self.camp_equipment_in_battle())
            || self.game_mode.menu.exit_stage != 1
            || self.fade.get(0).is_some_and(|fade| fade.working() == 1)
        {
            return Ok(());
        }
        self.camp_equipment_transaction(assets, interpreter, |staged, assets, interpreter| {
            staged.prepare_camp_equipment_return_inner(assets, interpreter)
        })
    }

    fn prepare_camp_equipment_return_inner(
        &mut self,
        assets: &mut dyn super::EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
    ) -> io::Result<()> {
        use crate::commands::actor_semantics::{ActorRef, Call};
        if self.camp_equipment_in_battle() {
            if self.game_mode.menu.exit_stage != 1
                || self.fade.get(0).is_some_and(|fade| fade.working() == 1)
                || self.game_mode.menu.battle_equipment_refreshed
            {
                return Ok(());
            }
            let current = self
                .session_seed
                .as_ref()
                .ok_or_else(|| io::Error::other("battle equipment return lost its session seed"))?
                .state
                .config
                .current_character();
            if let Some(actor) = self
                .battle
                .characters
                .iter()
                .find(|actor| {
                    actor.order.character == u32::from(current) && actor.order.instance as u8 == 0
                })
                .map(|actor| actor.actor)
            {
                // The menu's second exit stage makes this call even when no equipment changed.
                // Its flag is written only after a real actor was found.
                self.battle_camp_equipment_changed(assets, actor, interpreter)?;
                self.game_mode.menu.battle_equipment_refreshed = true;
            }
            return Ok(());
        }
        if !self.game_mode.equipment_return_pending
            || self.game_mode.menu.exit_stage != 1
            || self.fade.get(0).is_some_and(|fade| fade.working() == 1)
        {
            return Ok(());
        }
        // All character reads gate the second exit stage, including newly equipped children.
        if self.actors.iter().any(|actor| {
            actor
                .shared_model_load
                .is_some_and(|mask| mask & 0x3ff != 0)
                || actor.model_load != crate::actors::ModelLoadState::Idle
                || self
                    .action_bindings
                    .get(&actor.id)
                    .is_some_and(|binding| binding.pending)
        }) {
            return Ok(());
        }
        let current = self
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .config
            .current_character();
        let Some(id) = self.actors.find(u32::from(current), 0) else {
            self.game_mode.equipment_return_pending = false;
            return Ok(());
        };
        if !self.actors.get(id).unwrap().data_attached {
            let actor = ActorRef {
                index: u16::MAX,
                number: u32::from(current),
                variant: 0,
            };
            self.camp_actor_call(
                assets,
                interpreter.as_deref_mut(),
                Call::AttachData {
                    actor,
                    no_render: false,
                },
            )?;
            let position = self
                .session_seed
                .as_ref()
                .unwrap()
                .state
                .config
                .hero_position()
                .map(f32::from_bits);
            self.actors
                .get_mut(id)
                .unwrap()
                .set_chara_position(crate::placement::Vector3 {
                    x: position[0],
                    y: position[1],
                    z: position[2],
                });
            // The stored character quaternion survives model detachment.
            self.precreate_animation_with_scripts(assets, interpreter.as_deref_mut(), id, 0, 1)?;
            if self.actors.get(id).is_none() {
                return Err(crate::accuracy::UnsupportedBehavior::new(
                    "FL02",
                    "camp return character deleted or replaced during animation precreation cleanup",
                    self.tick,
                )
                .into_error());
            }
            self.request_ez_motion(
                assets,
                id,
                crate::movement::EzMotionRequest {
                    request: 1,
                    play_speed: 0.0,
                    flags: 1,
                },
            )?;
        }
        self.game_mode.equipment_return_pending = false;
        Ok(())
    }

    /// The loader reloads first, the action resets only when that returns 1,
    /// then the selected parameter's equipment-changed hook runs. Standard's
    /// numeric equipment hook is separate from the loader's later APC
    /// reattachment.
    pub(crate) fn battle_camp_equipment_changed(
        &mut self,
        assets: &mut dyn super::EventAssets,
        actor: crate::actors::ActorId,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
    ) -> io::Result<()> {
        if self.battle_reload_equipment(assets, interpreter.as_deref_mut(), actor)? {
            self.battle_reset_action(assets, actor, interpreter.as_deref_mut())?;
        }
        if self
            .battle
            .plugins
            .get(&actor)
            .is_none_or(|plugin| plugin.ids[3] != 0x401)
        {
            return Ok(());
        }
        let character = self
            .battle
            .character(actor)
            .ok_or_else(|| io::Error::other("Camp equipment actor retired during action reset"))?;
        let number = character.order.character;
        let defence_zero = character.ailment == 5 || character.has_effect(0x59);
        let tables = self.battle_effect_tables()?;
        let items = ItemParameters::parse(&tables.item_parameters, 1024)?;
        let person = self
            .session_seed
            .as_ref()
            .and_then(|seed| seed.state.people.get(number));
        let parameters = self
            .battle
            .parameters
            .get_mut(&actor)
            .ok_or_else(|| io::Error::other("Camp Standard equipment status absent"))?;
        parameters.refresh_equipment(person, &items, defence_zero)?;
        let stats = parameters.damage_stats();
        self.battle
            .character_mut(actor)
            .ok_or_else(|| {
                io::Error::other("Camp equipment actor retired during parameter refresh")
            })?
            .damage_stats = stats;
        self.battle_sync_parameter_aliases()?;
        Ok(())
    }

    /// The hero sieve selects the configured number and instance byte zero,
    /// independently of its selected Pad/Action plugin. Exit 2 waits for only
    /// those characters' attach statuses 1..3 and does not create an absent one.
    pub(super) fn battle_camp_equipment_return_ready(&self) -> bool {
        if !self.camp_equipment_in_battle() {
            return true;
        }
        let current = self
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .config
            .current_character();
        let configured_present = self.battle.characters.iter().any(|actor| {
            actor.order.character == u32::from(current) && actor.order.instance as u8 == 0
        });
        (!configured_present || self.game_mode.menu.battle_equipment_refreshed)
            && !self.battle.characters.iter().any(|actor| {
                actor.order.character == u32::from(current)
                    && actor.order.instance as u8 == 0
                    && matches!(actor.attach_status, 1..=3)
            })
    }
}

/// The selectors the equipment list's armour reload tries. `load` loads one
/// selector and returns the model load's code. Any code but 0 (-1 no such
/// selection, -2 clone, 1 already resident) retries once with selector 1; the
/// retry stops when 1 is the model worn before the commit, because the worn
/// byte is never reread. True when a load was left pending.
fn camp_armor_selectors(
    model: u16,
    worn: u8,
    mut load: impl FnMut(u16) -> io::Result<i32>,
) -> io::Result<bool> {
    let mut selector = model;
    loop {
        if selector == u16::from(worn) {
            return Ok(false);
        }
        if load(selector)? == 0 {
            return Ok(true);
        }
        if selector == 1 {
            return Ok(false);
        }
        selector = 1;
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/camp_equipment/tests.rs"]
mod tests;
