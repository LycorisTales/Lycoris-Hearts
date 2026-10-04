use crate::combat::script::*;
use crate::combat::setup::{BattleOrder, OrderFlags};
use crate::commands::DecodedCommand;
use std::io;

fn command(argument: u8, operands: &[u32]) -> DecodedCommand {
    DecodedCommand {
        offset: 0x14c,
        header: 0x8000_00d0 | (u32::from(argument) << 16) | ((operands.len() as u32) << 8),
        opcode: 0xd0,
        argument,
        operand_count: operands.len() as u8,
        keep_going: true,
        operands: operands.to_vec(),
    }
}

#[test]
fn authored_usa_item_events_decode_shot_plugins_and_targets() -> io::Result<()> {
    // USA 1207#7.20 == 3426/9. Motion 15's paired EVD slot 31 starts
    // action script 8; motion 65's slot 131 starts action script 9.
    // Script 8 at 0x14c and script 9 at 0xcc are actual authored D0 records.
    let self_item = command(9, &[0x26ea, 0x26e2, 0x02ff_ffff, 0xff00_02ff]);
    assert_eq!(self_item.header, 0x8009_04d0);
    let a = D0Command::decode(&self_item, (1, 0))?;
    assert_eq!(a.subject, CharacterReference::from_word(0x26ea));
    assert_eq!(a.creator, CharacterReference::from_defaults((1, 0)));
    assert_eq!(a.target, Some(CharacterReference::from_word(0x26e2)));
    assert_eq!(
        a.plugins,
        [None, None, None, Some(0x402), None, Some(0x602)]
    );
    assert_eq!(a.attack_parameter, Some(AttackParameterChange::Absolute(0)));
    assert_eq!(a.attachment, -2);
    assert_eq!(a.flags, None);
    assert_eq!(a.words_consumed, 4);

    let thrown = command(1, &[0x26ea, 0x02ff_ffff, 0xff00_02ff]);
    assert_eq!(thrown.header, 0x8001_03d0);
    let b = D0Command::decode(&thrown, (1, 0))?;
    assert_eq!(b.plugins, a.plugins);
    assert_eq!(b.creator, a.creator);
    assert_eq!(b.target, None);
    assert_eq!(b.words_consumed, 3);
    Ok(())
}

#[test]
fn all_header_selectors_and_payload_sentinels_have_independent_meanings() -> io::Result<()> {
    let record = command(
        0xff,
        &[
            0xa512_0017,
            0x9913_0018,
            0x7f14_0019,
            0x0403_0201,
            0xfeff_0605,
            0x8765_4321,
            0xdead_beef,
        ],
    );
    let decoded = D0Command::decode(&record, (999, 300))?;
    assert_eq!(
        decoded.subject,
        CharacterReference {
            character: 23,
            instance: 18
        }
    );
    assert_eq!(
        decoded.creator,
        CharacterReference {
            character: 24,
            instance: 19
        }
    );
    assert_eq!(
        decoded.target,
        Some(CharacterReference {
            character: 25,
            instance: 20
        })
    );
    assert_eq!(
        decoded.plugins,
        [
            Some(0x101),
            Some(0x202),
            Some(0x303),
            Some(0x404),
            Some(0x505),
            Some(0x606)
        ]
    );
    assert_eq!(decoded.attack_parameter, None);
    assert_eq!(decoded.attachment, 254);
    assert_eq!(decoded.flags, Some(OrderFlags(0x8765_4321)));
    assert_eq!(decoded.words_consumed, 6); // high flags and trailing word ignored
    assert_eq!(AttackParameterChange::Relative(5).resolve(250), 255);
    assert_eq!(AttackParameterChange::Relative(6).resolve(250), 0);
    assert_eq!(AttackParameterChange::Relative(6).resolve(-1), 6);
    assert_eq!(AttackParameterChange::Absolute(6).resolve(250), 6);
    assert_eq!(
        D0Command::decode(&command(0, &[0]), (1, 0))
            .unwrap_err()
            .kind(),
        io::ErrorKind::UnexpectedEof
    );
    Ok(())
}

