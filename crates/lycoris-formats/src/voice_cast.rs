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
//!
//! Mods may add story lines of their own and name each one's speaker
//! ([`set_mod_story_speakers`]); such a line is routed with that speaker's
//! row. A line the table already has keeps its speaker, and a new line with
//! no speaker is the rest, as before.
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    fmt,
    sync::{OnceLock, PoisonError, RwLock},
};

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

    /// The row that speaks sound `alias` of `kind`, if the cast table has
    /// one. Speakers that mods give their new story lines are not included:
    /// see [`Self::speaker_row`].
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

    /// [`Self::row_of`], or for a story line the table does not have, the
    /// speaker `mods` gives it. A line the table has keeps its own speaker
    /// whatever `mods` says.
    #[must_use]
    pub fn row_with_mods(&self, kind: u32, alias: u32, mods: &ModStorySpeakers) -> Option<usize> {
        match self.row_of(kind, alias) {
            None if kind == STORY_KIND => mods.row(alias),
            row => row,
        }
    }

    /// [`Self::row_with_mods`] with the speakers the loaded mods set
    /// ([`set_mod_story_speakers`]): the row a session routes sound `alias`
    /// of `kind` by.
    #[must_use]
    pub fn speaker_row(&self, kind: u32, alias: u32) -> Option<usize> {
        match self.row_of(kind, alias) {
            None if kind == STORY_KIND => MOD_STORY_SPEAKERS
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .as_ref()
                .and_then(|mods| mods.row(alias)),
            row => row,
        }
    }

    /// The cast's own spelling of speaker `name`: a row's exact name, else
    /// one that matches ignoring ASCII case and surrounding spaces. Rows are
    /// keyed by the English names ReMiX uses (`Jack`, `Light Guardsman`,
    /// `Lucian`), whatever the loaded disc's language, and a speaker whose
    /// voice is the same on both releases has no row.
    #[must_use]
    pub fn canonical_speaker(&self, name: &str) -> Option<&'static str> {
        self.speaker_index(name).map(|row| self.rows[row].name)
    }

    fn speaker_index(&self, name: &str) -> Option<usize> {
        let name = name.trim();
        self.row_named(name).or_else(|| {
            self.rows
                .iter()
                .position(|row| row.name.eq_ignore_ascii_case(name))
        })
    }

    /// The speakers in `speakers` (story line alias to speaker name) as cast
    /// rows, and the ones not taken: a name no row has
    /// ([`Self::canonical_speaker`]), and a line the table already names a
    /// speaker for, which the game ships (mods only add lines).
    #[must_use]
    pub fn resolve_mod_story_speakers(
        &self,
        speakers: &BTreeMap<u32, String>,
    ) -> (ModStorySpeakers, Vec<StorySpeakerRefusal>) {
        let mut resolved = ModStorySpeakers::default();
        let mut refused = Vec::new();
        for (alias, name) in speakers {
            let reason = if self.by_line.contains_key(alias) {
                StorySpeakerReason::ShippedLine
            } else if let Some(row) = self.speaker_index(name) {
                resolved.rows.insert(*alias, row as u16);
                continue;
            } else {
                StorySpeakerReason::UnknownSpeaker
            };
            refused.push(StorySpeakerRefusal {
                alias: *alias,
                speaker: name.clone(),
                reason,
            });
        }
        (resolved, refused)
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

/// The speakers mods give the new story lines they add, as cast rows
/// ([`VoiceCast::resolve_mod_story_speakers`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModStorySpeakers {
    /// Story line alias to cast row.
    rows: BTreeMap<u32, u16>,
}

impl ModStorySpeakers {
    /// The cast row a mod gave story line `alias`, if any.
    #[must_use]
    pub fn row(&self, alias: u32) -> Option<usize> {
        self.rows.get(&alias).map(|row| usize::from(*row))
    }

    /// How many story lines have a mod's speaker.
    #[must_use]
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// Whether no story line has a mod's speaker.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
}

/// Why a mod's speaker for a story line was not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorySpeakerReason {
    /// No cast row has the name.
    UnknownSpeaker,
    /// The cast table already names the line's speaker: the game ships it.
    ShippedLine,
}

