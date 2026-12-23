//! Mod feature `kh2-combo`: the battle command menu and the L1 shortcut
//! panel while Jack holds a Keyblade. Pure rules: the world hands in what
//! each row can do and acts on what comes back.
use crate::pad;
use std::sync::Arc;

/// Rows on each page of the top menu.
pub const ROWS: usize = 4;
/// Shortcut slots, in button order: Circle, Triangle, Square, Cross.
pub const SHORTCUT_BUTTONS: [u16; 4] = [pad::CIRCLE, pad::TRIANGLE, pad::SQUARE, pad::CROSS];
/// The spell whose Magic entry opens the party list: Cure. The member
/// chosen there is its centre.
pub const PARTY_SPELL: u8 = 3;

/// A top-menu row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Row {
    Attack,
    Magic,
    Items,
    Limit,
    Command,
    Link,
}

/// The rows of page `second`.
pub fn rows(second: bool) -> [Row; ROWS] {
    if second {
        [Row::Attack, Row::Command, Row::Items, Row::Link]
    } else {
        [Row::Attack, Row::Magic, Row::Items, Row::Limit]
    }
}

/// What a row or entry can do; its text colour follows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum Status {
    /// Usable.
    #[default]
    Usable,
    /// A list whose entries are all unusable: it still opens.
    Exhausted,
    /// Usable, but the cost is more than is left (it overspends).
    Short,
    /// Refused with the refusal sound.
    Refused,
    /// Not learned yet: shows `?` and is refused.
    Unknown,
}

impl Status {
    /// Whether deciding it goes ahead.
    pub fn selectable(self) -> bool {
        matches!(self, Self::Usable | Self::Exhausted | Self::Short)
    }
}

/// The Limit row as its owner reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum LimitState {
    /// Not learned: shows `?`.
    #[default]
    Unknown,
    /// Learned but not usable now.
    Greyed,
    Usable,
}

/// The reaction command: a command offered on the reaction button above
/// the menu while its owner offers it. Owners re-offer it every Run.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Reaction {
    /// The text key of its label.
    pub label: String,
    pub status: Status,
}

/// Which animation the reaction prompt plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum ReactionShow {
    /// Shown and offered.
    In,
    /// Gone without being used: a short fade.
    #[default]
    Out,
    /// Gone after being used: the used command's label holds, then fades.
    OutUsed,
}

/// The reaction prompt as drawn: what it shows and its clocks.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ReactionPrompt {
    pub show: ReactionShow,
    /// The label shown: the offered one, or the used one while it fades.
    pub label: Option<String>,
    /// Runs since the animation (re)started.
    pub clock: u32,
    /// Whether the prompt was offered since the menu started.
    pub active: bool,
    /// Runs since the last use, while its flash plays.
    pub flash: Option<u32>,
    /// The label offered on the previous Run.
    offered: Option<String>,
    /// The label of a use that may still fade out.
    used: Option<String>,
    started: bool,
}

impl ReactionPrompt {
    /// One Run after the input: `offered` is the label offered this Run and
    /// `used` whether it was used.
    pub fn update(&mut self, offered: Option<&str>, used: bool) {
        let show = match offered {
            Some(_) => ReactionShow::In,
            None if self.used.is_some() => ReactionShow::OutUsed,
            None => ReactionShow::Out,
        };
        let changed = !self.started || self.offered.as_deref() != offered || self.show != show;
        self.started = true;
        if let Some(label) = offered {
            self.active = true;
            self.used = used.then(|| label.to_owned());
            self.label = Some(label.to_owned());
        } else {
            self.label = self.used.clone();
        }
        self.clock = if changed {
            0
        } else {
            self.clock.saturating_add(1)
        };
        self.show = show;
        self.offered = offered.map(str::to_owned);
        self.flash = if used {
            Some(0)
        } else {
            self.flash.map(|clock| clock.saturating_add(1))
        };
    }

    /// Whether the prompt is drawn: while offered, after it was once
    /// offered (its fade ends it), or on the Run its fade restarted.
    pub fn drawn(&self) -> bool {
        self.show == ReactionShow::In || self.active || self.clock == 0
    }

    fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(self.show as u32 | (u32::from(self.active) << 4) | (u32::from(self.started) << 5));
        fold(self.clock);
        fold(self.flash.unwrap_or(u32::MAX));
        for text in [&self.label, &self.offered, &self.used] {
            fold(text.as_ref().map_or(u32::MAX, |text| text.len() as u32));
            for byte in text.iter().flat_map(|text| text.bytes()) {
                fold(u32::from(byte));
            }
        }
    }
}

/// One sub-menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Sub {
    Magic,
    Link,
}

/// What the rows can do this Run.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Facts {
    /// Each spell's status, in spell order; a spell not learned is
    /// [`Status::Unknown`] and the Magic list leaves it out.
    pub spells: [Status; 6],
    /// Each spell's tier as cast, for its name (0: not learned).
    pub spell_tiers: [u8; 6],
    pub items: Status,
    pub command: Status,
    /// The learned links (their numbers) with their status.
    pub links: Vec<(u8, Status)>,
    /// The party members the party list offers.
    pub party: usize,
    pub limit: LimitState,
    /// The text key the Limit row shows in place of its own name.
    pub limit_label: Option<String>,
    /// The link that runs, which the Link row then breaks.
    pub link_active: Option<u8>,
    pub reaction: Option<Reaction>,
    /// The menu colour: true where fleeing is possible.
    pub can_flee: bool,
    /// The shortcut panel's spells.
    pub shortcuts: super::kh2_shortcuts::Shortcuts,
}

impl Facts {
    /// The Magic row: a list whose spells are all refused still opens; `?`
    /// until a spell is learned.
    pub fn magic(&self) -> Status {
        if magic_list(&self.spells).is_empty() {
            Status::Unknown
        } else {
            list_status(
                magic_list(&self.spells)
                    .iter()
                    .map(|s| self.spells[usize::from(*s)]),
            )
        }
    }

    /// The Link row: `?` until a link is learned.
    pub fn link(&self) -> Status {
        if self.links.is_empty() {
            Status::Unknown
        } else {
            list_status(self.links.iter().map(|(_, status)| *status))
        }
    }

    pub fn limit_status(&self) -> Status {
        match self.limit {
            LimitState::Unknown => Status::Unknown,
            LimitState::Greyed => Status::Refused,
            LimitState::Usable => Status::Usable,
        }
    }

    /// Row `row`'s status.
    pub fn status(&self, row: Row) -> Status {
        match row {
            Row::Attack => Status::Usable,
            Row::Magic => self.magic(),
            Row::Items => self.items,
            Row::Limit => self.limit_status(),
            Row::Command => self.command,
            Row::Link if self.link_active.is_some() => Status::Usable,
            Row::Link => self.link(),
        }
    }
}

/// The spells the Magic list shows, in spell order: the learned ones.
pub fn magic_list(spells: &[Status; 6]) -> Vec<u8> {
    (0..spells.len() as u8)
        .filter(|spell| spells[usize::from(*spell)] != Status::Unknown)
        .collect()
}

fn list_status(statuses: impl Iterator<Item = Status>) -> Status {
    let mut any = false;
    for status in statuses {
        any = true;
        if status.selectable() {
            return Status::Usable;
        }
    }
    if any {
        Status::Exhausted
    } else {
        Status::Refused
    }
}

/// A sound the menu plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sound {
    Cursor,
    Open,
    Back,
    Refused,
    Page,
}

/// What the world does after the menu's input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Cast(u8),
    /// A spell centred on the party list's member.
    CastOn(u8, u8),
    Items,
    Command,
    Link(u8),
    Limit,
    Reaction,
}

/// The menu's input result.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outcome {
    pub sounds: Vec<Sound>,
    pub decision: Option<Decision>,
    /// Whether the decision came from the shortcut panel.
    pub shortcut: bool,
    /// Buttons the menu took this Run; the attack, jump and guard see the
    /// press without them.
    pub taken: u16,
}

