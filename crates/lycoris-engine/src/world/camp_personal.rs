use super::{World, party_roster_entry};
use crate::message::camp_windows::PartyCharacterInfo;
use std::io;

pub const TECHNIQUE_FLAG_BASES: [[u32; 5]; 4] = [
    [146, 150, 154, 158, 162],
    [166, 170, 174, 178, 182],
    [186, 190, 194, 198, 202],
    [206, 222, 226, 230, 234],
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TecEdit {
    pub original: [u8; 5],
    pub working: [u8; 5],
    pub pending: [bool; 5],
    pub count: u8,
    pub committed: u8,
    pub total: i32,
    pub capacity: u8,
}

impl TecEdit {
    /// Pressing Cross: count and total reset; every configured slot becomes
    /// pending (drawn at alpha 35) until a pick replaces it.
    #[must_use]
    pub fn open(slots: [u8; 5], capacity: u8) -> Self {
        Self {
            original: slots,
            working: slots,
            pending: slots.map(|slot| slot != 15),
            count: 0,
            committed: slots.iter().filter(|slot| **slot != 15).count() as u8,
            total: 0,
            capacity,
        }
    }
    fn cost(costs: &[u8; 12], id: u8) -> i32 {
        i32::from(costs.get(usize::from(id)).copied().unwrap_or(0xff))
    }
    /// The requirement row for a weapon class: `id < 10` and level at least
    /// `table + 8 + 22 * (class - 1) + 2 * id`.
    #[must_use]
    pub fn available(requirements: &[u16; 11], level: u16, id: u8) -> bool {
        id < 10 && level >= requirements[usize::from(id)]
    }
    /// The used points the technique window shows: the costs of the filled
    /// slots that are not pending, summed afresh each frame, so the total
    /// deciding leaves behind is never drawn.
    #[must_use]
    pub fn shown_total(&self, costs: &[u8; 12]) -> i32 {
        (0..5)
            .filter(|slot| self.working[*slot] != 15 && !self.pending[*slot])
            .map(|slot| Self::cost(costs, self.working[slot]))
            .sum()
    }
    #[must_use]
    pub fn remaining(&self) -> i32 {
        i32::from(self.capacity) - self.total
    }
    /// In the technique list, with five picks every row is grey; otherwise a
    /// row is grey when locked or when its cost exceeds
    /// `(capacity - total) & 0xFF` (a signed compare of two bytes), so a total
    /// past the capacity wraps.
    #[must_use]
    pub fn row_dimmed(&self, cost: i32, unlocked: bool) -> bool {
        self.count == 5 || (self.remaining() & 0xff) < cost || !unlocked
    }
    /// Adds a pick: fills slot `count` when the technique is unlocked and its
    /// cost fits the remaining capacity (crediting a non-pending slot there).
    pub fn add(&mut self, id: u8, costs: &[u8; 12], requirements: &[u16; 11], level: u16) -> bool {
        if self.count == 5 || !Self::available(requirements, level, id) {
            return false;
        }
        let slot = usize::from(self.count);
        // `andi a3, v1, 0xff` then `subu` and an unsigned `sltu` compare.
        let mut remaining = (self.remaining() & 0xff) as u32;
        if self.working[slot] != 15 && !self.pending[slot] {
            remaining = remaining.wrapping_sub(Self::cost(costs, self.working[slot]) as u32);
        }
        if remaining < Self::cost(costs, id) as u32 {
            return false;
        }
        self.working[slot] = id;
        self.total += Self::cost(costs, id);
        self.pending[slot] = false;
        self.count += 1;
        true
    }
    /// Removes a pick: steps the last pick back to its original, pending again.
    /// With nothing picked it restores and re-decides the originals, returns
    /// false (the list closes) and hands back that commit.
    pub fn sub(&mut self, costs: &[u8; 12]) -> (bool, Option<[u8; 5]>) {
        if self.count == 0 {
            self.count = self.committed;
            let kept = usize::from(self.count);
            self.working[..kept].copy_from_slice(&self.original[..kept]);
            return (false, self.decide(costs));
        }
        self.count -= 1;
        let slot = usize::from(self.count);
        if self.working[slot] != 15 {
            self.total -= Self::cost(costs, self.working[slot]);
        }
        self.working[slot] = self.original[slot];
        self.pending[slot] = true;
        (true, None)
    }

    pub fn decide(&mut self, costs: &[u8; 12]) -> Option<[u8; 5]> {
        if self.count == 0 {
            return None;
        }
        self.pending = [false; 5];
        self.total = 0;
        // Deciding adds, for every decided slot, the cost of the working
        // byte at index `count`, not of that slot: the slot after the picks,
        // read before the 15 fill below, or with five picks the first pending
        // byte, just cleared (id 0).
        let charged = self
            .working
            .get(usize::from(self.count))
            .copied()
            .unwrap_or(0);
        for slot in 0..5 {
            if slot < usize::from(self.count) {
                self.total += Self::cost(costs, charged);
            } else {
                self.working[slot] = 15;
            }
        }
        self.committed = self.count;
        Some(self.working)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CampAttackFacts {
    pub style: u8,
    pub weapon_class: u8,
    pub capacity: u8,

    pub configured: Option<[u8; 5]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampCommandFacts {
    pub page: u8,
    pub scroll: u8,
    pub ids: [u8; 30],
    pub count: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampPersonalPresentation {
    pub character: u16,
    pub name_words: [u16; 16],
    pub experience_group: u8,
    pub total_experience: i32,

    /// Equipped IDs in kind 1, kind 2, kind 3 bucket order, capped at four.
    pub equipment: [Option<u16>; 4],
    pub stats: PartyCharacterInfo,
    pub attacks: CampAttackFacts,
    pub commands: CampCommandFacts,

    pub leader: bool,

    pub party_count: u8,
    /// Source Tec record costs for this character's style and weapon class.
    /// None is an unowned source, never a zero-filled table.
    pub technique_costs: Option<[u8; 12]>,

    pub commands_available: bool,

    pub current_hero: bool,
    /// Config flag 0x212 (530) set, or a member
    /// other than the current character, colours the five equipment-slot
    /// sprites (objects 0xD..0x11) 0x64144B50/0x0A144B50.
    #[serde(default)]
    pub equipment_greyed: bool,

    pub weapon_level: u16,
    /// This class's row of camp OtherData 1 member 2; None while unowned.
    pub technique_requirements: Option<[u16; 11]>,

    pub volty_second_row: Option<bool>,
    /// Personal byte 0x54; the status card shows it as the ailment icon on
    /// object 4.
    pub ailment: u8,
    /// Mod feature `kh2-combo` for Jack: the page has no attacks (Tec) or
    /// Volty section.
    #[serde(default)]
    pub attacks_hidden: bool,
    /// Mod feature `kh2-combo`: the L1 shortcut spells the Customize entry
    /// lists.
    #[serde(default)]
    pub kh2_shortcuts: crate::combat::kh2_shortcuts::Shortcuts,
    /// Mod feature `kh2-combo`: each spell's owned tier (0: not learned),
    /// which names a slot's spell and leaves an unlearned one's slot empty.
    #[serde(default)]
    pub kh2_spell_tiers: [u8; 6],
}

pub fn admitted_attack_slots(
    configured: Option<[u8; 5]>,
    costs: &[u8; 12],
    capacity: u8,
) -> io::Result<([u8; 5], i64)> {
    let mut slots = [15; 5];
    let mut total = 0i64;
    if let Some(ids) = configured {
        // Accepting a slot checks the cumulative requested prefix, while the
        // used-AP display sums only accepted slots.
        let mut requested = 0i64;
        for (row, id) in ids.into_iter().enumerate() {
            if id == 15 {
                continue;
            }
            let cost = *costs.get(usize::from(id)).ok_or_else(|| {
                io::Error::other(format!(
                    "camp configured technique ID {id} outside source table"
                ))
            })?;
            requested += i64::from(cost);
            if requested <= i64::from(capacity) {
                slots[row] = id;
                total += i64::from(cost);
            }
        }
    } else {
        for (row, id) in (0..12u8)
            .filter(|id| *id != 10 && costs[usize::from(*id)] != 0xff)
            .take(5)
            .enumerate()
        {
            slots[row] = id;
            total += i64::from(costs[usize::from(id)]);
        }
    }
    Ok((slots, total))
}

pub fn personal_focus_points(facts: &CampPersonalPresentation) -> io::Result<Option<Vec<u8>>> {
    // A page without attacks needs no technique record.
    let tec = if facts.attacks_hidden {
        None
    } else {
        let Some(tec) = facts.technique_rows()? else {
            return Ok(None);
        };
        Some(tec)
    };
    let mut points = vec![1u8, 2];
    for (row, item) in facts.equipment.iter().enumerate() {
        if item.is_some() {
            points.push(3 + row as u8);
        }
    }
    if let Some(tec) = tec {
        for (row, id) in tec.iter().enumerate() {
            if *id != 15 {
                points.push(7 + row as u8);
            }
        }
    }
    if facts.commands_available || facts.customize_entry() {
        points.push(12);
    }
    if facts.volty_available() == Some(true) || facts.abilities_entry() {
        points.push(13);
    }
    Ok(Some(points))
}

/// After the cursor points are rebuilt, a focus still among the points stays;
/// otherwise the search steps down from focus - 1 to 0 and takes the first
/// point present, else 2.
#[must_use]
pub fn personal_focus_settle(points: &[u8], focus: u8) -> u8 {
    if points.contains(&focus) {
        return focus;
    }
    (0..focus)
        .rev()
        .find(|point| points.contains(point))
        .unwrap_or(2)
}

#[must_use]
pub fn personal_focus_step(
    points: &[u8],
    remembered_right: [Option<u8>; 2],
    current: u8,
    direction: u16,
) -> Option<u8> {
    use crate::pad::{DOWN, LEFT, RIGHT, UP};
    let index = points.iter().position(|point| *point == current)?;
    let count = points.len();
    match direction {
        UP => Some(points[(index + count - 1) % count]),
        DOWN => Some(points[(index + 1) % count]),
        LEFT => match current {
            3..=6 => Some(1),
            7..=12 => Some(2),
            13 => Some(if points.contains(&12) { 12 } else { 2 }),
            _ => None,
        },
        RIGHT => match current {
            1 => remembered_right[0].or_else(|| points.get(2).copied()),
            // Point 2's right link is the first point added after the
            // equipment rows, else the third.
            2 => remembered_right[1].or_else(|| {
                points
                    .iter()
                    .copied()
                    .find(|point| *point >= 7)
                    .or_else(|| points.get(2).copied())
            }),
            12 => points.contains(&13).then_some(13),
            _ => None,
        },
        _ => None,
    }
}

impl CampPersonalPresentation {
    /// Volty child exists when the selected Tec record's byte +0x14 (cost
    /// slot 10) is not 0xFF; None while the source is unowned.
    #[must_use]
    pub fn volty_available(&self) -> Option<bool> {
        self.technique_costs
            .map(|costs| costs[10] != 0xff && !self.attacks_hidden)
    }

    /// Mod feature `kh2-combo`: Jack's page with a Keyblade shows Abilities
    /// where the Volty entry stands, on point 13.
    #[must_use]
    pub fn abilities_entry(&self) -> bool {
        self.attacks_hidden && self.character == 1
    }

    /// Mod feature `kh2-combo`: Jack's page with a Keyblade shows Customize
    /// where the Commands entry stands, on point 12.
    #[must_use]
    pub fn customize_entry(&self) -> bool {
        self.abilities_entry()
    }

    pub fn technique_rows(&self) -> io::Result<Option<[u8; 5]>> {
        self.technique_costs
            .map(|costs| {
                admitted_attack_slots(self.attacks.configured, &costs, self.attacks.capacity)
                    .map(|(slots, _)| slots)
            })
            .transpose()
    }
}

impl CampPersonalPresentation {
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(u32::from(self.character));
        for glyph in self.name_words {
            fold(u32::from(glyph));
        }
        fold(u32::from(self.experience_group));
        fold(self.total_experience as u32);

        for item in self.equipment {
            fold(item.map_or(u32::MAX, u32::from));
        }
        fold(u32::from(self.attacks.style));
        fold(u32::from(self.attacks.weapon_class));
        fold(u32::from(self.attacks.capacity));
        fold(u32::from(self.attacks.configured.is_some()));
        if let Some(ids) = self.attacks.configured {
            for id in ids {
                fold(u32::from(id));
            }
        }
        fold(u32::from(self.leader));
        fold(u32::from(self.party_count));
        match self.technique_costs {
            Some(costs) => costs.iter().for_each(|cost| fold(u32::from(*cost))),
            None => fold(u32::MAX),
        }
        fold(u32::from(self.commands_available));
        self.kh2_shortcuts.fold_digest(fold);
        self.kh2_spell_tiers
            .iter()
            .for_each(|tier| fold(u32::from(*tier)));
        fold(u32::from(self.current_hero));
        fold(self.volty_second_row.map_or(u32::MAX, u32::from));
        fold(u32::from(self.ailment));
        fold(u32::from(self.weapon_level));
        match self.technique_requirements {
            Some(row) => row.iter().for_each(|value| fold(u32::from(*value))),
            None => fold(u32::MAX),
        }
        fold(u32::from(self.commands.page));
        fold(u32::from(self.commands.scroll));
        fold(u32::from(self.commands.count));
        for id in self.commands.ids {
            fold(u32::from(id));
        }
        let info = self.stats;
        fold(u32::from(info.character));
        fold(u32::from(info.level));
        fold(info.experience_left as u32);
        fold(info.hp);
        fold(info.max_hp);
        fold(info.strength);
        fold(info.defense);
        fold(info.evasion);
        fold(info.luck);
        fold(u32::from(info.skill));
        fold(u32::from(info.skill_rank));
        fold(u32::from(info.skill_known));
    }
}

impl World {
    /// Uses the same source item table and party_roster_entry stat formulas
    /// as the existing party information window. Missing records remain
    /// errors at the open personal child, never zero-filled fake stats.
    pub fn camp_personal_presentation(&self) -> io::Result<Option<CampPersonalPresentation>> {
        let Some(child) = self.game_mode.menu.status_personal else {
            return Ok(None);
        };
        self.prepare_camp_personal_presentation(
            child.party_index,
            child.character,
            child.command_page,
            child.command_scroll,
        )
        .map(Some)
    }

    /// After an equipment change the hero's technique slots whose running
    /// cost exceeds the weapon's capacity are written back as empty (15), and
    /// in a battle camp the hero's combo chain is refreshed.
    pub(crate) fn drop_unaffordable_techniques(
        &mut self,
        party_index: u8,
        character: u16,
        flags: &mut crate::flags::EventFlags,
    ) -> io::Result<()> {
        let facts = self.prepare_camp_personal_presentation(party_index, character, 0, 0)?;
        if !facts.current_hero {
            return Ok(());
        }
        let Some(costs) = facts.technique_costs else {
            return Ok(());
        };
        if let (Some(configured), Some(bases)) = (
            facts.attacks.configured,
            facts
                .attacks
                .weapon_class
                .checked_sub(1)
                .and_then(|row| TECHNIQUE_FLAG_BASES.get(usize::from(row))),
        ) {
            let (kept, _) =
                admitted_attack_slots(Some(configured), &costs, facts.attacks.capacity)?;
            let mut changed = false;
            for row in 0..5 {
                if configured[row] != 15 && kept[row] == 15 {
                    for bit in 0..4 {
                        flags.set(bases[row] + bit, true);
                    }
                    changed = true;
                }
            }
            if changed && let Some(seed) = self.session_seed.as_mut() {
                let values = seed.state.global_values;
                seed.state.update_script_domains(flags, values);
            }
        }
        if flags.get(220) {
            self.battle_camp_reflect_hero_combo(character, flags)?;
        }
        Ok(())
    }

    /// Session-owned fill of the immutable source Tec cost cache for the
    /// party members a Status or Personal page may present.
    pub fn fill_camp_technique_costs(
        &mut self,
        assets: &mut dyn super::EventAssets,
    ) -> io::Result<()> {
        // The Camp windows' message files, between Runs (the session calls
        // this before every Camp Run).
        self.prepare_camp_text_sources(assets)?;
        let menu = &self.game_mode.menu;
        if !menu.active
            || !matches!(
                menu.page,
                super::game_mode::CampPage::Status | super::game_mode::CampPage::PersonalStatus
            )
        {
            return Ok(());
        }
        let Some(seed) = self.session_seed.as_ref() else {
            return Ok(());
        };
        let party = seed.state.config.party();
        let mut keys = Vec::new();
        for (index, character) in party.iter().copied().enumerate().take(4) {
            if character == 0 {
                continue;
            }
            if let Ok(facts) = self.prepare_camp_personal_presentation(index as u8, character, 0, 0)
            {
                keys.push((character, facts.attacks.style, facts.attacks.weapon_class));
            }
        }
        if self.camp_hero_skill_requirements.is_none() {
            self.camp_hero_skill_requirements = assets.camp_hero_skill_requirements()?;
        }
        for key in keys {
            if self.camp_technique_costs.contains_key(&key) {
                continue;
            }
            // With no matching technique record (or no alias) the slot stays
            // empty and the camp carries on, so an empty slot is no error.
            let empty = lycoris_formats::camp_technique::is_empty_slot;
            let costs = match assets.camp_technique_costs(key.0, key.1, key.2) {
                Err(error) if empty(&error) => None,
                other => other?,
            };
            if let Some(costs) = costs {
                self.camp_technique_costs.insert(key, costs);
                let selector = match assets.camp_technique_selector(key.0, key.1, key.2) {
                    Err(error) if empty(&error) => None,
                    other => other?,
                };
                if let Some(selector) = selector {
                    self.camp_technique_selectors.insert(key, selector);
                }
            }
        }
        Ok(())
    }

    /// Validate the selected personal page before the controller replaces
    /// the party child, so malformed source facts cannot leave a blank page.
    pub(crate) fn prepare_camp_personal_presentation(
        &self,
        party_index: u8,
        selected_character: u16,
        command_page: u8,
        command_scroll: u8,
    ) -> io::Result<CampPersonalPresentation> {
        let seed = self
            .session_seed
            .as_ref()
            .ok_or_else(|| io::Error::other("camp personal status has no session seed"))?;
        let character = seed
            .state
            .config
            .party()
            .get(usize::from(party_index))
            .copied()
            .unwrap_or(0);
        if character == 0 || character != selected_character {
            return Err(io::Error::other(
                "camp personal status party index no longer resolves",
            ));
        }
        let person = seed
            .state
            .people
            .get(u32::from(character))
            .ok_or_else(|| io::Error::other("camp personal status record is unavailable"))?;
        let table_bytes = &seed.resources.item_parameters;
        let items = lycoris_formats::item_parameters::ItemParameters::parse(
            table_bytes,
            table_bytes.len() / 28,
        )?;

        let mut kind1 = Vec::new();
        let mut kind2 = Vec::new();
        let mut kind3 = Vec::new();
        for entry in person.inventory.entries().filter(|entry| entry.equipped()) {
            let item = entry.item();
            match items.record(u32::from(item))?.kind() {
                1 if kind1.len() < 2 => kind1.push(item),
                2 if kind2.is_empty() => kind2.push(item),
                3 if kind3.len() < 2 => kind3.push(item),
                _ => {}
            }
        }
        let is_current = character == seed.state.config.current_character();
        // The card fills its four equipment words in this order: weapon,
        // second weapon, armour, accessory, second accessory while fewer than
        // four are filled.
        let mut equipped = kind1.iter().chain(&kind2).chain(&kind3).copied();
        let mut equipment: [Option<u16>; 4] = std::array::from_fn(|_| equipped.next());
        if is_current && kind3.len() == 2 {
            let slots: Vec<_> = person
                .inventory
                .entries()
                .filter(|entry| entry.equipped())
                .filter(|entry| {
                    items
                        .record(u32::from(entry.item()))
                        .is_ok_and(|p| p.kind() == 3)
                })
                .take(2)
                .map(|entry| entry.0[3] >> 7)
                .collect();
            // The first accessory in slot 1 and the second in slot 0 swap the
            // fixed rows 2 and 3, not the accessories themselves; with two
            // weapons or no armour those rows hold other items.
            if slots == [1, 0] {
                equipment.swap(2, 3);
            }
        }
        let weapon_bits = if is_current {
            kind1
                .first()
                .map(|item| {
                    items.record(u32::from(*item)).map(|record| {
                        u16::from_le_bytes([record.bytes()[0x18], record.bytes()[0x19]])
                    })
                })
                .transpose()?
                .unwrap_or(0)
        } else {
            0
        };
        let weapon_class = ((weapon_bits >> 7) & 15) as u8;
        let configured = is_current.then(|| {
            std::array::from_fn(|row| {
                let Some(bases) = weapon_class
                    .checked_sub(1)
                    .and_then(|n| TECHNIQUE_FLAG_BASES.get(usize::from(n)))
                else {
                    return 15;
                };
                (0..4).fold(0, |value, bit| {
                    value | (u8::from(seed.state.flags.get(bases[row] + bit)) << bit)
                })
            })
        });
        let mut command_ids = [0u8; 30];
        let mut command_count = 0usize;
        let command_range = if command_page == 0 { 1..=8 } else { 9..=30 };
        for id in command_range {
            if seed.state.flags.get(950 + id) {
                command_ids[command_count] = id as u8;
                command_count += 1;
            }
        }
        let commands = CampCommandFacts {
            page: command_page.min(1),
            scroll: command_scroll,
            ids: command_ids,
            count: command_count as u8,
        };
        let attacks = CampAttackFacts {
            style: person.prefix()[0x77],
            weapon_class,
            capacity: ((weapon_bits >> 3) & 15) as u8,
            configured,
        };
        let bytes = person.prefix();
        let skill = u32::from(bytes[0x58]);
        let skill_known = (1..=39).contains(&skill)
            && (0..3).any(|flag| seed.state.flags.get(1800 + 3 * (skill - 1) + flag));
        let stats =
            party_roster_entry(character, person, &items, None, None, true, skill_known)?.info;
        let name_words = std::array::from_fn(|index| {
            u16::from_le_bytes([bytes[0x2c + index * 2], bytes[0x2d + index * 2]])
        });
        let party_words = seed.state.config.party_words();
        let leader_character = party_words[..4]
            .iter()
            .find(|word| *word & 0x0001_0000 != 0)
            .map_or(0, |word| *word as u16);
        let party_count = party_words[..4]
            .iter()
            .take_while(|word| **word as u16 != 0)
            .count() as u8;
        let technique_key = (character, attacks.style, attacks.weapon_class);
        let technique_costs = self.camp_technique_costs.get(&technique_key).copied();
        let volty_second_row = self
            .camp_technique_selectors
            .get(&technique_key)
            .map(|selector| {
                (1..=4).contains(selector) && seed.state.flags.get(522 + u32::from(*selector))
            });
        // A Keyblade has no technique record, whoever holds it.
        let keyblade = self
            .kh2_keyblades()
            .is_some_and(|keyblades| weapon_class == keyblades.class);
        Ok(CampPersonalPresentation {
            character,
            leader: character == leader_character,
            party_count,
            technique_costs,
            // With a Keyblade, Jack's Commands entry is Customize.
            commands_available: is_current
                && seed.state.flags.get(319)
                && !(keyblade && character == 1),
            current_hero: is_current,
            equipment_greyed: seed.state.flags.get(0x212) || !is_current,
            volty_second_row,
            weapon_level: seed.state.config.weapon_skill_level(weapon_class),
            technique_requirements: weapon_class.checked_sub(1).and_then(|row| {
                self.camp_hero_skill_requirements
                    .and_then(|table| table.get(usize::from(row)).copied())
            }),
            name_words,
            experience_group: (bytes[0x11] >> 1) & 3,
            total_experience: super::party_i32(bytes, 0x50),
            ailment: bytes[0x54],
            attacks_hidden: keyblade,
            kh2_shortcuts: seed.state.kh2_shortcuts,
            kh2_spell_tiers: crate::combat::kh2_progress::Owned::of_state(&seed.state).spells,

            equipment,
            stats,
            attacks,
            commands,
        })
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/camp_personal/tests.rs"]
mod tests;
