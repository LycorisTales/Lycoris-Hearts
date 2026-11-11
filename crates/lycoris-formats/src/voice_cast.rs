//! The voice cast: who speaks each spoken sound, so a session can take each
//! speaker's voice from one of two sources (the game's own, and another
//! language's).
//!
//! Sound kinds 0, 1, 2 and 4 are keyed by character: `alias % 10000` is the
//! character number, 1 (Jack) to 304 (Louis). Kind 3, the story lines, is
//! keyed by line (`event * 1000 + line`); the disc does not name the
//! speaker, so the table in `data/voice_cast.txt` carries it. That file is
//! generated from the ReMiX project's labels and checked against the USA and
//! Japanese discs (`docs/development/tools/voice_cast_gen.py`): it lists only
//! speakers whose voices differ between the two, by name, in character order.
//!
//! A voice with no row (a number outside the cast, one of the 47 story lines
//! ReMiX leaves unlabelled) is the plan's "rest".
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, sync::OnceLock};

const SOURCE: &str = include_str!("../data/voice_cast.txt");

/// The story-line sound kind.
const STORY_KIND: u32 = 3;

/// One speaker, by name: every numbered character of that name shares the
/// row (the guardsmen), and a story alias has a row of its own (Lucian).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CastRow {
    pub name: &'static str,
    pub human: bool,
    /// The character numbers of this name; empty for a story-only speaker.
    pub characters: Vec<u16>,
}

#[derive(Debug)]
pub struct VoiceCast {
    rows: Vec<CastRow>,
    by_character: HashMap<u16, u16>,
    by_line: HashMap<u32, u16>,
}

/// ReMiX's Mixed counts Genius with the non-humans (the character's own
/// fascination with them); the cast row itself is human.
pub const MIXED_NON_HUMAN: [&str; 1] = ["Genius"];

impl VoiceCast {
    fn parse(source: &'static str) -> Self {
        let mut cast = Self {
            rows: Vec::new(),
            by_character: HashMap::new(),
            by_line: HashMap::new(),
        };
        for line in source.lines() {
            let mut fields = line.split('\t');
            match fields.next() {
                Some("R") => {
                    let (Some(name), Some(group)) = (fields.next(), fields.next()) else {
                        continue;
                    };
                    let characters: Vec<u16> = fields
                        .next()
                        .unwrap_or("")
                        .split(',')
                        .filter_map(|number| number.parse().ok())
                        .collect();
                    let row = cast.rows.len() as u16;
                    for number in &characters {
                        cast.by_character.insert(*number, row);
                    }
                    cast.rows.push(CastRow {
                        name,
                        human: group == "H",
                        characters,
                    });
                }
                Some("S") => {
                    let Some(row) = fields.next().and_then(|row| row.parse::<u16>().ok()) else {
                        continue;
                    };
                    for alias in fields
                        .next()
                        .unwrap_or("")
                        .split(',')
                        .filter_map(|alias| alias.parse::<u32>().ok())
                    {
                        cast.by_line.insert(alias, row);
                    }
                }
                _ => {}
            }
        }
        cast
    }

    #[must_use]
    pub fn rows(&self) -> &[CastRow] {
        &self.rows
    }

    #[must_use]
    pub fn row_named(&self, name: &str) -> Option<usize> {
        self.rows.iter().position(|row| row.name == name)
    }

    /// The row that speaks sound `alias` of `kind`, if the cast has one.
    #[must_use]
    pub fn row_of(&self, kind: u32, alias: u32) -> Option<usize> {
        let row = if kind == STORY_KIND {
            self.by_line.get(&alias)
        } else if kind <= 4 {
            self.by_character.get(&((alias % 10000) as u16))
        } else {
            None
        };
        row.map(|row| usize::from(*row))
    }

    /// Whether ReMiX's Mixed gives this row the humans' language.
    #[must_use]
    pub fn mixed_human(&self, row: usize) -> bool {
        self.rows
            .get(row)
            .is_some_and(|row| row.human && !MIXED_NON_HUMAN.contains(&row.name))
    }
}

#[must_use]
pub fn cast() -> &'static VoiceCast {
    static CAST: OnceLock<VoiceCast> = OnceLock::new();
    CAST.get_or_init(|| VoiceCast::parse(SOURCE))
}

/// Which spoken sounds a session takes from its other voice source; the rest
/// come from the game's own. The default takes everything from the other
/// source, which is what selecting a whole language does.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoicePlan {
    /// Cast rows kept on the game's own source, ascending.
    #[serde(default)]
    own_rows: Vec<u16>,
    /// Voices with no cast row stay on the game's own source.
    #[serde(default)]
    rest_own: bool,
}

