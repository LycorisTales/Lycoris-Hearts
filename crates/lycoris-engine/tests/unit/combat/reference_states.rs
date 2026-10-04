//! Opt-in observations from the supplied Combat States PCSX2 captures.
//!
//! Public rule authority is USA retail: `docs/combat_system/02_characters.md`
//! sections 3.4..3.6 and 5.2, and `01_lifecycle.md` section 3 for finish rules.
//! These captures boot the USA disc but contain the
//! DEBUG executable, qualified by `live_world::identify_build`'s code signature.
//! Never apply the notes' USA absolute addresses or USA BattleMain layout here.
//! DEBUG offsets below were checked against DEBUG instruction bytes; those
//! bytes are also qualified in each fixture before following its pointer chain.
//!
//! Each named folder under LYCORIS_ENGINE_REFERENCES contains eeMemory.bin.
//! Fixtures are private, opt-in inputs; selecting these tests without them fails.

#[path = "../../common/references.rs"]
mod references;

use crate::combat::damage::{CoreStats, EquipmentStats, Status2};
use crate::combat::finish::{FinishCharacter, FinishCheck, FinishCondition, FinishFrame};
use crate::combat::script::D0Command;
use crate::commands::DecodedCommand;
use crate::live_world::{EE_RAM_BYTES, EeImage, identify_build};
use std::io;

const DEBUG_RADI: u32 = 0x003B_2500;
const CASES: [(&str, usize, usize); 5] = [
    ("battle-start-gain-control", 9, 9),
    ("jack-attacking", 11, 9),
    ("jack-square-attack", 14, 9),
    ("win", 1, 1),
    ("game-over", 1, 1),
];

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

fn code_words(image: &EeImage<'_>, address: u32, expected: &[u32]) -> io::Result<()> {
    for (index, expected_word) in expected.iter().enumerate() {
        let at = address + index as u32 * 4;
        let actual = image.u32_at(at)?;
        if actual != *expected_word {
            return Err(invalid(format!(
                "DEBUG combat decoder code mismatch at {at:#010x}: \
                 {actual:#010x}, expected {expected_word:#010x}"
            )));
        }
    }
    Ok(())
}

fn pointer(image: &EeImage<'_>, address: u32, length: u32) -> io::Result<u32> {
    let value = image.u32_at(address)?;
    if value == 0 || value & 3 != 0 {
        return Err(invalid(format!(
            "invalid pointer {value:#010x} at {address:#010x}"
        )));
    }
    let physical = value & 0x01FF_FFFF;
    let end = physical
        .checked_add(length)
        .filter(|&end| end as usize <= EE_RAM_BYTES)
        .ok_or_else(|| invalid("reference pointer extent exceeds EE RAM"))?;
    image.u8_at(end - 1)?;
    Ok(value)
}

fn qualify_debug_combat(image: &EeImage<'_>) -> io::Result<()> {
    let (profile, evidence) = identify_build(image)?;
    if profile.name != "debug" {
        return Err(invalid(format!(
            "reference decoder requires DEBUG executable layout; found {} ({})",
            profile.name, evidence.boot_path
        )));
    }

    // DEBUG CRadiApp::GetProcessTask: search by type, eight 0x2c-byte slots
    // at Radi+4. Task type 4 need not occupy process slot index 4.
    code_words(
        image,
        0x002C_EB30,
        &[
            0x2484_0004,
            0x0000_182D,
            0x8C82_0004,
            0x1445_0004,
            0x0000_0000,
            0x1000_0008,
            0x8C82_0008,
            0x0000_0000,
            0x2463_0001,
            0x2C62_0008,
            0x1440_FFF7,
            0x2484_002C,
            0x0000_102D,
            0x0000_0000,
            0x03E0_0008,
            0x0000_0000,
        ],
    )?;
    // DEBUG TaskStart stores CBtlCharacterManager at BattleMain+0x74.
    code_words(
        image,
        0x0042_1188,
        &[0x0C0F_3074, 0x0000_0000, 0x3C06_0045, 0xAE62_0074],
    )?;
    // DEBUG CBtlCharacter constructor: its dtor vtable is at +0xbc (USA +0xb8).
    code_words(
        image,
        0x003C_1FE4,
        &[0x2442_8E58, 0x3C06_003E, 0x0080_802D, 0xAC82_00BC],
    )?;
    // DEBUG MakeBtlCharacter stores into manager+0x20+4*pool_index.
    code_words(
        image,
        0x003C_C0D8,
        &[0x0012_1880, 0x0200_102D, 0x0071_1821, 0xAC70_0020],
    )?;
    // DEBUG ParamStandard::GetStatusParameter and GetHp qualify both pointers.
    code_words(image, 0x003F_18C0, &[0x03E0_0008, 0x8C82_008C])?;
    code_words(
        image,
        0x003F_0750,
        &[0x8C82_008C, 0x8C42_0060, 0x03E0_0008, 0x8C42_0000],
    )?;
    // DEBUG ParamForShot::GetStatusParameter borrows at +0x1c.
    code_words(image, 0x003E_F790, &[0x03E0_0008, 0x8C82_001C])?;
    // DEBUG cached Status2 getter loads match the USA-documented status fields.
    code_words(image, 0x003F_0AE0, &[0x8C91_008C, 0x9630_0078])?;
    code_words(image, 0x003F_0B60, &[0x8C91_008C, 0x9630_007A])?;
    code_words(image, 0x003F_0CD0, &[0x9202_007C])?;
    code_words(image, 0x003F_0DF0, &[0x9202_007D])?;
    code_words(image, 0x003F_0EA8, &[0x9202_007E])?;
    Ok(())
}