#[test]
fn copied_item_target_filter_uses_creator_identity_and_excludes_neutral_team() {
    let same = Some(ItemShotTarget {
        is_creator: false,
        team: 5,
    });
    let other = Some(ItemShotTarget {
        is_creator: false,
        team: 6,
    });
    let creator = Some(ItemShotTarget {
        is_creator: true,
        team: 5,
    });
    assert_eq!(item_shot_target_filter(3, 5, None), 3);
    assert_eq!(item_shot_target_filter(4, 5, None), 4);
    assert_eq!(item_shot_target_filter(3, 5, same), 4);
    assert_eq!(item_shot_target_filter(4, 5, other), 3);
    assert_eq!(
        item_shot_target_filter(
            3,
            0xf,
            Some(ItemShotTarget {
                is_creator: false,
                team: 0xf
            })
        ),
        3
    );
    assert_eq!(item_shot_target_filter(1, 5, creator), 1);
    assert_eq!(item_shot_target_filter(4, 5, creator), 0);
    assert_eq!(item_shot_target_filter(2, 5, creator), 0);
    assert_eq!(item_shot_target_filter(2, 5, same), 2);
}

#[derive(Default)]
struct Owner {
    absent_manager: bool,
    missing_field: Option<u32>,
    creator_without_battle: bool,
    existing: bool,
    creation_fails: bool,
    locked: bool,
    failure: Option<(u16, u32)>,
    item: u32,
    param: u16,
    effects: Vec<BattleScriptEffect<u32>>,
    order: Option<BattleOrder>,
    resolved: Vec<CharacterReference>,
}

impl D0Owner for Owner {
    type FieldCharacter = u32;
    type BattleCharacter = u32;

    fn manager_present(&self) -> bool {
        !self.absent_manager
    }
    fn resolve_character(
        &mut self,
        reference: CharacterReference,
    ) -> io::Result<CharacterReference> {
        self.resolved.push(reference);
        Ok(CharacterReference {
            character: match reference.character {
                0x26ea => 4099,
                0x26e1 => 1,
                0x26e2 => 12,
                other => other,
            },
            ..reference
        })
    }
    fn field_character(&mut self, id: CharacterReference) -> io::Result<Option<u32>> {
        Ok((self.missing_field != Some(id.character) && id.character != 0).then_some(id.character))
    }
    fn battle_character(&mut self, field: u32) -> io::Result<Option<u32>> {
        Ok(match field {
            4099 if !self.existing => None,
            1 if self.creator_without_battle => None,
            id => Some(id),
        })
    }
    fn modelling_type(&self, _: u32) -> io::Result<u8> {
        Ok(3)
    }
    fn team(&self, _: u32) -> io::Result<u8> {
        Ok(5)
    }
    fn create_character(&mut self, field: u32, order: BattleOrder) -> io::Result<Option<u32>> {
        self.order = Some(order);
        Ok((!self.creation_fails).then_some(field))
    }
    fn plugin_activation_locked(&self, _: u32) -> io::Result<bool> {
        Ok(self.locked)
    }
    fn parameter_plugin_id(&self, _: u32) -> io::Result<u16> {
        Ok(self.param)
    }
    fn attack_parameter_id(&self, character: u32) -> io::Result<i32> {
        Ok(if character == 1 { 250 } else { 70 })
    }
    fn using_item(&self, _: u32) -> io::Result<u32> {
        Ok(self.item)
    }
    fn using_item_target(&self, _: u32) -> io::Result<Option<u32>> {
        Ok(Some(1))
    }
    fn apply(&mut self, effect: BattleScriptEffect<u32>) -> io::Result<i32> {
        self.effects.push(effect);
        Ok(match effect {
            BattleScriptEffect::ActivatePlugin { plugin, mode, .. }
                if self.failure == Some((plugin, mode)) =>
            {
                -1
            }
            _ => 0,
        })
    }
}

fn item_command(argument: u8) -> DecodedCommand {
    command(
        argument,
        &[0x26ea, 0x26e2, 0x02ff_ffff, 0xff06_02ff, 0xff00_0092],
    )
}

