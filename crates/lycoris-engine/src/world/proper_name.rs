use super::World;

impl World {
    pub(super) fn live_proper_character_words(&self, id: u32) -> Option<Vec<u16>> {
        let seed = self.session_seed.as_ref()?;
        let common = crate::abstraction::CommonCharacters {
            current: seed.state.config.current_character(),
            party: seed.state.config.party(),
        };
        let people = &seed.state.people;

        if id == 9906 {
            return None;
        }
        let resolved = common
            .resolve(
                id,
                || Ok(None),
                |character| Ok(people.get(u32::from(character)).map(|p| p.ranking_key())),
            )
            .ok()?;
        people
            .get(resolved)
            .map(|person| person.proper_name_words())
    }

    /// Every live personal name, for the windows' SetCharaName323A58. A
    /// session without persistent people publishes none.
    pub(super) fn live_personal_names(&self) -> crate::message::camp_windows::PersonalNames {
        let Some(seed) = self.session_seed.as_ref() else {
            return Default::default();
        };
        let people = &seed.state.people;
        crate::message::camp_windows::PersonalNames::new(
            (0..people.len() as u32)
                .filter_map(|character| people.get(character))
                .map(|person| {
                    let bytes = person.prefix();
                    std::array::from_fn(|index| {
                        u16::from_le_bytes([bytes[0x2c + index * 2], bytes[0x2d + index * 2]])
                    })
                })
                .collect(),
        )
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/proper_name/tests.rs"]
mod tests;
