//! Mod feature `kh2-combo`: the battle command menu, the L1 shortcut panel
//! and the Right Stick camera turn while Jack holds a Keyblade.
use super::{EventAssets, World};
use crate::{
    actors::ActorId,
    combat::{
        kh2_limit::LimitStatus,
        kh2_magic::SPELLS,
        kh2_menu::{Decision, Facts, LimitState, Menu, MenuFrame, Reaction, Sound, Status},
        runtime::BattlePhase,
        tactics_presentation::TacticsMode,
    },
    interpreter::Interpreter,
    pad::{self, Ps2PadState},
    rng::EngineRandom,
};
use std::io;

/// Flags of the learned orders and links, and the order list.
const ORDER_FLAGS: u32 = 0x3b6;
const ORDERS: u32 = 50;
const ORDER_LIST_FLAG: u32 = 0x13f;
/// The two item restriction flags.
const ITEM_RESTRICTION_FLAGS: u32 = 0x1b9;
const LINK_FLAGS: u32 = 0x6a3;
const LINKS: u8 = 10;
/// The tactics window's text member with the link names.
const LINK_NAMES: u16 = 6;

/// Buttons the battle's own pad control no longer reads: the D-pad and L1
/// belong to the menu, L2 and R2 only turn the camera, and Triangle is a shortcut
/// while L1 is held and the reaction button while a reaction is offered.
pub(crate) fn radiata_buttons(raw: Ps2PadState, reaction: bool) -> u16 {
    let mut owned = pad::UP | pad::DOWN | pad::LEFT | pad::RIGHT | pad::L1 | pad::L2 | pad::R2;
    if raw.held & pad::L1 != 0 || reaction {
        owned |= pad::TRIANGLE;
    }
    owned
}

/// `input` with the camera turn read from the Right Stick, or from L2 and
/// R2 while the stick is at rest.
pub(crate) fn camera_pad(raw: Ps2PadState, mut input: Ps2PadState) -> Ps2PadState {
    let turn = match raw.native_right_stick_position()[0] {
        x if x > 0.0 => pad::R2,
        x if x < 0.0 => pad::L2,
        _ => raw.held & (pad::L2 | pad::R2),
    };
    input.held = (input.held & !(pad::L2 | pad::R2)) | turn;
    input
}

impl World {
    /// The Limit row's state: `?` until Trinity Limit is owned, greyed while
    /// it is owned but not switched on or cannot run; while one runs its
    /// finish takes the row.
    pub(crate) fn kh2_limit_state(&self, id: ActorId) -> LimitState {
        if self.kh2_limit_prompt(id).is_some() {
            return LimitState::Usable;
        }
        // `?` until Trinity Limit is owned (C10's grant), switched on or not.
        if !self
            .kh2_owned()
            .has(crate::combat::kh2_abilities::Ability::TrinityLimit)
        {
            return LimitState::Unknown;
        }
        match self.kh2_limit_status(id) {
            None => LimitState::Unknown,
            Some(LimitStatus::Usable) => LimitState::Usable,
            Some(LimitStatus::Unknown | LimitStatus::Greyed) => LimitState::Greyed,
        }
    }

    /// The Limit row's label while a running limit offers its finish.
    fn kh2_limit_label(&self, id: ActorId) -> Option<String> {
        self.kh2_limit_prompt(id)
            .map(|_| "limit_finish_name".to_owned())
    }

    /// The Limit row was chosen: the running limit's finish, else a new
    /// limit. Answers whether it went ahead.
    fn kh2_limit_row_decide(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        random: &mut EngineRandom,
    ) -> io::Result<bool> {
        match self.kh2_limit_prompt(id) {
            Some(prompt) => self.kh2_limit_press(assets, id, prompt.finish, random),
            None => self.kh2_limit_start(assets, id, random),
        }
    }

    /// The reaction command on offer: the running limit's repeat, while a
    /// command could start now.
    pub(crate) fn kh2_reaction(&self, id: ActorId) -> Option<Reaction> {
        self.kh2_limit_prompt(id)?.repeat?;
        Some(Reaction {
            label: "limit_repeat_name".to_owned(),
            status: Status::Usable,
        })
    }

    /// The reaction command was pressed; answers whether it went ahead.
    fn kh2_reaction_start(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        random: &mut EngineRandom,
    ) -> io::Result<bool> {
        match self.kh2_limit_prompt(id).and_then(|prompt| prompt.repeat) {
            Some(repeat) => self.kh2_limit_press(assets, id, repeat, random),
            None => Ok(false),
        }
    }

