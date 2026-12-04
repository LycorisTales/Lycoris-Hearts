//! Immutable main-camp display facts from the current persistent game state.
//! Art and layout belong to the host; publication performs no resource reads.

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampPartyCard {
    pub character: u16,

    pub name_words: [u16; 16],
    pub level: u8,

    pub experience_group: u8,
    pub total_experience: i32,
    pub hp: u32,
    pub max_hp: u32,
    pub skill: u16,
    pub skill_rank: u8,
    pub skill_known: bool,

    pub face_variant: u8,

    pub leader: bool,
    /// The persistent ailment the camp status window shows as its ailment icon.
    pub ailment: u8,
}

impl CampPartyCard {
    /// `character`'s card from their record; `flags` say which skills are known.
    pub fn from_record(
        character: u16,
        bytes: &[u8; 0x84],
        flags: &crate::flags::EventFlags,
        leader: bool,
    ) -> Self {
        let max_hp = super::party_i32(bytes, 0x04)
            .saturating_add(super::party_i32(bytes, 0x08))
            .clamp(0, super::party_i32(bytes, 0x0c).max(0)) as u32;
        let skill = u32::from(bytes[0x58]);
        Self {
            character,
            name_words: std::array::from_fn(|index| {
                u16::from_le_bytes([bytes[0x2c + index * 2], bytes[0x2d + index * 2]])
            }),
            level: bytes[0x25],
            experience_group: (bytes[0x11] >> 1) & 3,
            total_experience: super::party_i32(bytes, 0x50),
            hp: super::party_i32(bytes, 0).max(0) as u32,
            max_hp,
            skill: if (1..=39).contains(&skill) {
                skill as u16
            } else {
                0
            },
            skill_rank: bytes[0x59].min(5),
            skill_known: (1..=39).contains(&skill)
                && (0..3).any(|flag| flags.get(1800 + 3 * (skill - 1) + flag)),
            face_variant: bytes[0x77],
            leader,
            ailment: bytes[0x54],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampPresentation {
    /// Preserve all five configured slots; the page chooses visible slots.
    pub party: [Option<CampPartyCard>; 5],
    pub current_character: u16,
    pub money: i64,

    pub vp_gauge: u8,
    pub clock: i32,
}

impl CampPresentation {
    pub fn fold_digest(&self, word: &mut impl FnMut(u32)) {
        word(u32::from(self.current_character));
        word(self.money as u32);
        word((self.money as u64 >> 32) as u32);
        word(self.clock as u32);
        word(u32::from(self.vp_gauge));
        for card in &self.party {
            word(u32::from(card.is_some()));
            if let Some(card) = card {
                word(u32::from(card.character));
                for glyph in card.name_words {
                    word(u32::from(glyph));
                }
                word(u32::from(card.level));
                word(u32::from(card.experience_group));
                word(card.total_experience as u32);
                word(card.hp);
                word(card.max_hp);
                word(u32::from(card.skill));
                word(u32::from(card.skill_rank));
                word(u32::from(card.skill_known));
                word(u32::from(card.face_variant));
                word(u32::from(card.leader));
                word(u32::from(card.ailment));
            }
        }
    }
}

impl super::World {
    pub fn camp_presentation(&self) -> Option<CampPresentation> {
        if !self.game_mode.menu.active || self.game_mode.menu.child_owns_screen() {
            return None;
        }
        self.party_presentation()
    }

    /// The camp's party, Volty, money and clock facts, read from the seed
    /// whether or not the menu is open (the macOS Touch Bar shows them).
    pub fn party_presentation(&self) -> Option<CampPresentation> {
        let seed = self.session_seed.as_ref()?;
        let current_character = seed.state.config.current_character();
        let leader_character = seed.state.config.party_words()[..4]
            .iter()
            .find(|word| *word & 0x0001_0000 != 0)
            .map_or(0, |word| *word as u16);
        let party = seed.state.config.party().map(|character| {
            if character == 0 {
                return None;
            }
            let person = seed.state.people.get(u32::from(character))?;
            Some(CampPartyCard::from_record(
                character,
                person.prefix(),
                &seed.state.flags,
                character == leader_character,
            ))
        });
        Some(CampPresentation {
            party,
            current_character,
            money: seed
                .state
                .people
                .get(u32::from(current_character))
                .map_or(0, |person| i64::from(person.money())),
            vp_gauge: seed
                .state
                .people
                .get(u32::from(current_character))
                .map_or(0, |person| person.prefix()[0x24]),
            clock: self.map.world_clock.current(),
        })
    }

    /// The camp Party page's info window facts for one party member, from
    /// the same roster formulas; `experience_left` is -1 (the window's caller
    /// owns the threshold table). None without a seed, a record or a
    /// readable item table.
    pub fn party_character_info(
        &self,
        character: u16,
    ) -> Option<crate::message::camp_windows::PartyCharacterInfo> {
        let seed = self.session_seed.as_ref()?;
        let person = seed.state.people.get(u32::from(character))?;
        let bytes = &seed.resources.item_parameters;
        let items =
            lycoris_formats::item_parameters::ItemParameters::parse(bytes, bytes.len() / 28)
                .ok()?;
        let skill = u32::from(person.prefix()[0x58]);
        let skill_known = (1..=39).contains(&skill)
            && (0..3).any(|flag| seed.state.flags.get(1800 + 3 * (skill - 1) + flag));
        super::party_roster_entry(character, person, &items, None, None, true, skill_known)
            .ok()
            .map(|entry| entry.info)
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/camp_presentation/tests.rs"]
mod tests;