/// What the rows showed on the last Run, for drawing.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct View {
    pub spells: [Status; 6],
    pub spell_tiers: [u8; 6],
    /// Each page's rows.
    pub rows: [[Status; ROWS]; 2],
    pub links: Vec<(u8, Status)>,
    pub limit_label: Option<String>,
    /// Whether the Link row breaks the running link.
    pub link_breaks: bool,
    pub party: usize,
    pub shortcuts: super::kh2_shortcuts::Shortcuts,
}

impl View {
    pub fn of(facts: &Facts) -> Self {
        let page = |second: bool| rows(second).map(|row| facts.status(row));
        Self {
            spells: facts.spells,
            spell_tiers: facts.spell_tiers,
            rows: [page(false), page(true)],
            links: facts.links.clone(),
            limit_label: facts.limit_label.clone(),
            link_breaks: facts.link_active.is_some(),
            party: facts.party,
            shortcuts: facts.shortcuts,
        }
    }

    fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        let code = |status: Status| status as u32;
        for status in self.spells.iter().chain(self.rows.iter().flatten()) {
            fold(code(*status));
        }
        for tier in self.spell_tiers {
            fold(u32::from(tier));
        }
        fold(self.links.len() as u32);
        for (number, status) in &self.links {
            fold(u32::from(*number) | (code(*status) << 8));
        }
        fold(u32::from(self.link_breaks));
        fold(u32::from(self.limit_label.is_some()));
        for byte in self.limit_label.iter().flat_map(|label| label.bytes()) {
            fold(u32::from(byte));
        }
        fold(self.party as u32);
        self.shortcuts.fold_digest(fold);
    }
}

/// The menu as published for drawing, with the link names' text.
#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MenuFrame {
    pub menu: Menu,
    #[serde_as(as = "Option<crate::snapshot::SharedBytes>")]
    pub link_names: Option<Arc<[u8]>>,
    /// The party list's names, as glyph words.
    #[serde(default)]
    pub party_names: Vec<Vec<u16>>,
}

impl MenuFrame {
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        self.menu.fold_digest(fold);
        fold(
            self.link_names
                .as_ref()
                .map_or(u32::MAX, |names| names.len() as u32),
        );
        fold(self.party_names.len() as u32);
        for word in self.party_names.iter().flatten() {
            fold(u32::from(*word));
        }
    }
}

/// The menu's state, kept with Jack's battle control.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Menu {
    pub second_page: bool,
    pub cursor: u8,
    pub sub: Option<Sub>,
    /// Each sub-menu's cursor, kept while it is closed.
    pub sub_cursors: [u8; 2],
    pub shortcuts: bool,
    /// Runs since the menu was first shown.
    pub shown: u32,
    /// Runs since the rows were last built anew (colour or page change).
    pub built: u32,
    /// Runs since the selected row last changed.
    pub selected: u32,
    /// Runs since the sub-menu or the shortcut panel opened.
    pub opened: u32,
    /// The party list, open over the Magic list.
    pub party: bool,
    /// The party list's cursor, kept while it is closed.
    pub party_cursor: u8,
    /// Runs since the party list opened.
    pub party_opened: u32,
    /// The colour the rows were built in.
    pub can_flee: bool,
    /// The page switch the title plays (until rebuilt).
    pub page_changed: bool,
    pub view: View,
    pub reaction: ReactionPrompt,
    /// While the item list chosen from the menu is up: the items used before
    /// it opened, and whether it has opened.
    pub items_wait: Option<(u32, bool)>,
    /// While a link chosen from the menu is being taken: the link that will
    /// run once it is (0, none, for a break).
    pub link_wait: Option<u8>,
}

fn sub_index(sub: Sub) -> usize {
    match sub {
        Sub::Magic => 0,
        Sub::Link => 1,
    }
}

impl Menu {
    /// The entries of sub-menu `sub` under `facts`.
    pub fn sub_len(sub: Sub, facts: &Facts) -> usize {
        match sub {
            Sub::Magic => magic_list(&facts.spells).len(),
            Sub::Link => facts.links.len(),
        }
    }

    pub fn sub_cursor(&self, sub: Sub) -> u8 {
        self.sub_cursors[sub_index(sub)]
    }

