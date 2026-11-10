use super::*;
use lycoris_engine::world::game_mode::CampPage;

fn host(input_context: InputContext) -> HostFacts {
    HostFacts {
        input_context,
        ..HostFacts::default()
    }
}

#[test]
fn the_first_matching_rule_wins() {
    let field = TouchFacts::default();
    let dialogue = TouchFacts {
        message: MessageTouch::Open,
        ..TouchFacts::default()
    };
    let choice = TouchFacts {
        message: MessageTouch::Choice {
            cancel_allowed: true,
        },
        ..TouchFacts::default()
    };
    let battle = |tactics, results| TouchFacts {
        // Battle text never makes a battle Dialogue.
        message: MessageTouch::Open,
        battle: Some(BattleTouch {
            tactics,
            results,
            ..BattleTouch::default()
        }),
        ..TouchFacts::default()
    };
    let camp = |kind, page| TouchFacts {
        message: MessageTouch::Open,
        camp: Some(CampTouch {
            kind,
            page,
            floors: false,
        }),
        ..TouchFacts::default()
    };
    let overworld = host(InputContext::Overworld);
    let events = host(InputContext::DialogueEvents);
    let rows = [
        (
            field,
            HostFacts {
                host_menu: true,
                movie: true,
                ..overworld
            },
            TouchContext::Menus,
        ),
        (
            TouchFacts {
                movie_skippable: Some(true),
                ..battle(TacticsTouch::Closed, false)
            },
            HostFacts {
                movie: true,
                ..events
            },
            TouchContext::Movie { skippable: true },
        ),
        (
            battle(TacticsTouch::Quick, false),
            events,
            TouchContext::BattleQuick,
        ),
        (
            battle(TacticsTouch::Paused, false),
            events,
            TouchContext::BattleMenu,
        ),
        (
            battle(TacticsTouch::Closed, true),
            events,
            TouchContext::Results,
        ),
        (
            battle(TacticsTouch::Closed, false),
            events,
            TouchContext::Battle,
        ),
        (
            TouchFacts {
                battle: Some(BattleTouch {
                    stage: BattleStage::Camp,
                    ..BattleTouch::default()
                }),
                ..camp(3, CampPage::Items)
            },
            events,
            TouchContext::Camp,
        ),
        (camp(3, CampPage::Top), events, TouchContext::Camp),
        (camp(4, CampPage::Map), events, TouchContext::MapCamp),
        (choice, overworld, TouchContext::Choice { cancel: true }),
        (dialogue, overworld, TouchContext::Dialogue),
        (field, host(InputContext::Menus), TouchContext::Menus),
        (field, host(InputContext::FreeCursor), TouchContext::MapCamp),
        (field, overworld, TouchContext::Field),
        (field, events, TouchContext::Cutscene),
    ];
    for (index, (facts, host, expected)) in rows.into_iter().enumerate() {
        assert_eq!(context(&facts, host), expected, "row {index}");
    }
}
