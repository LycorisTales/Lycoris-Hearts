//! What the game is doing, for the touch controls: the facts the
//! simulation worker publishes after each Run, and the one pure function that
//! turns them into the layout shown.
//!
//! The facts are reads of `World` only; nothing here feeds a Run.
use lycoris_engine::pad::InputContext;

/// The message windows, as far as touch cares.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MessageTouch {
    #[default]
    Closed,
    /// A message window is open and nothing takes a choice.
    Open,
    /// A balloon choice or a message box takes input.
    Choice { cancel_allowed: bool },
}

/// Where a battle is (`BattlePhase`), folded to what the layout needs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BattleStage {
    /// `BattleLoop`: the hero is under control.
    #[default]
    Loop,
    /// The battle camp menu (`CampStart..CampEnd`).
    Camp,
    /// Entry, a Volty Blast, the ending: nothing takes a press.
    Busy,
}

/// The tactics window (`TacticsWindowManager`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TacticsTouch {
    #[default]
    Closed,
    /// The timed Link shortcut menu (`TacticsMode::Formation`).
    Quick,
    /// The paused Orders or Items window.
    Paused,
}

/// The controlled hero's Volty gauge and whether Volty Blast is learned.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VoltyTouch {
    /// `VoltyGauge::percent`, 0..=1.
    pub percent: f32,
    pub blast_learned: bool,
}

/// A battle's gates, each as the engine computes it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BattleTouch {
    pub stage: BattleStage,
    pub tactics: TacticsTouch,
    /// The results window is up.
    pub results: bool,
    /// It takes a press.
    pub results_accepting: bool,
    /// The pad plugin's `disable_mask` (`combat::control::disable`).
    pub disable_mask: u32,
    /// The L1 pause window could open now.
    pub can_pause: bool,
    /// L1 opens Orders (Jack leads, orders unlocked), else Items.
    pub order_list: bool,
    /// The paused window is choosing an Orders recipient and items are not
    /// restricted, so L1 switches it to the Items list (`TacticsPresentation`
    /// sub-mode `Recipient`; from Items, Back returns to Orders).
    pub items_switch: bool,
    pub item_restriction: u8,
    /// A learned formation, formations not restricted, no analysis.
    pub formations_available: bool,
    pub volty: Option<VoltyTouch>,
    /// The orbit camera's yaw and its velocity per frame, radians; R2 turns
    /// it positive.
    pub camera: [f32; 2],
}

/// The camp menu (`CampMenu`, Some only while active).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CampTouch {
    pub kind: u8,
    pub page: lycoris_engine::world::game_mode::CampPage,
    /// The camp map shows the region with floors (region 2), where the
    /// D-pad's Up and Down step them (`run_map_camp`).
    pub floors: bool,
}

/// Everything the touch layout reads from a Run.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TouchFacts {
    pub message: MessageTouch,
    pub battle: Option<BattleTouch>,
    pub camp: Option<CampTouch>,
    /// Some while a movie plays: whether it may be skipped.
    pub movie_skippable: Option<bool>,
    /// Event flags 891 / 892.
    pub talk_disabled: bool,
    pub kick_disabled: bool,
    /// With a Keyblade, Square takes Kick and Cross becomes Jump.
    pub square_kick: bool,
    /// The buttons a script prompt accepts (`PadState::decide_bits`).
    pub decide_bits: u16,
}

/// What the host itself knows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct HostFacts {
    /// One of the app's own menus (title load, field save) is open.
    pub host_menu: bool,
    /// A movie owns the picture.
    pub movie: bool,
    pub input_context: InputContext,
}

/// The layouts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TouchContext {
    Field,
    Dialogue,
    Choice { cancel: bool },
    Cutscene,
    Movie { skippable: bool },
    Battle,
    BattleQuick,
    BattleMenu,
    Results,
    Camp,
    MapCamp,
    Menus,
}