#[test]
fn authored_usa_battle_intro_selects_pad_control_on_the_existing_leader() -> io::Result<()> {
    // USA ordinary battle flow disc187 slot1 SLZ block0 Kods slot0, at0x434,
    // after clearing flags0x213/0x214 and writing system parameter0xb=1.
    let record = command(1, &[0x26e1, 0xffff_ff01, 0xffff_ffff]);
    assert_eq!(record.header, 0x8001_03d0);
    let decoded = D0Command::decode(&record, (0, 0))?;
    assert_eq!(decoded.plugins, [Some(0x101), None, None, None, None, None]);
    assert_eq!(decoded.attack_parameter, None);
    let mut owner = Owner::default();
    assert_eq!(
        execute_d0(&record, (0, 0), &mut owner)?,
        D0Outcome::Complete {
            character: 1,
            created: false
        }
    );
    assert_eq!(
        owner.effects,
        vec![
            BattleScriptEffect::SetAttachment {
                character: 1,
                attachment: -2
            },
            BattleScriptEffect::ActivatePlugin {
                character: 1,
                plugin: 0x101,
                mode: 0
            },
            BattleScriptEffect::SetAttachPending { character: 1 },
            BattleScriptEffect::AttachAttackParameters { character: 1 },
        ]
    );
    assert!(owner.order.is_none());
    Ok(())
}

#[test]
fn new_item_shot_inherits_creator_team_apc_and_item_before_explicit_target() -> io::Result<()> {
    let mut owner = Owner {
        item: 55,
        param: 0x402,
        ..Owner::default()
    };
    assert_eq!(
        execute_d0(&item_command(0x1d), (1, 0), &mut owner)?,
        D0Outcome::Complete {
            character: 4099,
            created: true
        }
    );
    let order = owner.order.unwrap();
    assert_eq!((order.character, order.instance, order.stand), (0, 0, 0));
    assert_eq!(
        (order.placement_a, order.placement_b, order.placement_c),
        (-2, 0, 3)
    );
    assert_eq!(order.flags, OrderFlags(0xff00_0095)); // creator overwrites team only
    assert_eq!(
        owner.effects,
        vec![
            BattleScriptEffect::SetCreator {
                character: 4099,
                creator: Some(1)
            },
            BattleScriptEffect::ActivatePlugin {
                character: 4099,
                plugin: 0x402,
                mode: 0
            },
            BattleScriptEffect::SetAttachPending { character: 4099 },
            BattleScriptEffect::ActivatePlugin {
                character: 4099,
                plugin: 0x602,
                mode: 0
            },
            BattleScriptEffect::SetAttachPending { character: 4099 },
            BattleScriptEffect::AttachAttackParameters { character: 4099 },
            BattleScriptEffect::SetAttackParameterId {
                character: 4099,
                id: 0
            },
            BattleScriptEffect::ActivatePlugin {
                character: 4099,
                plugin: 0x402,
                mode: 2
            },
            BattleScriptEffect::SetItemAttackParameter {
                character: 4099,
                item: 55,
                target: Some(1)
            },
            BattleScriptEffect::SetTarget {
                character: 4099,
                target: 12
            },
        ]
    );
    assert_eq!(
        owner.resolved,
        vec![
            CharacterReference::from_word(0x26ea),
            CharacterReference::from_defaults((1, 0)),
            CharacterReference::from_word(0x26e2)
        ]
    );
    Ok(())
}

#[test]
fn existing_shell_changes_only_role_team_and_attachment_and_keeps_its_creator() -> io::Result<()> {
    let mut owner = Owner {
        existing: true,
        item: 55,
        param: 0x402,
        ..Owner::default()
    };
    execute_d0(&item_command(0x1d), (1, 0), &mut owner)?;
    assert!(owner.order.is_none());
    assert_eq!(
        &owner.effects[..3],
        &[
            BattleScriptEffect::ChangeLeader {
                character: 4099,
                leader: true
            },
            BattleScriptEffect::ChangeTeam {
                character: 4099,
                team: 2
            },
            BattleScriptEffect::SetAttachment {
                character: 4099,
                attachment: -2
            },
        ]
    );
    assert!(
        owner
            .effects
            .contains(&BattleScriptEffect::SetAttackParameterId {
                character: 4099,
                id: 76
            })
    );
    assert!(!owner.effects.iter().any(|effect| matches!(
        effect,
        BattleScriptEffect::SetCreator { .. } | BattleScriptEffect::SetItemAttackParameter { .. }
    )));
    assert_eq!(
        owner.effects.last(),
        Some(&BattleScriptEffect::SetTarget {
            character: 4099,
            target: 12
        })
    );
    Ok(())
}