    /// The item list or order window chosen from the menu: an item used or
    /// an order given returns the menu to its first row as any command does;
    /// closing it unused, or its not opening, leaves the menu as it is.
    fn kh2_menu_items_wait(&self, menu: &mut Menu) {
        let Some((used, opened)) = menu.items_wait else {
            return;
        };
        let Some(manager) = self.battle.presentation.tactics.as_ref() else {
            menu.items_wait = None;
            return;
        };
        if manager.played() != used {
            menu.items_wait = None;
            menu.executed(false);
        } else if manager.mode != TacticsMode::Normal {
            menu.items_wait = Some((used, true));
        } else if opened || !manager.item_requested() {
            menu.items_wait = None;
        }
    }

    /// A link chosen from the menu: once it runs (or the running one has
    /// broken) the menu returns to its first row; a pick the window refused
    /// leaves the menu as it is.
    fn kh2_menu_link_wait(&self, id: ActorId, menu: &mut Menu) {
        let Some(target) = menu.link_wait else {
            return;
        };
        let active = self
            .battle
            .formations
            .manager(id)
            .map_or(0, |manager| manager.id);
        if active == i32::from(target) {
            menu.link_wait = None;
            menu.executed(false);
        } else if self
            .battle
            .presentation
            .tactics
            .as_ref()
            .is_none_or(|manager| !manager.formation_chosen())
        {
            menu.link_wait = None;
        }
    }

    fn kh2_menu_facts(&self, id: ActorId, interpreter: &Interpreter) -> io::Result<Facts> {
        let flags = &interpreter.flags;
        let mp = self.kh2_mp();
        let magic = self.kh2_magic_data();
        // Each spell casts at the tier Jack owns; one not learned is not
        // listed.
        let spell_tiers = self.kh2_owned().spells;
        let spells = std::array::from_fn(|spell| {
            let (Some(mp), Some(magic)) = (mp, magic) else {
                return Status::Refused;
            };
            if spell_tiers[spell] == 0 {
                Status::Unknown
            } else if mp.charging() || magic.cast_motion(spell as u8, false, false).is_none() {
                Status::Refused
            } else if mp.mp < i32::from(magic.spells[spell].cost) {
                Status::Short
            } else {
                Status::Usable
            }
        });
        let character = self.battle.character(id);
        // The battle window's lists open only while it may pause; the item
        // list also not while items are restricted.
        let hero = self
            .battle
            .characters
            .iter()
            .find(|c| c.controlled_hero && c.live());
        let formation = hero
            .and_then(|c| self.battle.formations.manager(c.actor))
            .map_or(0, |manager| manager.id);
        let can_pause = self.battle_tactics_can_pause(hero, formation);
        let item_restriction =
            flags.get(ITEM_RESTRICTION_FLAGS) || flags.get(ITEM_RESTRICTION_FLAGS + 1);
        let items = if can_pause && !item_restriction {
            Status::Usable
        } else {
            Status::Refused
        };
        let command = if !(0..ORDERS).any(|order| flags.get(ORDER_FLAGS + order)) {
            Status::Unknown
        } else if can_pause && flags.get(ORDER_LIST_FLAG) && character.is_some_and(|c| c.leader) {
            Status::Usable
        } else {
            Status::Refused
        };
        let restricted = (u8::from(flags.get(0x1bb)) | (u8::from(flags.get(0x1bc)) << 1)) == 3
            || self.battle.presentation.analysis_result != -1;
        let active = self
            .battle
            .formations
            .manager(id)
            .map_or(0, |manager| manager.id);
        let mut links = Vec::new();
        for number in 1..=LINKS {
            if !flags.get(LINK_FLAGS + u32::from(number)) {
                continue;
            }
            let taken = if i32::from(number) == active {
                0
            } else {
                i32::from(number)
            };
            let status = if !restricted && self.battle_can_formation(taken, id)? {
                Status::Usable
            } else {
                Status::Refused
            };
            links.push((number, status));
        }
        let can_flee = character.is_some_and(|c| {
            self.battle
                .runtime
                .as_ref()
                .and_then(|runtime| runtime.finish())
                .is_some_and(|finish| {
                    finish
                        .escape_enabled()
                        .get(usize::from(c.team))
                        .copied()
                        .unwrap_or(false)
                })
        });
        Ok(Facts {
            spells,
            spell_tiers,
            items,
            command,
            links,
            party: self.kh2_party(id).len(),
            limit: self.kh2_limit_state(id),
            limit_label: self.kh2_limit_label(id),
            link_active: u8::try_from(active).ok().filter(|&number| number != 0),
            reaction: self.kh2_reaction(id),
            can_flee,
            shortcuts: self.kh2_shortcuts(),
        })
    }

    fn kh2_menu_sound(&mut self, sound: Sound) {
        self.battle_control_sound(match sound {
            Sound::Cursor => 0,
            Sound::Back => 2,
            Sound::Refused => 3,
            Sound::Open | Sound::Page => 15,
        });
    }

    fn kh2_menu_put(&mut self, id: ActorId, menu: Menu) {
        if let Some(plugin) = self.battle.plugins.get_mut(&id) {
            plugin.kh2_menu = Some(Box::new(menu));
        }
    }