    /// One Run's clocks; a colour change rebuilds the rows.
    pub fn tick(&mut self, facts: &Facts) {
        self.view = View::of(facts);
        if self.shown == 0 {
            self.can_flee = facts.can_flee;
        }
        self.shown = self.shown.saturating_add(1);
        if facts.can_flee != self.can_flee {
            self.can_flee = facts.can_flee;
            self.built = 0;
            self.selected = 0;
            self.page_changed = false;
        } else {
            self.built = self.built.saturating_add(1);
            self.selected = self.selected.saturating_add(1);
        }
        self.opened = self.opened.saturating_add(1);
        self.party_opened = self.party_opened.saturating_add(1);
        if facts.party == 0 || self.sub != Some(Sub::Magic) {
            self.party = false;
        }
        self.party_cursor = self.party_cursor.min(facts.party.saturating_sub(1) as u8);
        if let Some(sub) = self.sub {
            let len = Self::sub_len(sub, facts);
            if len == 0 {
                self.sub = None;
            } else {
                let cursor = &mut self.sub_cursors[sub_index(sub)];
                *cursor = (*cursor).min(len as u8 - 1);
            }
        }
    }

    fn move_cursor(cursor: &mut u8, len: usize, down: bool) {
        let len = len.max(1) as u8;
        *cursor = if down {
            (*cursor + 1) % len
        } else {
            (*cursor + len - 1) % len
        };
    }

    fn open(&mut self, sub: Sub, out: &mut Outcome) {
        self.sub = Some(sub);
        self.opened = 0;
        out.sounds.push(Sound::Open);
    }