fn battle_task(image: &EeImage<'_>) -> io::Result<u32> {
    for slot in 0..8 {
        let record = DEBUG_RADI + 4 + slot * 0x2C;
        if image.u32_at(record + 4)? != 4 {
            continue;
        }
        let battle = pointer(image, record + 8, 0xC8)?;
        if image.u32_at(battle)? != 0x0016_AF80 {
            return Err(invalid("process type 4 is not the DEBUG CBattleMain"));
        }
        return Ok(battle);
    }
    Err(invalid("reference capture has no active battle task"))
}

fn battle_manager(image: &EeImage<'_>) -> io::Result<u32> {
    let manager = pointer(image, battle_task(image)? + 0x74, 0x358)?;
    if image.u32_at(manager + 4)? != 0x0016_9280 {
        return Err(invalid(
            "BattleMain manager is not DEBUG CBtlCharacterManager",
        ));
    }
    Ok(manager)
}

fn qualify_debug_finish(image: &EeImage<'_>) -> io::Result<()> {
    // Init reads each DEBUG condition byte and parameter word separately.
    // USA's condition/result addresses differ, even though the rules agree.
    for (address, byte, word) in [
        (0x0040_7548, 0x9026_2810, 0x8C27_2814),
        (0x0040_7570, 0x9026_2811, 0x8C27_2818),
        (0x0040_7598, 0x9026_2812, 0x8C27_281C),
    ] {
        code_words(
            image,
            address,
            &[
                0x3C01_003B,
                byte,
                0x0200_282D,
                0x3C01_003B,
                word,
                0x0C10_1C24,
                0x02A0_202D,
            ],
        )?;
    }
    // DEBUG BattleLoop increments elapsed+AC before evaluating the finish
    // owner at +78, then reads the result at Radi+320.
    code_words(
        image,
        0x0041_DE3C,
        &[
            0xC621_00AC,
            0xC420_0DB0,
            0x4600_0800,
            0xE620_00AC,
            0x0C10_1ADC,
            0x8E24_0078,
            0x3C01_003B,
            0x9423_2820,
        ],
    )?;
    // The current state is a three-word PMF at BattleMain+B8.
    code_words(
        image,
        0x0041_DE7C,
        &[0xE622_00B8, 0xE621_00BC, 0x1000_0032, 0xE620_00C0],
    )?;
    // ProcessCheck writes the qualified DEBUG result, including the escaped
    // byte at BattleMain+B4. No satisfied list leaves the result unchanged.
    code_words(
        image,
        0x0040_6BB0,
        &[0x8E59_0004, 0x8F39_0010, 0x0320_F809, 0x0240_202D],
    )?;
    code_words(image, 0x0040_6C24, &[0x9044_00B4])?;
    code_words(
        image,
        0x0040_6C50,
        &[
            0x3083_00FF,
            0x0003_23C0,
            0x3C01_003B,
            0x9023_2810,
            0x2484_0100,
            0x0064_1821,
            0x3C01_003B,
            0x1000_001E,
            0xA423_2820,
        ],
    )?;
    // CharacterStatus invokes the actual active Action/Control getters.
    code_words(
        image,
        0x0040_69E0,
        &[0x8E64_0058, 0x8C99_0000, 0x8F39_00EC, 0x0320_F809],
    )?;
    code_words(
        image,
        0x0040_6AD8,
        &[0x8E64_0028, 0x8C99_0000, 0x8F39_0058, 0x0320_F809],
    )?;
    code_words(
        image,
        0x003D_E1D0,
        &[0x9082_0094, 0x3842_0004, 0x03E0_0008, 0x2C42_0001],
    )?; // Action301::IsDyingProcessFinished: byte+94 == 4.
    code_words(image, 0x003D_E910, &[0x03E0_0008, 0x0000_102D])?;
    code_words(image, 0x003E_0B40, &[0x03E0_0008, 0x0000_102D])?;
    // The sieve's team and leader bits come from BattleCharacter+10; effect
    // and hero classification come from its actual field actor at +A4.
    code_words(image, 0x003F_DE5C, &[0x9082_0010, 0x3042_000F])?;
    code_words(
        image,
        0x003F_DA10,
        &[0x9082_0010, 0x0002_163C, 0x0002_173E, 0x0002_102B],
    )?;
    code_words(
        image,
        0x003F_D350,
        &[0x8C82_00A4, 0x8C42_0000, 0x2C42_07D0, 0x3842_0001],
    )?;
    code_words(
        image,
        0x003F_D268,
        &[
            0x8CC3_0000,
            0x3C01_003B,
            0x8C22_2664,
            0x8C64_00A4,
            0x9442_0830,
            0x8C83_0000,
            0x1462_0007,
            0x0000_382D,
            0x8C82_0004,
            0xAFA2_002C,
            0x93A2_002C,
            0x1440_0002,
            0x0000_0000,
            0x6407_0001,
        ],
    )?;
    Ok(())
}