    /// One Run of the menu for `id` on the raw pad `raw`. Answers the pad
    /// with the presses the menu took removed, for the attack, jump and
    /// guard.
    pub(crate) fn kh2_menu_run(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        raw: Ps2PadState,
        interpreter: &mut Interpreter,
    ) -> io::Result<Ps2PadState> {
        let facts = self.kh2_menu_facts(id, interpreter)?;
        let mut menu = self
            .battle
            .plugins
            .get_mut(&id)
            .and_then(|plugin| plugin.kh2_menu.take())
            .map(|menu| *menu)
            .unwrap_or_default();
        menu.tick(&facts);
        self.kh2_menu_items_wait(&mut menu);
        self.kh2_menu_link_wait(id, &mut menu);
        let (pressed, held) = if raw.connected {
            (raw.pressed, raw.held)
        } else {
            (0, 0)
        };
        let outcome = menu.input(pressed, held, &facts);
        self.kh2_menu_put(id, menu.clone());
        for sound in &outcome.sounds {
            self.kh2_menu_sound(*sound);
        }
        let went = match outcome.decision {
            None => false,
            Some(Decision::Cast(spell)) => {
                let tier = self.kh2_owned().spell_tier(spell);
                usize::from(spell) < SPELLS
                    && tier > 0
                    && self.kh2_cast(assets, id, spell, tier, None, &mut interpreter.random)?
            }
            Some(Decision::CastOn(spell, member)) => {
                let centre = self.kh2_party(id).get(usize::from(member)).copied();
                let tier = self.kh2_owned().spell_tier(spell);
                usize::from(spell) < SPELLS
                    && tier > 0
                    && centre.is_some()
                    && self.kh2_cast(assets, id, spell, tier, centre, &mut interpreter.random)?
            }
            Some(Decision::Items) => {
                if let Some(manager) = self.battle.presentation.tactics.as_mut() {
                    manager.request_items();
                    menu.items_wait = Some((manager.played(), false));
                }
                false
            }
            Some(Decision::Command) => {
                self.battle_tactics_command(assets, true, 0, 0.0)?;
                if let Some(manager) = self.battle.presentation.tactics.as_ref() {
                    menu.items_wait = Some((manager.played(), false));
                }
                false
            }
            Some(Decision::Link(number)) => {
                let active = self
                    .battle
                    .formations
                    .manager(id)
                    .map_or(0, |manager| manager.id);
                if let Some(manager) = self.battle.presentation.tactics.as_mut() {
                    manager.choose_formation(i32::from(number));
                    menu.link_wait = Some(if active == i32::from(number) {
                        0
                    } else {
                        number
                    });
                }
                false
            }
            Some(Decision::Limit) => {
                self.kh2_limit_row_decide(assets, id, &mut interpreter.random)?
            }
            Some(Decision::Reaction) => {
                self.kh2_reaction_start(assets, id, &mut interpreter.random)?
            }
        };
        let reacted = went && outcome.decision == Some(Decision::Reaction);
        if went && !reacted {
            menu.executed(outcome.shortcut);
        }
        menu.reaction.update(
            facts
                .reaction
                .as_ref()
                .map(|reaction| reaction.label.as_str()),
            reacted,
        );
        self.kh2_menu_put(id, menu);
        let mut out = raw;
        out.pressed &= !outcome.taken;
        Ok(out)
    }

    /// The menu to draw, while Jack fights with a Keyblade in the battle
    /// proper and no paused window covers it.
    pub(crate) fn kh2_menu_frame(&self) -> Option<MenuFrame> {
        if self
            .battle
            .runtime
            .as_ref()
            .is_none_or(|runtime| runtime.phase() != BattlePhase::BattleLoop)
        {
            return None;
        }
        if self
            .battle
            .presentation
            .tactics
            .as_ref()
            .is_some_and(|manager| {
                matches!(manager.mode, TacticsMode::Items | TacticsMode::Tactics)
            })
        {
            return None;
        }
        let (&id, plugin) = self
            .battle
            .plugins
            .iter()
            .find(|(id, plugin)| plugin.kh2_menu.is_some() && self.kh2_combo_owner(**id))?;
        let party_names = self
            .kh2_party(id)
            .into_iter()
            .map(|member| {
                let number = self
                    .battle
                    .character(member)
                    .map(|character| character.order.character);
                number
                    .and_then(|number| {
                        self.session_seed
                            .as_ref()
                            .and_then(|seed| seed.state.people.get(number))
                    })
                    .map(|person| person.proper_name_words())
                    .unwrap_or_default()
            })
            .collect();
        Some(MenuFrame {
            menu: (**plugin.kh2_menu.as_ref()?).clone(),
            link_names: self
                .battle
                .presentation
                .tactics
                .as_ref()
                .and_then(|manager| manager.text(LINK_NAMES)),
            party_names,
        })
    }
}
