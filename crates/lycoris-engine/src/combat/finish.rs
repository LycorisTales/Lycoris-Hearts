//! USA battle finish conditions, independent of field/runtime ownership.
//!
//! Authority: step1_02 `CBtlFinishCheck::SetConditions` 0x3BFBC0,
//! `ProcessCheck` 0x3BF700, and its four term implementations. The verified
//! reading is `docs/combat_system/01_lifecycle.md` §3 and `progress/AUDIT.md`.
//! Callers must qualify the roster and action evidence before evaluating it.
//! In particular, an empty roster has native meaning; it is not "still loading".

/// Three script-selected lists, followed by the fixed hero-death list.
pub const FINISH_LIST_COUNT: usize = 4;
const TERMS_PER_LIST: usize = 3;
const MAX_FINISH_TERMS: usize = 3 * TERMS_PER_LIST + 1;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FinishCondition {
    pub code: u8,
    pub parameter: u32,
}

impl FinishCondition {
    pub const fn new(code: u8, parameter: u32) -> Self {
        Self { code, parameter }
    }
}

/// Values obtained from the battle plugins, not inferred from persistent HP.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FinishCharacter {
    pub team: u8,
    pub leader: bool,
    pub effect: bool,
    pub hero: bool,
    /// Action::IsDyingProcessFinished (vt+0xEC); HP zero is insufficient.
    pub dying_process_finished: bool,
    /// Control::IsEscaped (vt+0x58).
    pub escaped: bool,
    pub hp: u32,
    pub hp_max: u32,
}

/// A successful field GetCharacterClass2(class_id, 0, 0, 0) lookup.
///
/// `battle_character` is the first SieveByChrCls match, expressed as an index
/// into FinishFrame::characters. None means that field object has no battle
/// counterpart. No row means the field lookup failed. Class ids alone must
/// not be used to bypass the native field-object lookup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FieldClassEvidence {
    pub class_id: u32,
    pub battle_character: Option<usize>,
}

/// CBtlChrInvestigatorForFinCheck bytes 0/1/2/4 and word +8.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FinishInvestigator {
    pub flags: u8,
    pub guard_breaks: u8,
    pub guard_revenges: u8,
    pub best_chain: u8,
    pub used_attacks: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HeroActionEvidence {
    /// Result of MakeInvestigatorForFinCheck, not an unqueried/missing record.
    /// Native allocation failure returns true for every HeroAction term.
    pub investigator: Option<FinishInvestigator>,
    /// Low byte of GetActionStatus after SetAnnulChain, when it is requested.
    pub action_status: u8,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct FinishFrame<'a> {
    /// BattleMain+0x4C after this unpaused BattleLoop added gfSyncCount.
    pub elapsed: f32,
    pub characters: &'a [FinishCharacter],
    pub field_classes: &'a [FieldClassEvidence],
    /// None means SieveByHero found no hero; it does not mean allocation failed.
    pub hero_action: Option<HeroActionEvidence>,
}

/// The countdown word at party+0x488 (event value 30).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CountdownValue {
    Known(i32),
    /// Non-finite/out-of-i32-range cvt.w.s is not qualified by the research.
    /// Preserve its source bits rather than invent Rust's saturating result.
    UnqualifiedConversion {
        source_bits: u32,
    },
}

impl CountdownValue {
    fn from_remaining(remaining: f32) -> Self {
        let truncated = remaining.trunc();
        if truncated.is_finite() && truncated >= i32::MIN as f32 && truncated < 2_147_483_648.0 {
            Self::Known(truncated as i32)
        } else {
            Self::UnqualifiedConversion {
                source_bits: remaining.to_bits(),
            }
        }
    }
}

/// Side effects occur in term order, including after an earlier term succeeds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum FinishEffect {
    WriteCountdown(CountdownValue),
    AnnulHeroChain,
    LatchEscaped,
}

/// The native setup has at most ten terms, each producing at most one effect.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FinishEffects {
    entries: [Option<FinishEffect>; MAX_FINISH_TERMS],
    len: usize,
}