    /// The input of one Run: `pressed` and `held` are the raw pad's.
    pub fn input(&mut self, pressed: u16, held: u16, facts: &Facts) -> Outcome {
        let mut out = Outcome::default();
        let confirm = pad::confirm_button();
        let cancel = pad::cancel_button();
        // An offered reaction owns its button; pressing it skips the rest
        // of the menu's input for the Run.
        if let Some(reaction) = &facts.reaction {
            out.taken = pad::TRIANGLE;
            if pressed & pad::TRIANGLE != 0 {
                if reaction.status.selectable() {
                    out.decision = Some(Decision::Reaction);
                } else {
                    out.sounds.push(Sound::Refused);
                }
                return out;
            }
        }
        if held & pad::L1 != 0 {
            if !self.shortcuts {
                self.shortcuts = true;
                self.sub = None;
                self.opened = 0;
            }
            out.taken |= SHORTCUT_BUTTONS
                .iter()
                .fold(0, |taken, button| taken | button);
            if let Some(slot) = SHORTCUT_BUTTONS
                .iter()
                .position(|button| pressed & button != 0)
                // An empty slot does nothing.
                && let Some(spell) = facts.shortcuts.spell(slot)
            {
                if facts.spells[usize::from(spell)].selectable() {
                    out.decision = Some(Decision::Cast(spell));
                    out.shortcut = true;
                } else {
                    out.sounds.push(Sound::Refused);
                }
            }
            return out;
        }
        if self.shortcuts {
            self.shortcuts = false;
            self.cursor = 0;
            self.selected = 0;
        }
        let rows = rows(self.second_page);
        if self.party {
            out.taken = confirm | cancel;
            if pressed & confirm != 0 {
                out.decision = Some(Decision::CastOn(PARTY_SPELL, self.party_cursor));
            } else if pressed & (cancel | pad::LEFT) != 0 {
                self.party = false;
                out.sounds.push(Sound::Back);
            } else if pressed & (pad::UP | pad::DOWN) != 0 {
                Self::move_cursor(
                    &mut self.party_cursor,
                    facts.party,
                    pressed & pad::DOWN != 0,
                );
                out.sounds.push(Sound::Cursor);
            }
            return out;
        }
        if let Some(sub) = self.sub {
            out.taken |= confirm | cancel;
            let len = Self::sub_len(sub, facts);
            let cursor = &mut self.sub_cursors[sub_index(sub)];
            let listed = magic_list(&facts.spells);
            let spell = listed.get(usize::from(*cursor)).copied().unwrap_or(0);
            let status = match sub {
                Sub::Magic => facts.spells[usize::from(spell)],
                Sub::Link => facts.links[usize::from(*cursor)].1,
            };
            // Cure opens the party list in place of casting.
            let opens_party = sub == Sub::Magic && spell == PARTY_SPELL && facts.party > 0;
            if pressed & confirm != 0 {
                if !status.selectable() {
                    out.sounds.push(Sound::Refused);
                } else if opens_party {
                    self.party = true;
                    self.party_opened = 0;
                    out.sounds.push(Sound::Open);
                } else {
                    out.decision = Some(match sub {
                        Sub::Magic => Decision::Cast(spell),
                        Sub::Link => Decision::Link(facts.links[usize::from(*cursor)].0),
                    });
                }
            } else if pressed & pad::RIGHT != 0 && opens_party && status.selectable() {
                self.party = true;
                self.party_opened = 0;
                out.sounds.push(Sound::Open);
            } else if pressed & cancel != 0 {
                self.sub = None;
                self.cursor = 0;
                self.selected = 0;
                out.sounds.push(Sound::Back);
            } else if pressed & pad::LEFT != 0 {
                self.sub = None;
                out.sounds.push(Sound::Back);
            } else if pressed & (pad::UP | pad::DOWN) != 0 {
                Self::move_cursor(cursor, len, pressed & pad::DOWN != 0);
                out.sounds.push(Sound::Cursor);
            }
            return out;
        }
        let row = rows[usize::from(self.cursor)];
        let status = facts.status(row);
        if row != Row::Attack {
            out.taken |= confirm;
        }
        if pressed & confirm != 0 && out.taken & confirm != 0 {
            if !status.selectable() {
                out.sounds.push(Sound::Refused);
            } else {
                match row {
                    Row::Attack => {}
                    Row::Magic => self.open(Sub::Magic, &mut out),
                    Row::Link => match facts.link_active {
                        Some(number) => out.decision = Some(Decision::Link(number)),
                        None => self.open(Sub::Link, &mut out),
                    },
                    Row::Items => out.decision = Some(Decision::Items),
                    Row::Command => out.decision = Some(Decision::Command),
                    Row::Limit => out.decision = Some(Decision::Limit),
                }
            }
        } else if pressed & pad::RIGHT != 0 {
            if status.selectable() {
                match row {
                    Row::Magic => self.open(Sub::Magic, &mut out),
                    Row::Link if facts.link_active.is_none() => {
                        self.open(Sub::Link, &mut out);
                    }
                    _ => {}
                }
            }
        } else if pressed & pad::LEFT != 0 {
            self.second_page = !self.second_page;
            self.built = 0;
            self.selected = 0;
            self.page_changed = true;
            out.sounds.push(Sound::Page);
        } else if pressed & (pad::UP | pad::DOWN) != 0 {
            Self::move_cursor(&mut self.cursor, ROWS, pressed & pad::DOWN != 0);
            self.selected = 0;
            out.sounds.push(Sound::Cursor);
        }
        out
    }

    /// A decision went through: the menu returns to the top page's first
    /// row (the shortcut panel stays up).
    pub fn executed(&mut self, shortcut: bool) {
        if shortcut {
            return;
        }
        if let Some(sub) = self.sub.take() {
            self.sub_cursors[sub_index(sub)] = 0;
        }
        self.party = false;
        self.party_cursor = 0;
        self.cursor = 0;
        self.selected = 0;
    }

    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(u32::from(self.second_page));
        fold(u32::from(self.cursor));
        fold(self.sub.map_or(0, |sub| sub_index(sub) as u32 + 1));
        fold(u32::from(self.sub_cursors[0]) | (u32::from(self.sub_cursors[1]) << 8));
        fold(u32::from(self.shortcuts));
        fold(self.shown);
        fold(self.built);
        fold(self.selected);
        fold(self.opened);
        fold(u32::from(self.can_flee) | (u32::from(self.page_changed) << 1));
        fold(u32::from(self.party) | (u32::from(self.party_cursor) << 8));
        fold(self.party_opened);
        self.view.fold_digest(fold);
        self.reaction.fold_digest(fold);
        match self.items_wait {
            Some((used, opened)) => {
                fold(used);
                fold(u32::from(opened));
            }
            None => fold(u32::MAX),
        }
        fold(self.link_wait.map_or(u32::MAX, u32::from));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> Facts {
        Facts {
            links: vec![(1, Status::Usable), (4, Status::Refused)],
            can_flee: true,
            // Fire, Blizzard, Thunder and Cure on the shortcut slots.
            shortcuts: crate::combat::kh2_shortcuts::Shortcuts {
                slots: [Some(0), Some(1), Some(2), Some(3)],
            },
            ..Facts::default()
        }
    }