impl TouchContext {
    /// Contexts that take over at once, without the debounce.
    pub(crate) fn immediate(self) -> bool {
        matches!(
            self,
            Self::Battle
                | Self::BattleQuick
                | Self::BattleMenu
                | Self::Results
                | Self::Movie { .. }
        )
    }
}

/// The first rule that matches wins.
pub(crate) fn context(facts: &TouchFacts, host: HostFacts) -> TouchContext {
    use lycoris_engine::world::game_mode::CampPage;
    if host.host_menu {
        return TouchContext::Menus;
    }
    if host.movie {
        return TouchContext::Movie {
            skippable: facts.movie_skippable.unwrap_or(false),
        };
    }
    if let Some(battle) = &facts.battle
        && battle.stage != BattleStage::Camp
    {
        return match battle.tactics {
            TacticsTouch::Quick => TouchContext::BattleQuick,
            TacticsTouch::Paused => TouchContext::BattleMenu,
            TacticsTouch::Closed if battle.results => TouchContext::Results,
            TacticsTouch::Closed => TouchContext::Battle,
        };
    }
    if let Some(camp) = &facts.camp {
        return if camp.kind == 4 || camp.page == CampPage::Map {
            TouchContext::MapCamp
        } else {
            TouchContext::Camp
        };
    }
    match facts.message {
        MessageTouch::Choice { cancel_allowed } => {
            return TouchContext::Choice {
                cancel: cancel_allowed,
            };
        }
        MessageTouch::Open => return TouchContext::Dialogue,
        MessageTouch::Closed => {}
    }
    match host.input_context {
        InputContext::Menus | InputContext::DebugEntry => TouchContext::Menus,
        InputContext::FreeCursor => TouchContext::MapCamp,
        InputContext::Overworld => TouchContext::Field,
        InputContext::DialogueEvents => TouchContext::Cutscene,
    }
}

/// The facts of `world` at a Run boundary: reads only. Event flags are the
/// seed's copy, synced in every Run's publication phase.
pub(crate) fn facts(world: &lycoris_engine::world::World) -> TouchFacts {
    use lycoris_engine::message::{BalloonKind, WindowProcessState};
    use lycoris_engine::world::pad::{BUTTON_CONFIG_FLAG_A, BUTTON_CONFIG_FLAG_B};
    let flag = |index| {
        world
            .session_seed
            .as_ref()
            .is_some_and(|seed| seed.state.flags.get(index))
    };
    let talk = &world.talk.snapshot;
    let message = if let Some(balloon) = &talk.balloon.live {
        MessageTouch::Choice {
            cancel_allowed: balloon.kind == BalloonKind::Balloon && balloon.cancel_allowed,
        }
    } else if world
        .messages
        .windows
        .input_window()
        .is_some_and(|window| matches!(window.state, WindowProcessState::MessageBox(_)))
    {
        MessageTouch::Choice {
            cancel_allowed: false,
        }
    } else if talk.window_open() {
        MessageTouch::Open
    } else {
        MessageTouch::Closed
    };
    let menu = &world.game_mode.menu;
    let movie = world.movie.state();
    TouchFacts {
        message,
        battle: battle(world, &flag),
        camp: menu.active.then_some(CampTouch {
            kind: menu.kind,
            page: menu.page,
            floors: menu.map.as_ref().is_some_and(|map| map.region == Some(2)),
        }),
        movie_skippable: movie.state_4c.then_some(movie.skippable),
        talk_disabled: flag(BUTTON_CONFIG_FLAG_A),
        kick_disabled: flag(BUTTON_CONFIG_FLAG_B),
        square_kick: world.field_kick_button() == lycoris_engine::pad::SQUARE,
        decide_bits: world.pad.decide_bits(),
    }
}

