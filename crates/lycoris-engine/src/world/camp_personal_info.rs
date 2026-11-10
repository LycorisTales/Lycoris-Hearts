use super::camp_personal::{CampPersonalPresentation, admitted_attack_slots};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PersonalInfoMessage {
    Skill(u16),
    Equipment(u16),
    Technique {
        character: u16,
        style: u8,
        weapon: u8,
        id: u8,
    },
}

impl PersonalInfoMessage {
    pub fn from_focus(facts: &CampPersonalPresentation, focus: u8) -> Option<Self> {
        match focus {
            2 => Some(Self::Skill(facts.stats.skill)),
            // 4031E0..403258 deletes this window for a noncurrent member's gear.
            3..=6 if facts.current_hero => Some(Self::Equipment(
                facts.equipment[usize::from(focus - 3)].unwrap_or(0),
            )),
            7..=11 => {
                let costs = facts.technique_costs?;
                let (slots, _) =
                    admitted_attack_slots(facts.attacks.configured, &costs, facts.attacks.capacity)
                        .ok()?;
                Some(Self::Technique {
                    character: facts.character,
                    style: facts.attacks.style,
                    weapon: facts.attacks.weapon_class,
                    id: slots[usize::from(focus - 7)],
                })
            }
            // 403260..4032A4 removes the panel on name, commands and Volty.
            _ => None,
        }
    }
    fn fold_digest(self, fold: &mut impl FnMut(u32)) {
        match self {
            Self::Skill(id) => {
                fold(1);
                fold(u32::from(id));
            }
            Self::Equipment(id) => {
                fold(2);
                fold(u32::from(id));
            }
            Self::Technique {
                character,
                style,
                weapon,
                id,
            } => {
                fold(3);
                fold(u32::from(character));
                fold(u32::from(style));
                fold(u32::from(weapon));
                fold(u32::from(id));
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PersonalInfoWindow {
    pub message: PersonalInfoMessage,
    entry_bits: u32,
    exit_bits: Option<u32>,
    pub alpha: u8,
}
impl PersonalInfoWindow {
    pub fn entry_clock(self) -> f32 {
        f32::from_bits(self.entry_bits)
    }
    pub fn exit_clock(self) -> Option<f32> {
        self.exit_bits.map(f32::from_bits)
    }
    fn tick(&mut self, sync: f32) {
        if let Some(exit) = self.exit_bits.as_mut() {
            *exit = (f32::from_bits(*exit) + sync).to_bits();
        } else {
            self.entry_bits = (self.entry_clock() + sync).min(9.0).to_bits();
            // Setup3215F4 passes9.0. MessageFade::Run31C830 waits for the
            // nine-frame PAF274 entry, then Fade::Run31CD70 rounds9*sync.
            if self.entry_clock() >= 9.0 {
                self.alpha =
                    (u32::from(self.alpha) + (9.0 * sync).round_ties_even() as u32).min(128) as u8;
            }
        }
    }
    fn fold_digest(self, fold: &mut impl FnMut(u32)) {
        self.message.fold_digest(fold);
        fold(self.entry_bits);
        fold(self.exit_bits.unwrap_or(u32::MAX));
        fold(u32::from(self.alpha));
    }
}

/// Active and departing windows retain their own message and PAF clocks.
/// Changing text in a live panel resets its fade, not its entry animation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PersonalInfo {
    pub active: Option<PersonalInfoWindow>,
    pub departing: Option<PersonalInfoWindow>,
    pub detail: Option<PersonalItemDetail>,
    /// An older detail still playing its exit (PAF 8) when a newer one opened:
    /// CCampEquipSelectWindow clears +0x118 at once on close (4005A4), so a
    /// new detail can open while the old one leaves (guard 4004C4 counts it).
    pub closing: Option<PersonalItemDetail>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PersonalItemDetail {
    pub item: u16,
    entry_bits: u32,
    exit_bits: Option<u32>,
}

impl PersonalItemDetail {
    pub fn entry_clock(self) -> f32 {
        f32::from_bits(self.entry_bits)
    }

    pub fn exit_clock(self) -> Option<f32> {
        self.exit_bits.map(f32::from_bits)
    }
}

impl PersonalInfo {
    /// The open detail, not one playing its exit.
    #[must_use]
    pub fn detail_open(&self) -> bool {
        self.detail.is_some_and(|detail| detail.exit_bits.is_none())
    }
    /// Detail windows still in the window list (open or exiting).
    #[must_use]
    pub fn detail_windows(&self) -> usize {
        usize::from(self.detail.is_some()) + usize::from(self.closing.is_some())
    }
    pub fn open_detail(&mut self, item: u16) -> bool {
        if item == 0 || self.detail_open() {
            return false;
        }
        if let Some(leaving) = self.detail.take() {
            self.closing = Some(leaving);
        }
        self.detail = Some(PersonalItemDetail {
            item,
            entry_bits: 0,
            exit_bits: None,
        });
        true
    }

    pub fn close_detail(&mut self) -> bool {
        let Some(detail) = self.detail.as_mut() else {
            return false;
        };
        if detail.entry_clock() < 9.0 || detail.exit_bits.is_some() {
            return false;
        }
        detail.exit_bits = Some(0);
        true
    }

    pub fn tick(&mut self, wanted: Option<PersonalInfoMessage>, sync: f32) {
        if let Some(detail) = self.closing.as_mut()
            && let Some(exit) = detail.exit_clock()
        {
            detail.exit_bits = Some((exit + sync).to_bits());
            if exit + sync >= 9.0 {
                self.closing = None;
            }
        }
        if let Some(detail) = self.detail.as_mut() {
            if let Some(exit) = detail.exit_clock() {
                detail.exit_bits = Some((exit + sync).to_bits());
                if exit + sync >= 9.0 {
                    self.detail = None;
                }
            } else {
                detail.entry_bits = (detail.entry_clock() + sync).to_bits();
            }
        }
        if let Some(window) = self.departing.as_mut() {
            window.tick(sync);
            if window.exit_clock().is_some_and(|clock| clock >= 9.0) {
                self.departing = None;
            }
        }
        match (self.active.as_mut(), wanted) {
            (Some(window), Some(message)) => {
                window.tick(sync);
                if window.message != message {
                    // SwitchMsg402E30 calls MessageFade::SetID(-2).
                    window.message = message;
                    window.alpha = 0;
                }
            }
            (None, Some(message)) => {
                self.active = Some(PersonalInfoWindow {
                    message,
                    entry_bits: 0,
                    exit_bits: None,
                    alpha: 0,
                });
            }
            (Some(_), None) => {
                let mut window = self.active.take().unwrap();
                window.exit_bits = Some(0);
                self.departing = Some(window);
            }
            (None, None) => {}
        }
    }
    pub fn fold_digest(self, fold: &mut impl FnMut(u32)) {
        fold(u32::from(self.detail.is_some()));
        if let Some(detail) = self.detail {
            fold(u32::from(detail.item));
            fold(detail.entry_bits);
            fold(detail.exit_bits.unwrap_or(u32::MAX));
        }
        if let Some(detail) = self.closing {
            fold(u32::from(detail.item));
            fold(detail.exit_bits.unwrap_or(u32::MAX));
        }
        for window in [self.active, self.departing] {
            fold(u32::from(window.is_some()));
            if let Some(window) = window {
                window.fold_digest(fold);
            }
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/camp_personal_info/tests.rs"]
mod tests;