    #[test]
    fn cursor_wraps_and_pages_keep_it() {
        let facts = facts();
        let mut menu = Menu::default();
        let out = menu.input(pad::UP, 0, &facts);
        assert_eq!(menu.cursor, 3);
        assert_eq!(out.sounds, [Sound::Cursor]);
        menu.input(pad::DOWN, 0, &facts);
        assert_eq!(menu.cursor, 0);
        menu.input(pad::DOWN, 0, &facts);
        menu.input(pad::LEFT, 0, &facts);
        assert!(menu.second_page);
        assert_eq!(menu.cursor, 1);
        assert_eq!(rows(menu.second_page)[1], Row::Command);
    }

    #[test]
    fn attack_passes_through_and_magic_opens() {
        let facts = facts();
        let mut menu = Menu::default();
        let out = menu.input(pad::confirm_button(), 0, &facts);
        assert_eq!(out.taken & pad::confirm_button(), 0);
        assert_eq!(out.decision, None);
        menu.input(pad::DOWN, 0, &facts);
        let out = menu.input(pad::confirm_button(), 0, &facts);
        assert_eq!(menu.sub, Some(Sub::Magic));
        assert_eq!(out.sounds, [Sound::Open]);
        menu.input(pad::DOWN, 0, &facts);
        let out = menu.input(pad::confirm_button(), 0, &facts);
        assert_eq!(out.decision, Some(Decision::Cast(1)));
        menu.executed(false);
        assert_eq!(
            (menu.sub, menu.cursor, menu.sub_cursor(Sub::Magic)),
            (None, 0, 0)
        );
    }

    #[test]
    fn cancel_backs_out_and_resets_the_top_cursor() {
        let facts = facts();
        let mut menu = Menu {
            cursor: 1,
            ..Menu::default()
        };
        menu.input(pad::RIGHT, 0, &facts);
        assert_eq!(menu.sub, Some(Sub::Magic));
        let out = menu.input(pad::cancel_button(), 0, &facts);
        assert_eq!((menu.sub, menu.cursor), (None, 0));
        assert_eq!(out.sounds, [Sound::Back]);
        assert_ne!(out.taken & pad::cancel_button(), 0);
    }

    #[test]
    fn refused_spells_beep_and_charging_magic_still_opens() {
        let mut facts = facts();
        facts.spells = [Status::Refused; 6];
        assert_eq!(facts.magic(), Status::Exhausted);
        let mut menu = Menu {
            cursor: 1,
            ..Menu::default()
        };
        menu.input(pad::confirm_button(), 0, &facts);
        assert_eq!(menu.sub, Some(Sub::Magic));
        let out = menu.input(pad::confirm_button(), 0, &facts);
        assert_eq!(out.decision, None);
        assert_eq!(out.sounds, [Sound::Refused]);
    }

    #[test]
    fn shortcuts_cast_on_face_buttons_while_l1_is_held() {
        let facts = facts();
        let mut menu = Menu {
            cursor: 2,
            ..Menu::default()
        };
        let out = menu.input(pad::TRIANGLE, pad::L1, &facts);
        assert!(menu.shortcuts);
        assert_eq!(out.decision, Some(Decision::Cast(1)));
        assert!(out.shortcut);
        menu.input(0, 0, &facts);
        assert!(!menu.shortcuts);
        assert_eq!(menu.cursor, 0);
    }