/// The battle gates, as `battle_tactics_facts` and the pad plugin compute
/// them (`world/battle_tactics.rs`, `world/battle_control.rs`).
fn battle(world: &lycoris_engine::world::World, flag: &dyn Fn(u32) -> bool) -> Option<BattleTouch> {
    use lycoris_engine::combat::{
        results_presentation::ResultsWindowManager,
        runtime::BattlePhase,
        tactics_presentation::{TacticsMode, TacticsSubMode},
    };
    let battle = &world.battle;
    if !battle.active() {
        return None;
    }
    let phase = battle.runtime.as_ref()?.phase();
    let presentation = &battle.presentation;
    let hero = battle
        .characters
        .iter()
        .find(|character| character.controlled_hero && character.live());
    let analysis = presentation.analysis_result != -1;
    let active_formation = hero
        .and_then(|character| battle.formations.manager(character.actor))
        .map_or(0, |manager| manager.id);
    let stage = match phase {
        BattlePhase::BattleLoop => BattleStage::Loop,
        BattlePhase::CampStart | BattlePhase::CampLoop | BattlePhase::CampEnd => BattleStage::Camp,
        _ => BattleStage::Busy,
    };
    let halting = matches!(
        phase,
        BattlePhase::CampStart
            | BattlePhase::CampLoop
            | BattlePhase::CampEnd
            | BattlePhase::VoltyBreakStart
            | BattlePhase::VoltyBreakLoop
            | BattlePhase::VoltyBreakEnd
    ) || battle.progression.formation_pause.is_some();
    let can_pause = active_formation == 0
        && !halting
        && !analysis
        && hero.is_some_and(|character| matches!(character.action.public_status(), 0..=2));
    let order_list = hero.is_some_and(|character| character.leader) && flag(0x13f);
    let item_restriction = u8::from(flag(0x1b9)) | u8::from(flag(0x1ba)) << 1;
    let formation_restriction = u8::from(flag(0x1bb)) | u8::from(flag(0x1bc)) << 1;
    let learned = (1..=10).any(|id| flag(0x6a3 + id));
    let items_switch = item_restriction == 0
        && presentation.tactics.as_ref().is_some_and(|manager| {
            manager.paused
                && manager.mode == TacticsMode::Tactics
                && matches!(manager.sub_mode, None | Some(TacticsSubMode::Recipient))
        });
    let tactics = match &presentation.tactics {
        Some(manager) if manager.paused => TacticsTouch::Paused,
        Some(manager) if manager.mode == TacticsMode::Formation => TacticsTouch::Quick,
        _ => TacticsTouch::Closed,
    };
    let results = presentation.results.as_ref();
    // The pad plugin (0x101) belongs to the controlled hero.
    let pad = battle
        .plugins
        .iter()
        .find(|(_, plugins)| plugins.ids[0] == 0x101)
        .and_then(|(actor, plugins)| plugins.pad.as_ref().map(|pad| (*actor, pad.disable_mask)));
    let volty = pad
        .and_then(|(actor, _)| battle.character(actor))
        .map(|character| {
            let weapon = battle
                .parameters
                .get(&character.actor)
                .and_then(|parameters| parameters.equipment[0].map(|_| parameters.weapon_class));
            VoltyTouch {
                percent: character.volty.percent(),
                // Jack learns it per weapon type; any other hero has it.
                blast_learned: character.order.character != 1
                    || weapon.is_some_and(|weapon| {
                        (1..=4).contains(&weapon) && flag(0x20a + u32::from(weapon))
                    }),
            }
        });
    Some(BattleTouch {
        stage,
        tactics,
        results: results.is_some_and(|results| results.shown),
        results_accepting: results.is_some_and(ResultsWindowManager::accepting_input),
        disable_mask: pad.map_or(0, |(_, mask)| mask),
        can_pause,
        order_list,
        items_switch,
        item_restriction,
        formations_available: learned && formation_restriction != 3 && !analysis,
        volty,
        camera: {
            let orbit = &world.camera_system.system.orbit;
            [orbit.yaw, orbit.velocity]
        },
    })
}

#[cfg(test)]
#[path = "../tests/unit/touch_context.rs"]
mod tests;