fn captured_finish_character(
    image: &EeImage<'_>,
    character: u32,
    hero_number: u16,
) -> io::Result<FinishCharacter> {
    let field = pointer(image, character + 0xA4, 8)?;
    let flags = image.u8_at(character + 0x10)?;
    let action = pointer(image, character + 0x58, 0x18)?;
    let action_vtable = pointer(image, action, 0xF0)?;
    let dying_process_finished = match image.u32_at(action_vtable + 0xEC)? {
        0x003D_E1D0 => {
            if image.u32_at(action + 0x10)? != 0x301 {
                return Err(invalid("dying getter is not the DEBUG Action301"));
            }
            image.u8_at(action + 0x94)? == 4
        }
        0x003D_E910 => false, // Qualified base Action getter, including shots.
        other => {
            return Err(invalid(format!(
                "unqualified DEBUG dying getter {other:#010x}"
            )));
        }
    };
    let control = pointer(image, character + 0x28, 0x18)?;
    let control_vtable = pointer(image, control, 0x5C)?;
    let escaped = match image.u32_at(control_vtable + 0x58)? {
        0x003E_0B40 => false, // Captured controls 100/101/102 use the base getter.
        other => {
            return Err(invalid(format!(
                "unqualified DEBUG escape getter {other:#010x}"
            )));
        }
    };
    let number = image.u32_at(field)?;
    Ok(FinishCharacter {
        team: flags & 15,
        leader: flags >> 4 != 0,
        effect: number >= 2000,
        hero: number == u32::from(hero_number) && image.u32_at(field + 4)? as u8 == 0,
        dying_process_finished,
        escaped,
        // The qualified conditions below have no HP or HeroAction terms.
        // Their unused fields are intentionally not treated as observations.
        ..FinishCharacter::default()
    })
}

fn roster(image: &EeImage<'_>, manager: u32) -> io::Result<Vec<u32>> {
    let mut characters = Vec::new();
    for slot in 0..196 {
        let address = manager + 0x20 + slot * 4;
        if image.u32_at(address)? == 0 {
            continue;
        }
        let character = pointer(image, address, 0xC0)?;
        if image.u32_at(character + 0xBC)? != 0x0016_8E58 {
            return Err(invalid(format!("slot {slot} is not a DEBUG CBtlCharacter")));
        }
        characters.push(character);
    }
    Ok(characters)
}