    #[test]
    fn an_offered_reaction_takes_triangle_before_the_shortcuts() {
        let mut facts = facts();
        let out = Menu::default().input(pad::TRIANGLE, pad::L1, &facts);
        assert_eq!(out.decision, Some(Decision::Cast(1)));
        facts.reaction = Some(Reaction {
            label: "repeat".to_owned(),
            status: Status::Usable,
        });
        let mut menu = Menu::default();
        let out = menu.input(0, 0, &facts);
        assert_eq!(out.taken, pad::TRIANGLE);
        let out = menu.input(pad::TRIANGLE, pad::L1, &facts);
        assert_eq!(out.decision, Some(Decision::Reaction));
        assert!(!menu.shortcuts);
    }

    #[test]
    fn a_used_reaction_holds_its_label_while_it_fades() {
        let mut prompt = ReactionPrompt::default();
        prompt.update(None, false);
        assert_eq!(
            (prompt.show, prompt.clock, prompt.drawn()),
            (ReactionShow::Out, 0, true)
        );
        prompt.update(None, false);
        assert!(!prompt.drawn());
        prompt.update(Some("repeat"), false);
        assert_eq!((prompt.show, prompt.clock), (ReactionShow::In, 0));
        prompt.update(Some("repeat"), true);
        assert_eq!((prompt.clock, prompt.flash), (1, Some(0)));
        prompt.update(None, false);
        assert_eq!(prompt.show, ReactionShow::OutUsed);
        assert_eq!((prompt.clock, prompt.label.as_deref()), (0, Some("repeat")));
        prompt.update(Some("repeat"), false);
        prompt.update(None, false);
        assert_eq!(
            (prompt.show, prompt.label.as_deref()),
            (ReactionShow::Out, None)
        );
    }

    #[test]
    fn cure_opens_the_party_list_and_casts_on_the_chosen_member() {
        let facts = Facts {
            party: 4,
            ..facts()
        };
        let mut menu = Menu {
            cursor: 1,
            sub: Some(Sub::Magic),
            sub_cursors: [PARTY_SPELL, 0],
            ..Menu::default()
        };
        let out = menu.input(pad::confirm_button(), 0, &facts);
        assert!(menu.party);
        assert_eq!((out.decision, out.sounds), (None, vec![Sound::Open]));
        menu.input(pad::UP, 0, &facts);
        assert_eq!(menu.party_cursor, 3);
        let out = menu.input(pad::confirm_button(), 0, &facts);
        assert_eq!(out.decision, Some(Decision::CastOn(PARTY_SPELL, 3)));
        menu.executed(false);
        assert_eq!((menu.party, menu.party_cursor, menu.sub), (false, 0, None));
    }

    #[test]
    fn cancel_in_the_party_list_goes_back_to_the_magic_list() {
        let facts = Facts {
            party: 2,
            ..facts()
        };
        let mut menu = Menu {
            cursor: 1,
            sub: Some(Sub::Magic),
            sub_cursors: [PARTY_SPELL, 0],
            party: true,
            party_cursor: 1,
            ..Menu::default()
        };
        let out = menu.input(pad::cancel_button(), 0, &facts);
        assert_eq!(out.sounds, [Sound::Back]);
        assert_eq!(
            (menu.party, menu.party_cursor, menu.sub, menu.cursor),
            (false, 1, Some(Sub::Magic), 1)
        );
        assert_eq!(menu.sub_cursor(Sub::Magic), PARTY_SPELL);
    }

    #[test]
    fn shortcuts_cast_the_chosen_spells_and_empty_slots_do_nothing() {
        let mut facts = facts();
        facts.shortcuts.slots = [Some(5), None, Some(0), Some(0)];
        let mut menu = Menu::default();
        let out = menu.input(pad::CIRCLE, pad::L1, &facts);
        assert_eq!(out.decision, Some(Decision::Cast(5)));
        let out = menu.input(pad::TRIANGLE, pad::L1, &facts);
        assert_eq!(out.decision, None);
        assert!(out.sounds.is_empty());
        assert_ne!(out.taken & pad::TRIANGLE, 0);
    }

    #[test]
    fn unknown_link_list_shows_unknown() {
        let facts = Facts::default();
        assert_eq!(facts.link(), Status::Unknown);
        assert_eq!(facts.limit_status(), Status::Unknown);
    }
}