impl Default for FinishEffects {
    fn default() -> Self {
        Self {
            entries: [None; MAX_FINISH_TERMS],
            len: 0,
        }
    }
}

impl FinishEffects {
    pub fn iter(&self) -> impl Iterator<Item = &FinishEffect> {
        self.entries[..self.len].iter().flatten()
    }

    pub const fn len(&self) -> usize {
        self.len
    }

    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn push(&mut self, effect: FinishEffect) {
        self.entries[self.len] = Some(effect);
        self.len += 1;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FinishResult {
    /// 1..4 in native priority order, not a universal victory/defeat enum.
    pub list: u8,
    pub code: u8,
    pub escaped: bool,
}

impl FinishResult {
    pub const fn word(self) -> u16 {
        // The fixed hero-death list suppresses the escaped bit and code.
        if self.list == 4 {
            0x0400
        } else {
            ((self.list as u16) << 8) | self.code as u16 | if self.escaped { 0x8000 } else { 0 }
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FinishEvaluation {
    /// None means no write to Radi+0x31C, not "clear an earlier result".
    pub result: Option<FinishResult>,
    pub effects: FinishEffects,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum FinishTerm {
    CharacterStatus { team: u8, leader: u8, status: u8 },
    TimePassing(u32),
    HeroAction { case: u8, threshold: u16 },
    CharacterHp { class_id: u32, percent: u8 },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct FinishList {
    code: u8,
    terms: [Option<FinishTerm>; TERMS_PER_LIST],
    // Native term+8. SetConditions always initializes it to zero.
    must: [u8; TERMS_PER_LIST],
}

impl FinishList {
    fn configured(condition: FinishCondition) -> Self {
        use FinishTerm::{CharacterHp as Hp, HeroAction as Ha, TimePassing as T};
        fn cs(team: u8, leader: u8, status: u8) -> Option<FinishTerm> {
            Some(FinishTerm::CharacterStatus {
                team,
                leader,
                status,
            })
        }
        let time = Some(T(condition.parameter));
        let threshold = condition.parameter as u16;
        let terms = match condition.code {
            0x01 => [cs(0, 0, 0), None, None],
            0x02 => [cs(1, 0, 0), None, None],
            0x03 => [cs(0xff, 0, 0), None, None],
            0x04 => [time, None, None],
            0x05 => [cs(0, 2, 0), cs(0, 0, 1), None],
            0x06 => [cs(0, 0, 1), None, None],
            0x07 => [cs(1, 0, 1), None, None],
            0x08 => [cs(1, 2, 0), None, None],
            0x09 => [cs(0xfe, 0, 0), None, None],
            0x0a => [cs(0, 2, 0), None, None],
            0x0b => [cs(1, 2, 0), cs(1, 2, 1), None],
            0x0c => [cs(0xfe, 0, 0), cs(0xfe, 0, 1), None],
            0x0d => [time, cs(0xfe, 0, 0), None],
            0x0e => [time, cs(0xff, 0, 0), None],
            0x0f => [time, cs(0xfe, 0, 0), cs(0xff, 0, 0)],
            0x10 => [
                Some(Ha {
                    case: 0,
                    threshold: 0,
                }),
                cs(0xfe, 0, 0),
                None,
            ],
            0x11 => [
                Some(Ha {
                    case: 1,
                    threshold: 0,
                }),
                None,
                None,
            ],
            0x12 => [Some(Ha { case: 2, threshold }), None, None],
            0x13 => [Some(Ha { case: 3, threshold }), None, None],
            0x14 => [Some(Ha { case: 5, threshold }), None, None],
            0x15 => [
                time,
                Some(Ha {
                    case: 4,
                    threshold: 0,
                }),
                cs(0xff, 0, 0),
            ],
            0x16..=0x1f => [
                time,
                Some(Ha {
                    case: 6,
                    threshold: u16::from(condition.code - 0x16),
                }),
                cs(0xff, 0, 0),
            ],
            0x20..=0x23 => {
                let class_id = [0x01, 0x0a, 0xa1, 0x9f][usize::from(condition.code - 0x20)];
                [
                    Some(Hp {
                        class_id,
                        percent: condition.parameter as u8,
                    }),
                    None,
                    None,
                ]
            }
            0x24 => [cs(0, 0, 1), cs(1, 0, 1), None],
            0x25 => [
                cs(0xff, 0, 0),
                Some(Ha {
                    case: 7,
                    threshold: 0,
                }),
                None,
            ],
            // Code 0 creates no term; codes >=0x26 also create nothing.
            _ => [None; TERMS_PER_LIST],
        };
        Self {
            code: condition.code,
            terms,
            must: [0; TERMS_PER_LIST],
        }
    }
}

/// Inline, checkpointable native finish state with no retained heap allocation.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FinishCheck {
    conditions: [FinishCondition; 3],
    lists: [FinishList; FINISH_LIST_COUNT],
    escape_enabled: [bool; 4],
    escaped: bool,
    countdown: Option<CountdownValue>,
}

impl FinishCheck {
    pub fn needs_hero_investigator(&self) -> bool {
        self.lists
            .iter()
            .flat_map(|list| list.terms.iter().flatten())
            .any(|term| matches!(term, FinishTerm::HeroAction { .. }))
    }
    /// CBtlFinishCheck::Init (USA 0x3BFFE0), with fresh BattleMain escaped state.
    pub fn new(conditions: [FinishCondition; 3], hero_exists: bool) -> Self {
        let mut lists = [FinishList::default(); FINISH_LIST_COUNT];
        for (list, condition) in lists.iter_mut().zip(conditions) {
            *list = FinishList::configured(condition);
        }
        if hero_exists {
            lists[3].terms[0] = Some(FinishTerm::CharacterStatus {
                team: 0xff,
                leader: 0,
                status: 0,
            });
        }
        let mut check = Self {
            conditions,
            lists,
            escape_enabled: [false; 4],
            escaped: false,
            countdown: None,
        };
        for list in &check.lists {
            for term in list.terms.iter().flatten() {
                match *term {
                    FinishTerm::CharacterStatus {
                        team, status: 1, ..
                    } => match team {
                        0 | 0xff => check.escape_enabled[0] = true,
                        1 => check.escape_enabled[1] = true,
                        0xfe => check.escape_enabled[1..].fill(true),
                        _ => {}
                    },
                    FinishTerm::TimePassing(parameter) => {
                        check.countdown = Some(CountdownValue::Known(parameter as i32));
                    }
                    _ => {}
                }
            }
        }
        check
    }

    /// Reset before a new battle; returns its ordered TimePassing SetParam writes.
    pub fn reset(&mut self, conditions: [FinishCondition; 3], hero_exists: bool) -> FinishEffects {
        *self = Self::new(conditions, hero_exists);
        self.initial_effects()
    }

    pub fn initial_effects(&self) -> FinishEffects {
        let mut effects = FinishEffects::default();
        for term in self
            .lists
            .iter()
            .flat_map(|list| list.terms.iter().flatten())
        {
            if let FinishTerm::TimePassing(parameter) = *term {
                effects.push(FinishEffect::WriteCountdown(CountdownValue::Known(
                    parameter as i32,
                )));
            }
        }
        effects
    }

    pub const fn conditions(&self) -> &[FinishCondition; 3] {
        &self.conditions
    }

    /// These flags qualify the Flee Ball effect; they do not gate escape control.
    pub const fn escape_enabled(&self) -> [bool; 4] {
        self.escape_enabled
    }

    pub const fn escaped(&self) -> bool {
        self.escaped
    }

    pub const fn countdown(&self) -> Option<CountdownValue> {
        self.countdown
    }

    pub const fn retained_bytes(&self) -> usize {
        0
    }

    /// Evaluate complete lists in priority order; do not short-circuit their OR.
    pub fn process(&mut self, frame: &FinishFrame<'_>) -> FinishEvaluation {
        let mut evaluation = FinishEvaluation::default();
        for index in 0..FINISH_LIST_COUNT {
            let list = self.lists[index];
            let mut satisfied = false;
            for (term, must) in list.terms.into_iter().zip(list.must) {
                if let Some(term) = term {
                    if self.process_term(term, frame, &mut evaluation.effects) {
                        satisfied = true;
                    } else if must == 1 {
                        satisfied = false;
                    }
                }
            }
            if satisfied {
                let list_number = index as u8 + 1;
                evaluation.result = Some(FinishResult {
                    list: list_number,
                    code: if list_number == 4 { 0 } else { list.code },
                    escaped: list_number != 4 && self.escaped,
                });
                break;
            }
        }
        evaluation
    }

    fn process_term(
        &mut self,
        term: FinishTerm,
        frame: &FinishFrame<'_>,
        effects: &mut FinishEffects,
    ) -> bool {
        match term {
            FinishTerm::CharacterStatus {
                team,
                leader,
                status,
            } => {
                let mut matched = 0;
                for character in frame.characters {
                    let same_team = match team {
                        0xfe => character.team != 0,
                        0xff => character.hero,
                        _ => character.team == team,
                    };
                    let same_role = match leader {
                        1 => !character.leader,
                        2 => character.leader,
                        _ => true,
                    };
                    if character.effect || !same_team || !same_role {
                        continue;
                    }
                    matched += 1;
                    if !(if status == 0 {
                        character.dying_process_finished
                    } else {
                        character.escaped
                    }) {
                        return false;
                    }
                }
                if status == 0 {
                    true // Empty death sets succeed (USA 0x3BF58C..0x3BF6D4).
                } else if matched != 0 {
                    self.escaped = true;
                    effects.push(FinishEffect::LatchEscaped);
                    true
                } else {
                    false
                }
            }
            FinishTerm::TimePassing(parameter) => {
                let limit = parameter as f32; // Native unsigned-to-float conversion.
                let remaining = CountdownValue::from_remaining(limit - frame.elapsed);
                self.countdown = Some(remaining);
                effects.push(FinishEffect::WriteCountdown(remaining));
                limit <= frame.elapsed
            }
            FinishTerm::HeroAction { case, threshold } => {
                let Some(hero) = frame.hero_action else {
                    return false;
                };
                let Some(investigator) = hero.investigator else {
                    return true;
                };
                let commit = match case {
                    0 => return investigator.flags & 1 != 0,
                    1 => return investigator.flags & 8 != 0,
                    2 => u16::from(investigator.guard_breaks) >= threshold,
                    3 => u16::from(investigator.guard_revenges) >= threshold,
                    4 => return investigator.flags & 6 != 0,
                    5 => u16::from(investigator.best_chain) >= threshold,
                    6 => {
                        investigator.flags & 0x18 != 0
                            || (0..10).any(|attack| {
                                attack != u32::from(threshold)
                                    && investigator.used_attacks & (1 << attack) != 0
                            })
                    }
                    7 => return investigator.flags & 0x20 != 0,
                    _ => return true,
                };
                if commit {
                    effects.push(FinishEffect::AnnulHeroChain);
                    hero.action_status != 0x0d
                } else {
                    false
                }
            }
            FinishTerm::CharacterHp { class_id, percent } => {
                let Some(character) = frame
                    .field_classes
                    .iter()
                    .find(|entry| entry.class_id == class_id)
                    .and_then(|entry| entry.battle_character)
                    .and_then(|index| frame.characters.get(index))
                else {
                    return false;
                };
                character.hp_max == 0
                    || (character.hp as f32 / character.hp_max as f32) < f32::from(percent) / 100.0
            }
        }
    }

    /// Stable words for the owning session's digest (including every mutable bit).
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        for condition in self.conditions {
            fold(u32::from(condition.code));
            fold(condition.parameter);
        }
        fold(u32::from(self.lists[3].terms[0].is_some()));
        for list in self.lists {
            for must in list.must {
                fold(u32::from(must));
            }
        }
        for enabled in self.escape_enabled {
            fold(u32::from(enabled));
        }
        fold(u32::from(self.escaped));
        match self.countdown {
            None => fold(0),
            Some(CountdownValue::Known(value)) => {
                fold(1);
                fold(value as u32);
            }
            Some(CountdownValue::UnqualifiedConversion { source_bits }) => {
                fold(2);
                fold(source_bits);
            }
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/combat/finish.rs"]
mod tests;