/// A mod's speaker for a story line that was not taken; the line follows
/// its usual routing. Shown as `sound:3/<alias>: <why>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorySpeakerRefusal {
    /// The story line, `event * 1000 + line`.
    pub alias: u32,
    /// The speaker as the mod wrote it.
    pub speaker: String,
    /// Why it was not taken.
    pub reason: StorySpeakerReason,
}

impl fmt::Display for StorySpeakerRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.reason {
            StorySpeakerReason::UnknownSpeaker => write!(
                f,
                "sound:3/{}: speaker `{}` is not in the voice cast (English cast names such as Jack or Light Guardsman); the line follows the voice language",
                self.alias, self.speaker
            ),
            StorySpeakerReason::ShippedLine => write!(
                f,
                "sound:3/{}: the game's own line keeps its speaker; speaker `{}` is ignored",
                self.alias, self.speaker
            ),
        }
    }
}

/// The speakers of the loaded mods' new story lines; `None` when no mod
/// names one. Read on every story-line lookup, so it is never held long.
static MOD_STORY_SPEAKERS: RwLock<Option<ModStorySpeakers>> = RwLock::new(None);

/// Give the story lines mods add (alias, `event * 1000 + line`) their
/// speakers by cast name, for every [`VoicePlan`] lookup from now on; an
/// empty map clears them, as unloading the game's mods does. Returns the
/// entries not taken (an unknown name, or a line the game ships), which keep
/// their usual routing. Call it before a session reads any story line.
pub fn set_mod_story_speakers(speakers: BTreeMap<u32, String>) -> Vec<StorySpeakerRefusal> {
    let (resolved, refused) = cast().resolve_mod_story_speakers(&speakers);
    let mut installed = MOD_STORY_SPEAKERS
        .write()
        .unwrap_or_else(PoisonError::into_inner);
    *installed = (!resolved.is_empty()).then_some(resolved);
    refused
}