fn captured_status2(image: &EeImage<'_>, status: u32) -> io::Result<Status2> {
    Ok(Status2 {
        attack: image.u16_at(status + 0x78)?,
        defence: image.u16_at(status + 0x7A)?,
        queer_resist: image.u8_at(status + 0x7C)?,
        dexterous: image.u8_at(status + 0x7D)?,
        luck: image.u8_at(status + 0x7E)?,
    })
}

#[test]
#[ignore = "requires LYCORIS_ENGINE_REFERENCES combat capture fixtures"]
fn captured_status2_matches_usa_rules_in_debug_combat_states() -> io::Result<()> {
    let mut total = 0;
    for (case, expected_roster, expected_standard) in CASES {
        let memory = references::read(&format!("{case}/eeMemory.bin"))?;
        let image = EeImage::new(&memory)?;
        qualify_debug_combat(&image)?;
        let characters = roster(&image, battle_manager(&image)?)?;
        assert_eq!(characters.len(), expected_roster, "{case} roster changed");
        let mut standard = 0;
        for &character in &characters {
            let parameter = pointer(&image, character + 0x70, 0x1C)?;
            let plugin = image.u32_at(parameter + 0x10)?;
            let status = match plugin {
                0x401 => {
                    standard += 1;
                    let status = pointer(&image, parameter + 0x8C, 0x98)?;
                    assert_eq!(
                        image.u32_at(status + 0x5C)?,
                        character,
                        "{case} status owner"
                    );
                    status
                }
                0x402 => {
                    let status = pointer(&image, parameter + 0x1C, 0x98)?;
                    let creator = pointer(&image, character + 0xA8, 0xC0)?;
                    assert!(
                        characters.contains(&creator),
                        "{case} shot creator is absent"
                    );
                    assert_eq!(
                        image.u32_at(status + 0x5C)?,
                        creator,
                        "{case} borrowed owner"
                    );
                    let creator_param = pointer(&image, creator + 0x70, 0x94)?;
                    assert_eq!(image.u32_at(creator_param + 0x10)?, 0x401);
                    assert_eq!(
                        image.u32_at(creator_param + 0x8C)?,
                        status,
                        "{case} borrowed status"
                    );
                    status
                }
                _ => {
                    return Err(invalid(format!(
                        "{case}: unqualified param plugin {plugin:#x}"
                    )));
                }
            };
            let life = pointer(&image, status + 0x60, 0x58)?;
            let pairs = [0x14, 0x18, 0x1C, 0x20].map(|offset| {
                Ok([
                    image.u16_at(life + offset)? as i16,
                    image.u16_at(life + offset + 2)? as i16,
                ])
            });
            let [attack, defence, avoidance, luck]: [io::Result<[i16; 2]>; 4] = pairs;
            let core = CoreStats::from_base_bonus([attack?, defence?, avoidance?, luck?]);
            let equipment = EquipmentStats {
                weapon_attack: u8::try_from(image.u16_at(status + 0x90)?).map_err(|_| {
                    invalid("captured weapon attack exceeds its native 8-bit value")
                })?,
                armour_defence: u8::try_from(image.u16_at(status + 0x92)?).map_err(|_| {
                    invalid("captured armour defence exceeds its native 8-bit value")
                })?,
            };
            let expected = captured_status2(&image, status)?;
            // CalcuDefence returns zero when SE 0x59 is active. These fixtures
            // have positive cached defence, so they qualify the ordinary path.
            // A zero-defence capture would require direct SE-list evidence.
            assert_ne!(expected.defence, 0, "{case} needs SE 0x59 qualification");
            assert_eq!(
                Status2::calculate(core, equipment, false),
                expected,
                "{case}: character {} instance {} plugin {plugin:#x}",
                image.u32_at(character)?,
                image.u32_at(character + 4)?,
            );
            total += 1;
        }
        assert_eq!(
            standard, expected_standard,
            "{case} parameter roster changed"
        );
    }
    assert_eq!(total, 36);
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_ENGINE_REFERENCES active combat capture fixtures"]
fn captured_active_finish_matches_usa_rules_in_debug_combat_states() -> io::Result<()> {
    let mut total = 0;
    for &(case, expected_roster, _) in &CASES[..3] {
        let memory = references::read(&format!("{case}/eeMemory.bin"))?;
        let image = EeImage::new(&memory)?;
        qualify_debug_combat(&image)?;
        qualify_debug_finish(&image)?;
        let battle = battle_task(&image)?;
        assert_eq!(
            [
                image.u32_at(battle + 0xB8)?,
                image.u32_at(battle + 0xBC)?,
                image.u32_at(battle + 0xC0)?,
            ],
            [0, u32::MAX, 0x0041_DE00],
            "{case} must still be in DEBUG BattleLoop"
        );
        let elapsed = f32::from_bits(image.u32_at(battle + 0xAC)?);
        assert!(elapsed.is_finite() && elapsed >= 0.0, "{case} elapsed");
        let conditions = [
            FinishCondition::new(
                image.u8_at(DEBUG_RADI + 0x310)?,
                image.u32_at(DEBUG_RADI + 0x314)?,
            ),
            FinishCondition::new(
                image.u8_at(DEBUG_RADI + 0x311)?,
                image.u32_at(DEBUG_RADI + 0x318)?,
            ),
            FinishCondition::new(
                image.u8_at(DEBUG_RADI + 0x312)?,
                image.u32_at(DEBUG_RADI + 0x31C)?,
            ),
        ];
        assert_eq!(
            conditions,
            [
                FinishCondition::new(2, 0),
                FinishCondition::new(3, 0),
                FinishCondition::new(6, 0),
            ],
            "{case} needs different finish evidence if its conditions change"
        );
        // Prove that the live finish owner has those actual initialized terms,
        // rather than assuming current settings were already applied. Its four
        // lists each contain one CharacterStatus term in these captures.
        let native_finish = pointer(&image, battle + 0x78, 0x44)?;
        for (index, expected) in [[1, 0, 0], [0xFF, 0, 0], [0, 0, 1], [0xFF, 0, 0]]
            .into_iter()
            .enumerate()
        {
            let head = native_finish + index as u32 * 0x10;
            let term = pointer(&image, head, 0x10)?;
            assert_ne!(term, head, "{case} finish list {index} is empty");
            assert_eq!(
                image.u32_at(term)?,
                head,
                "{case} finish list {index} must contain exactly one term"
            );
            let vtable = pointer(&image, term + 4, 0x14)?;
            assert_eq!(image.u32_at(vtable + 0x10)?, 0x0040_6860);
            assert_eq!(image.u8_at(term + 8)?, 0, "{case} term must flag");
            assert_eq!(
                [
                    image.u8_at(term + 0xC)?,
                    image.u8_at(term + 0xD)?,
                    image.u8_at(term + 0xE)?,
                ],
                expected,
                "{case} initialized finish term {index}"
            );
        }
        let party = pointer(&image, DEBUG_RADI + 0x164, 0x832)?;
        let hero_number = image.u16_at(party + 0x830)?;
        let native_characters = roster(&image, battle_manager(&image)?)?;
        assert_eq!(native_characters.len(), expected_roster, "{case} roster");
        let characters = native_characters
            .into_iter()
            .map(|character| captured_finish_character(&image, character, hero_number))
            .collect::<io::Result<Vec<_>>>()?;
        assert_eq!(
            characters.iter().filter(|character| character.hero).count(),
            1,
            "{case} actual field hero"
        );
        assert_eq!(
            characters
                .iter()
                .filter(|character| !character.effect)
                .count(),
            9,
            "{case} ordinary roster"
        );
        // This active phase has no earlier finish or escape latch. Win/game-
        // over captures are excluded: teardown has already removed enemies,
        // so their post-end roster cannot recompute the earlier latched result.
        assert_eq!(image.u16_at(DEBUG_RADI + 0x320)?, 0, "{case} finish latch");
        assert_eq!(image.u8_at(battle + 0xB4)?, 0, "{case} escape latch");
        let mut finish = FinishCheck::new(conditions, true);
        assert!(!finish.needs_hero_investigator());
        let evaluation = finish.process(&FinishFrame {
            elapsed,
            characters: &characters,
            ..FinishFrame::default()
        });
        assert_eq!(evaluation.result, None, "{case} finish result");
        assert!(evaluation.effects.is_empty(), "{case} finish side effects");
        assert!(!finish.escaped(), "{case} escape result");
        total += characters.len();
    }
    assert_eq!(total, 34);
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_ENGINE_REFERENCES use-item and used-healing-item combat fixtures"]
fn captured_item_shots_match_d0_creation_contract_in_debug_combat_states() -> io::Result<()> {
    // Actual USA self-use event: 1207#7.20/2/8 at 0x14c, also 3426/9/2/8.
    // Its field character is made by earlier Command20; D0 installs the shot.
    let event = DecodedCommand {
        offset: 0x14c,
        header: 0x8009_04d0,
        opcode: 0xd0,
        argument: 9,
        operand_count: 4,
        keep_going: true,
        operands: vec![0x26ea, 0x26e2, 0x02ff_ffff, 0xff00_02ff],
    };
    let decoded = D0Command::decode(&event, (1, 0))?;
    for (case, expected_phase, expected_hits) in [("use-item", 3, 0), ("used-healing-item", 0, 1)] {
        let memory = references::read(&format!("{case}/eeMemory.bin"))?;
        let image = EeImage::new(&memory)?;
        qualify_debug_combat(&image)?;
        // DEBUG ActionStandard getters qualify using-item phase, number,
        // target, and ParamForShot getters qualify copied-item and hit count.
        code_words(
            &image,
            0x003D_E430,
            &[
                0x9082_0302,
                0x1040_0002,
                0x0000_102D,
                0x8C82_02FC,
                0x03E0_0008,
                0x0000_0000,
            ],
        )?;
        code_words(
            &image,
            0x003D_E470,
            &[
                0x9082_0302,
                0x1040_0002,
                0x0000_102D,
                0x8C82_0288,
                0x03E0_0008,
                0x0000_0000,
            ],
        )?;
        code_words(&image, 0x003E_F630, &[0x03E0_0008, 0x8C82_0034])?;
        code_words(&image, 0x003E_F7C0, &[0x03E0_0008, 0x8C82_0030])?;
        code_words(&image, 0x003E_F990, &[0x8C83_0014])?;
        code_words(&image, 0x003E_FA28, &[0xAE32_0028, 0x8E24_0030])?;
        code_words(&image, 0x003E_FA6C, &[0x1200_004C, 0xAE22_0030])?;
        code_words(&image, 0x003E_FA74, &[0x8E23_000C, 0x8C63_00A8])?;
        let characters = roster(&image, battle_manager(&image)?)?;
        let jack = characters
            .iter()
            .copied()
            .find(|&character| {
                image.u32_at(character).ok() == Some(1)
                    && image.u32_at(character + 4).ok() == Some(0)
            })
            .ok_or_else(|| invalid("item fixture has no Jack instance 0"))?;
        let action = pointer(&image, jack + 0x58, 0x308)?;
        assert_eq!(image.u32_at(action + 0x10)?, 0x301);
        assert_eq!(
            image.u8_at(action + 0x302)?,
            expected_phase,
            "{case} use phase"
        );
        let item = image.u32_at(action + 0x2fc)?;
        assert_eq!(item, 830, "{case} selected/stored item");
        let mut shots = Vec::new();
        for character in characters.iter().copied() {
            let parameter = pointer(&image, character + 0x70, 0x50)?;
            if image.u32_at(parameter + 0x10)? != 0x402 || image.u32_at(parameter + 0x14)? != 2 {
                continue;
            }
            assert_eq!(
                image.u32_at(character)?,
                4099,
                "{case} authored item visual"
            );
            assert_eq!(image.u32_at(character + 0xa8)?, jack, "{case} item creator");
            assert_eq!(image.u16_at(character + 0x0a)? as i16, decoded.attachment);
            for (group, plugin) in decoded.plugins.iter().enumerate() {
                if let Some(plugin) = plugin {
                    let active = pointer(&image, character + 0x28 + group as u32 * 0x18, 0x18)?;
                    assert_eq!(
                        image.u32_at(active + 0x10)?,
                        u32::from(*plugin),
                        "{case} D0 plugin group {group}"
                    );
                }
            }
            assert_eq!(image.u32_at(parameter + 0x28)?, item, "{case} copied item");
            pointer(&image, parameter + 0x30, 0x20)?;
            assert_eq!(
                image.u32_at(parameter + 0x34)?,
                expected_hits,
                "{case} shot hit count"
            );
            shots.push(image.u32_at(character + 4)?);
        }
        shots.sort_unstable();
        assert_eq!(shots, vec![0, 1, 2, 3], "{case} item-shot instances");
        // The snapshots establish shot setup and a later collision observation.
        // They do not establish an HP delta or the interpreter's timing.
    }
    Ok(())
}