impl VoicePlan {
    /// A plan from each row's choice: `other(row)` is whether that row takes
    /// the other source, `rest_other` whether voices with no row do.
    #[must_use]
    pub fn new(other: impl Fn(usize) -> bool, rest_other: bool) -> Self {
        Self {
            own_rows: (0..cast().rows().len())
                .filter(|row| !other(*row))
                .map(|row| row as u16)
                .collect(),
            rest_own: !rest_other,
        }
    }

    #[must_use]
    pub fn row_uses_other(&self, row: usize) -> bool {
        u16::try_from(row).map_or(true, |row| self.own_rows.binary_search(&row).is_err())
    }

    #[must_use]
    pub fn rest_uses_other(&self) -> bool {
        !self.rest_own
    }

    /// Whether sound `alias` of `kind` comes from the other source.
    #[must_use]
    pub fn uses_other(&self, kind: u32, alias: u32) -> bool {
        match cast().row_of(kind, alias) {
            Some(row) => self.row_uses_other(row),
            None => self.rest_uses_other(),
        }
    }

    /// Whether anything at all comes from the other source.
    #[must_use]
    pub fn any_other(&self) -> bool {
        self.rest_uses_other() || self.own_rows.len() < cast().rows().len()
    }

    /// Whether everything comes from the other source.
    #[must_use]
    pub fn all_other(&self) -> bool {
        self.rest_uses_other() && self.own_rows.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cast_runs_from_jack_to_louis_with_the_story_aliases_in_place() {
        let cast = cast();
        let rows = cast.rows();
        assert_eq!(rows.first().map(|row| row.name), Some("Jack"));
        assert_eq!(rows.last().map(|row| row.name), Some("Louis"));
        let at = |name: &str| cast.row_named(name).unwrap();
        // The aliases stand under the characters they belong to, as humans.
        assert_eq!(at("Lucian"), at("Aphelion") + 1);
        assert_eq!(at("Large Man"), at("Parsec") + 1);
        assert!(rows[at("Lucian")].human && rows[at("Large Man")].human);
        assert!(rows[at("Male Knight")].human && !rows[at("Blood orc")].human);
        assert!(!rows[at("Aphelion")].human && !rows[at("Parsec")].human);
        // One row per name.
        let mut names: Vec<_> = rows.iter().map(|row| row.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), rows.len());
        // Genius is a human who Mixed sends with the non-humans.
        assert!(rows[at("Genius")].human && !cast.mixed_human(at("Genius")));
        assert!(cast.mixed_human(at("Jack")) && !cast.mixed_human(at("Zane")));
    }

    #[test]
    fn sounds_find_their_speaker_by_character_number_or_story_line() {
        let cast = cast();
        let jack = cast.row_named("Jack").unwrap();
        // Battle and field families: the low four digits are the character.
        assert_eq!(cast.row_of(0, 10001), Some(jack));
        assert_eq!(cast.row_of(2, 70001), Some(jack));
        assert_eq!(cast.row_of(1, 1), Some(jack));
        // The first story line is Adele's; the third is Jack's.
        assert_eq!(cast.row_of(3, 10101001), cast.row_named("Adele"));
        assert_eq!(cast.row_of(3, 10101003), Some(jack));
        // Outside the cast: a monster number, an unlabelled line, event SE.
        assert_eq!(cast.row_of(0, 11061), None);
        assert_eq!(cast.row_of(3, 30201025), None);
        assert_eq!(cast.row_of(5, 10001), None);
    }

    #[test]
    fn a_plan_routes_each_speaker_and_the_rest() {
        let cast = cast();
        let whole = VoicePlan::default();
        assert!(whole.all_other() && whole.any_other());
        assert!(whole.uses_other(3, 10101003) && whole.uses_other(0, 11061));
        // Mixed on an English game: the non-humans take the other source.
        let mixed = VoicePlan::new(|row| !cast.mixed_human(row), false);
        assert!(!mixed.uses_other(3, 10101003));
        assert!(mixed.uses_other(
            1,
            cast.rows()[cast.row_named("Zane").unwrap()].characters[0].into()
        ));
        assert!(
            mixed.uses_other(0, 10008),
            "Genius goes with the non-humans"
        );
        assert!(!mixed.uses_other(0, 11061), "the rest stays");
        assert!(mixed.any_other() && !mixed.all_other());
        let none = VoicePlan::new(|_| false, false);
        assert!(!none.any_other());
    }
}