/// Whether `name` is a speaker of the cast ([`VoiceCast::canonical_speaker`]).
#[must_use]
pub fn is_known_speaker(name: &str) -> bool {
    cast().canonical_speaker(name).is_some()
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

    /// Whether sound `alias` of `kind` comes from the other source. A story
    /// line a mod adds goes with the speaker the mod gave it
    /// ([`set_mod_story_speakers`]), else with the rest.
    #[must_use]
    pub fn uses_other(&self, kind: u32, alias: u32) -> bool {
        self.routes(cast().speaker_row(kind, alias))
    }

    /// [`Self::uses_other`] with the mods' story-line speakers given as
    /// `mods` instead of the loaded ones.
    #[must_use]
    pub fn uses_other_with(&self, kind: u32, alias: u32, mods: &ModStorySpeakers) -> bool {
        self.routes(cast().row_with_mods(kind, alias, mods))
    }

    fn routes(&self, row: Option<usize>) -> bool {
        match row {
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

    /// New story lines for the mod tests: event 99001, which the game does
    /// not have.
    const NEW_LINE: u32 = 99_001_001;

    fn named(speakers: &[(u32, &str)]) -> BTreeMap<u32, String> {
        speakers
            .iter()
            .map(|(alias, name)| (*alias, (*name).to_owned()))
            .collect()
    }

    #[test]
    fn mod_speakers_take_cast_names_and_never_move_a_shipped_line() {
        let cast = cast();
        assert_eq!(cast.canonical_speaker("Jack"), Some("Jack"));
        assert_eq!(
            cast.canonical_speaker(" light guardsman "),
            Some("Light Guardsman")
        );
        assert_eq!(cast.canonical_speaker("BLOOD ORC"), Some("Blood orc"));
        assert_eq!(cast.canonical_speaker("Nobody"), None);
        assert_eq!(cast.canonical_speaker(""), None);
        assert!(is_known_speaker("lucian") && !is_known_speaker("Jack Russell"));

        let speakers = named(&[
            (NEW_LINE, "Zane"),
            (NEW_LINE + 1, "Nobody"),
            (NEW_LINE + 2, "jack"),
            // Jack's own line on the disc: a mod cannot give it to Zane.
            (10101003, "Zane"),
        ]);
        let (mods, refused) = cast.resolve_mod_story_speakers(&speakers);
        let (jack, zane) = (cast.row_named("Jack"), cast.row_named("Zane"));
        assert_eq!(mods.len(), 2);
        assert_eq!(mods.row(NEW_LINE), zane);
        assert_eq!(mods.row(NEW_LINE + 2), jack);
        let reasons: Vec<_> = refused
            .iter()
            .map(|refusal| (refusal.alias, refusal.reason))
            .collect();
        assert_eq!(
            reasons,
            [
                (10101003, StorySpeakerReason::ShippedLine),
                (NEW_LINE + 1, StorySpeakerReason::UnknownSpeaker),
            ]
        );
        let message = refused[1].to_string();
        assert!(message.starts_with("sound:3/99001002: speaker `Nobody`"));

        assert_eq!(cast.row_with_mods(3, NEW_LINE, &mods), zane);
        assert_eq!(cast.row_with_mods(3, 10101003, &mods), jack);
        // A line no mod names is the rest; other kinds are keyed by number.
        assert_eq!(cast.row_with_mods(3, NEW_LINE + 1, &mods), None);
        assert_eq!(cast.row_with_mods(0, NEW_LINE, &mods), None);
        let none = ModStorySpeakers::default();
        assert_eq!(cast.row_with_mods(3, NEW_LINE, &none), None);
    }

    #[test]
    fn a_plan_routes_a_mod_line_with_its_speaker_and_one_without_with_the_rest() {
        let cast = cast();
        let speakers = named(&[(NEW_LINE, "Zane"), (NEW_LINE + 2, "Jack")]);
        let (mods, refused) = cast.resolve_mod_story_speakers(&speakers);
        assert!(refused.is_empty());
        // Mixed on an English game: Zane's new line is Japanese, Jack's
        // English, and a new line with no speaker stays with the rest.
        let mixed = VoicePlan::new(|row| !cast.mixed_human(row), false);
        assert!(mixed.uses_other_with(3, NEW_LINE, &mods));
        assert!(!mixed.uses_other_with(3, NEW_LINE + 2, &mods));
        assert!(!mixed.uses_other_with(3, NEW_LINE + 1, &mods));
        let none = ModStorySpeakers::default();
        assert!(!mixed.uses_other_with(3, NEW_LINE, &none));
        // Mixed-Inverse on a Japanese game: the rest goes to English.
        let inverse = VoicePlan::new(|row| !cast.mixed_human(row), true);
        assert!(inverse.uses_other_with(3, NEW_LINE + 1, &mods));
        assert!(!inverse.uses_other_with(3, NEW_LINE + 2, &mods));
        // One whole language: everyone, mod lines included.
        let whole = VoicePlan::default();
        assert!(whole.uses_other_with(3, NEW_LINE, &mods));
        assert!(whole.uses_other_with(3, NEW_LINE + 2, &mods));
    }

    /// The only test that sets the loaded speakers, on lines no other test
    /// reads; it clears them again.
    #[test]
    fn loaded_mod_speakers_reach_every_plan_until_cleared() {
        const LINE: u32 = 99_002_001;
        let cast = cast();
        let mixed = VoicePlan::new(|row| !cast.mixed_human(row), false);
        assert!(!mixed.uses_other(3, LINE));
        let refused = set_mod_story_speakers(named(&[(LINE, "Zane"), (10101003, "Zane")]));
        assert_eq!(refused.len(), 1, "Jack's own line stays his");
        assert_eq!(cast.speaker_row(3, LINE), cast.row_named("Zane"));
        assert!(mixed.uses_other(3, LINE) && !mixed.uses_other(3, 10101003));
        assert!(set_mod_story_speakers(BTreeMap::new()).is_empty());
        assert_eq!(cast.speaker_row(3, LINE), None);
        assert!(!mixed.uses_other(3, LINE));
    }
}