#[test]
fn locked_activation_still_marks_attachment_and_copies_item_without_mode_change() -> io::Result<()>
{
    let mut owner = Owner {
        locked: true,
        item: 55,
        param: 0x402,
        ..Owner::default()
    };
    execute_d0(&item_command(0x1d), (1, 0), &mut owner)?;
    assert!(
        !owner
            .effects
            .iter()
            .any(|effect| matches!(effect, BattleScriptEffect::ActivatePlugin { .. }))
    );
    assert_eq!(
        owner
            .effects
            .iter()
            .filter(|effect| matches!(effect, BattleScriptEffect::SetAttachPending { .. }))
            .count(),
        2
    );
    assert!(
        owner
            .effects
            .contains(&BattleScriptEffect::SetItemAttackParameter {
                character: 4099,
                item: 55,
                target: Some(1)
            })
    );
    Ok(())
}

#[test]
fn any_negative_activation_deletes_even_an_existing_shell() -> io::Result<()> {
    for (existing, failure) in [(true, (0x602, 0)), (false, (0x402, 2))] {
        let mut owner = Owner {
            existing,
            failure: Some(failure),
            item: 55,
            param: 0x402,
            ..Owner::default()
        };
        let outcome = execute_d0(&item_command(0x1d), (1, 0), &mut owner)?;
        assert_eq!(
            outcome,
            D0Outcome::PluginFailed {
                character: 4099,
                plugin: failure.0
            }
        );
        assert_eq!(outcome.native_return(), -1);
        assert_eq!(
            owner.effects.last(),
            Some(&BattleScriptEffect::DeleteCharacter {
                character: 4099,
                keep_field_character: false
            })
        );
        assert!(
            !owner
                .effects
                .iter()
                .any(|effect| matches!(effect, BattleScriptEffect::SetTarget { .. }))
        );
    }
    Ok(())
}

#[test]
fn native_guards_do_not_read_operands_that_the_handler_never_reaches() -> io::Result<()> {
    let short = command(0, &[]);
    let mut absent = Owner {
        absent_manager: true,
        ..Owner::default()
    };
    assert_eq!(
        execute_d0(&short, (1, 0), &mut absent)?,
        D0Outcome::NoManager
    );
    assert!(absent.resolved.is_empty());
    let mut missing = Owner {
        missing_field: Some(1),
        ..Owner::default()
    };
    assert_eq!(
        execute_d0(&short, (1, 0), &mut missing)?,
        D0Outcome::MissingField(ReferenceRole::Subject)
    );
    assert_eq!(missing.resolved.len(), 1);
    assert!(missing.effects.is_empty());
    let mut missing_creator = Owner {
        missing_field: Some(1),
        ..Owner::default()
    };
    assert_eq!(
        execute_d0(&command(1, &[0x26ea]), (1, 0), &mut missing_creator)?,
        D0Outcome::MissingField(ReferenceRole::Creator)
    );
    assert!(missing_creator.effects.is_empty());
    let mut truncated = Owner::default();
    assert_eq!(
        execute_d0(&command(1, &[0x26ea, 0]), (1, 0), &mut truncated)
            .unwrap_err()
            .kind(),
        io::ErrorKind::UnexpectedEof
    );
    assert!(truncated.order.is_none());
    assert!(truncated.effects.is_empty());
    Ok(())
}

#[test]
fn field_without_battle_counterpart_is_a_null_creator_and_nonshot_param_gets_no_item()
-> io::Result<()> {
    for (null_creator, param) in [(true, 0x402), (false, 0x401)] {
        let mut owner = Owner {
            creator_without_battle: null_creator,
            param,
            item: 55,
            ..Owner::default()
        };
        execute_d0(&item_command(0x1d), (1, 0), &mut owner)?;
        assert!(
            !owner
                .effects
                .iter()
                .any(|effect| matches!(effect, BattleScriptEffect::SetItemAttackParameter { .. }))
        );
        assert_eq!(
            owner.order.unwrap().flags.team(),
            if null_creator { 2 } else { 5 }
        );
    }
    Ok(())
}
