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
}

#[cfg(test)]
#[path = "../../tests/unit/world/proper_name/tests.rs"]
mod tests;
