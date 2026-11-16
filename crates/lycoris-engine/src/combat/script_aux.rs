//! Operand layouts of the resident commands D1..D4/D6 and A0. Pointer guards
//! remain the world's responsibility.
use super::CharacterReference;
use crate::commands::DecodedCommand;
use std::io;

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

pub fn reference(
    command: &DecodedCommand,
    cursor: &mut usize,
    bit: u8,
    defaults: (u16, u16),
) -> io::Result<CharacterReference> {
    if command.argument & bit == 0 {
        return Ok(CharacterReference::from_defaults(defaults));
    }
    let result = CharacterReference::from_word(command.word(*cursor)?);
    *cursor += 1;
    Ok(result)
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ObjectName {
    Root,
    Inline(Vec<u8>),
    Default,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ScaleCommand {
    pub subject: CharacterReference,
    pub name: ObjectName,
    pub source: CharacterReference,
}
impl ScaleCommand {
    /// D1's inline name points into the current operand cursor. It does not
    /// advance that cursor: a present scale source reads the same first word.
    /// Without bit 3 the source is the slot default pair.
    pub fn decode(command: &DecodedCommand, defaults: (u16, u16)) -> io::Result<Self> {
        let mut cursor = 0;
        let subject = reference(command, &mut cursor, 1, defaults)?;
        let name = match (command.argument >> 1) & 3 {
            1 => {
                let bytes: Vec<_> = command.operands[cursor..]
                    .iter()
                    .flat_map(|word| word.to_le_bytes())
                    .collect();
                let end = bytes
                    .iter()
                    .position(|byte| *byte == 0)
                    .ok_or_else(|| invalid("D1 object name is not terminated in its operands"))?;
                ObjectName::Inline(bytes[..end].to_vec())
            }
            2 => ObjectName::Default,
            _ => ObjectName::Root,
        };
        let source = if command.argument & 8 != 0 {
            CharacterReference::from_word(command.word(cursor)?)
        } else {
            CharacterReference::from_defaults(defaults)
        };
        Ok(Self {
            subject,
            name,
            source,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ArrayCommand {
    pub subject: CharacterReference,
    pub selector: u16,
    pub destination: u16,
    pub indirect: bool,
    pub mode: u8,
}
impl ArrayCommand {
    pub fn decode(command: &DecodedCommand, defaults: (u16, u16)) -> io::Result<Self> {
        let mut cursor = 0;
        let subject = reference(command, &mut cursor, 1, defaults)?;
        let word = command.word(cursor)?;
        Ok(Self {
            subject,
            selector: word as u16,
            destination: (word >> 16) as u16,
            indirect: command.argument & 2 != 0,
            mode: command.argument >> 2,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DistanceCommand {
    pub first: CharacterReference,
    pub second: CharacterReference,
    pub base: f32,
}
impl DistanceCommand {
    pub fn decode(command: &DecodedCommand, defaults: (u16, u16)) -> io::Result<Self> {
        let mut cursor = 0;
        let first = reference(command, &mut cursor, 1, defaults)?;
        let second = reference(command, &mut cursor, 2, defaults)?;
        Ok(Self {
            first,
            second,
            base: f32::from_bits(command.word(cursor)?),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum MessagePayload {
    Scalar(u32),
    Tactics {
        id: u32,
        recipient: CharacterReference,
        target: CharacterReference,
    },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MessageCommand {
    pub subject: CharacterReference,
    pub group: u8,
    pub filter: u8,
    pub message: u16,
    pub active_only: bool,
    pub payload: MessagePayload,
}
impl MessageCommand {
    pub fn decode(command: &DecodedCommand, defaults: (u16, u16)) -> io::Result<Self> {
        let mut cursor = 0;
        let subject = reference(command, &mut cursor, 1, defaults)?;
        let word = command.word(cursor)?;
        cursor += 1;
        let group = (word >> 24) as u8;
        if group > 6 {
            return Err(invalid("D6 plugin group exceeds the native six groups"));
        }
        let message = word as u16;
        let payload = if message == 4 {
            MessagePayload::Tactics {
                id: command.word(cursor)?,
                recipient: CharacterReference::from_word(command.word(cursor + 1)?),
                target: CharacterReference::from_word(command.word(cursor + 2)?),
            }
        } else {
            // Always a 32-bit scalar parameter read from the next word.
            MessagePayload::Scalar(command.word(cursor)?)
        };
        Ok(Self {
            subject,
            group,
            filter: (word >> 16) as u8,
            message,
            active_only: command.argument >> 7 != 0,
            payload,
        })
    }
}

/// A group message's cache branch compares the boolean (id != 0), whereas
/// its active branch compares the actual plugin id's low byte.
pub fn message_matches(active_only: bool, filter: u8, plugin: u16) -> bool {
    filter == 0
        || if active_only {
            plugin as u8 == filter
        } else {
            u8::from(plugin != 0) == filter
        }
}

/// A character copy preserves attachment types 1..3 and encodes the copied
/// parent's number and instance. Other types receive the fresh instance only.
/// A missing parent for types 1..3 has no identity, so the result is `None`.
pub fn copy_character_packed(
    source: u32,
    instance: u32,
    parent: Option<(u32, u32)>,
) -> Option<u32> {
    if (1..=3).contains(&((source >> 28) & 7)) {
        let (number, packed) = parent?;
        Some(instance | (source & 0x7000_0000) | ((packed & 0xff) << 20) | ((number & 0xfff) << 8))
    } else {
        Some(instance)
    }
}

/// Ten stand IDs are initialized but twenty are read and sorted. The second
/// half has no authored value, so it is initialized to an absent stand rather
/// than ten made-up destinations.
pub fn target_stand_scratch() -> [u32; 20] {
    std::array::from_fn(|index| {
        if index < 10 {
            160 + index as u32
        } else {
            u32::MAX
        }
    })
}

/// Shell sort with gaps 10, 5, 2, 1. Equal distances swap (only left < right
/// stops insertion); total_cmp or a stable sort would change this order.
pub fn sort_target_stands(stands: &mut [u32; 20], distances: &mut [f32; 20]) {
    let mut gap = 10;
    while gap > 0 {
        for index in gap..20 {
            let mut cursor = index;
            while cursor >= gap {
                if distances[cursor - gap] < distances[cursor] {
                    break;
                }
                stands.swap(cursor - gap, cursor);
                distances.swap(cursor - gap, cursor);
                cursor -= gap;
            }
        }
        gap >>= 1;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum MotionCommand {
    Noop,
    FallStart([f32; 4]),
    ComboBranch(u8),
    Land,
    JumpDown(f32),
    CharacterFlag {
        bit: u8,
        set: bool,
    },
    Attack {
        parameter: u8,
        subject: Option<CharacterReference>,
        volty: bool,
        victim: Option<CharacterReference>,
    },
    StatusInvincible(bool),
    MagicCountdownStart,
}
impl MotionCommand {
    /// A0B uses word bits 24/25/26, not bits 8/9/10. Explicit identities have
    /// the low-halfword / byte 2 layout of [`CharacterReference::from_word`].
    pub fn decode(command: &DecodedCommand) -> io::Result<Self> {
        let set = command.argument >> 7 != 0;
        Ok(match command.argument & 0x3f {
            // Fall start copies four endpoints from operand words 1..4;
            // operand 0 is replaced with the live animation counter.
            1 => Self::FallStart([
                f32::from_bits(command.word(1)?),
                f32::from_bits(command.word(2)?),
                f32::from_bits(command.word(3)?),
                f32::from_bits(command.word(4)?),
            ]),
            3 => Self::ComboBranch(command.word(0)? as u8),
            4 => Self::Land,
            5 => Self::JumpDown(f32::from_bits(command.word(0)?)),
            mode @ 7..=9 => Self::CharacterFlag { bit: mode - 5, set },
            11 => {
                let word = command.word(0)?;
                let mut cursor = 1;
                let subject = if word & 0x0100_0000 != 0 {
                    let identity = CharacterReference::from_word(command.word(cursor)?);
                    cursor += 1;
                    Some(identity)
                } else {
                    None
                };
                let volty = word & 0x0400_0000 != 0;
                let victim = if volty && word & 0x0200_0000 != 0 {
                    Some(CharacterReference::from_word(command.word(cursor)?))
                } else {
                    None
                };
                Self::Attack {
                    parameter: word as u8,
                    subject,
                    volty,
                    victim,
                }
            }
            12 => Self::StatusInvincible(set),
            13 => Self::MagicCountdownStart,
            _ => Self::Noop,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn command(opcode: u8, argument: u8, operands: &[u32]) -> DecodedCommand {
        DecodedCommand {
            offset: 0,
            header: 0x8000_0000
                | u32::from(opcode)
                | (u32::from(argument) << 16)
                | ((operands.len() as u32) << 8),
            opcode,
            argument,
            operand_count: operands.len() as u8,
            keep_going: true,
            operands: operands.to_vec(),
        }
    }
    #[test]
    fn copied_attachment_identity_names_the_copied_parent() {
        for kind in 1..=3 {
            let source = (kind << 28) | 0x00ab_cd07;
            assert_eq!(
                copy_character_packed(source, 9, Some((0x12345, 0xabcdef0b))),
                Some((kind << 28) | 0x00b3_4509)
            );
            assert_eq!(copy_character_packed(source, 9, None), None);
        }
        for kind in [0, 4, 5, 6, 7] {
            assert_eq!(
                copy_character_packed((kind << 28) | 0x00ab_cd07, 9, None),
                Some(9)
            );
        }
    }
    #[test]
    fn d1_inline_name_and_source_share_one_operand_cursor() -> io::Result<()> {
        let parsed =
            ScaleCommand::decode(&command(0xd1, 10, &[u32::from_le_bytes(*b"Bip\0")]), (1, 0))?;
        assert_eq!(parsed.name, ObjectName::Inline(b"Bip".to_vec()));
        assert_eq!(
            parsed.source,
            CharacterReference {
                character: 0x6942,
                instance: 0x70
            }
        );
        // Bit 3 clear: the slot default is the scale source, not 1.0.
        assert_eq!(
            ScaleCommand::decode(&command(0xd1, 0, &[]), (5, 2))?.source,
            CharacterReference::from_defaults((5, 2))
        );
        assert!(
            ScaleCommand::decode(&command(0xd1, 2, &[u32::from_le_bytes(*b"BipX")]), (1, 0))
                .is_err()
        );
        Ok(())
    }
    #[test]
    fn d2_indirect_selector_and_destination_keep_halfword_roles() -> io::Result<()> {
        let parsed = ArrayCommand::decode(&command(0xd2, 19, &[0xff070001, 0x1234_fff6]), (2, 0))?;
        assert_eq!(
            parsed.subject,
            CharacterReference {
                character: 1,
                instance: 7
            }
        );
        assert_eq!(
            (
                parsed.mode,
                parsed.indirect,
                parsed.selector,
                parsed.destination
            ),
            (4, true, 0xfff6, 0x1234)
        );
        Ok(())
    }
    #[test]
    fn d6_bit32_payload_is_unconditional_and_cache_filter_is_boolean() -> io::Result<()> {
        let parsed =
            MessageCommand::decode(&command(0xd6, 0, &[0x0401_0005, 0x1234_00fe]), (1, 0))?;
        assert_eq!(parsed.payload, MessagePayload::Scalar(0x1234_00fe));
        assert!(MessageCommand::decode(&command(0xd6, 0, &[0x0401_0005]), (1, 0)).is_err());
        assert!(message_matches(false, 1, 0x401));
        assert!(message_matches(false, 1, 0x402));
        assert!(!message_matches(false, 2, 0x402));
        assert!(message_matches(true, 2, 0x402));
        assert!(!message_matches(true, 1, 0x402));
        Ok(())
    }
    #[test]
    fn d6_tactics_retains_two_separate_actor_identities() -> io::Result<()> {
        let parsed = MessageCommand::decode(
            &command(
                0xd6,
                0x81,
                &[0x2601, 0x0301_0004, 300, 0xaa070002, 0xbb090003],
            ),
            (1, 0),
        )?;
        assert_eq!(
            parsed.payload,
            MessagePayload::Tactics {
                id: 300,
                recipient: CharacterReference {
                    character: 2,
                    instance: 7
                },
                target: CharacterReference {
                    character: 3,
                    instance: 9
                }
            }
        );
        assert!(parsed.active_only);
        Ok(())
    }
    #[test]
    fn a0_fall_skips_source_start_and_keeps_four_endpoints() -> io::Result<()> {
        // Jack's damage motions 16/66 carry five timing words.
        assert_eq!(
            MotionCommand::decode(&command(
                0xa0,
                1,
                &[
                    (-999.0f32).to_bits(),
                    10.0f32.to_bits(),
                    20.0f32.to_bits(),
                    30.0f32.to_bits(),
                    40.0f32.to_bits()
                ]
            ))?,
            MotionCommand::FallStart([10.0, 20.0, 30.0, 40.0])
        );
        Ok(())
    }
    #[test]
    fn a0_fall_requires_the_fifth_source_word() {
        let operands = [-999.0f32, 10.0, 20.0, 30.0].map(f32::to_bits);
        assert!(MotionCommand::decode(&command(0xa0, 1, &operands)).is_err());
    }
    #[test]
    fn a0_attack_flags_are_high_byte_and_default_victim_is_distinct() -> io::Result<()> {
        assert_eq!(
            MotionCommand::decode(&command(0xa0, 11, &[0x0700_000c, 0xab050002, 0xcd070003]))?,
            MotionCommand::Attack {
                parameter: 12,
                subject: Some(CharacterReference {
                    character: 2,
                    instance: 5
                }),
                volty: true,
                victim: Some(CharacterReference {
                    character: 3,
                    instance: 7
                })
            }
        );
        assert_eq!(
            MotionCommand::decode(&command(0xa0, 11, &[0x0400_0002]))?,
            MotionCommand::Attack {
                parameter: 2,
                subject: None,
                volty: true,
                victim: None
            }
        );
        assert_eq!(
            MotionCommand::decode(&command(0xa0, 11, &[0x0000_0702]))?,
            MotionCommand::Attack {
                parameter: 2,
                subject: None,
                volty: false,
                victim: None
            }
        );
        Ok(())
    }
    #[test]
    fn target_stand_portable_tail_is_absent_and_valid_cardinality_stays_ten() {
        let mut stands = target_stand_scratch();
        assert_eq!(
            &stands[..10],
            &[160, 161, 162, 163, 164, 165, 166, 167, 168, 169]
        );
        assert!(stands[10..].iter().all(|stand| *stand == u32::MAX));
        let mut distances = std::array::from_fn(|index| {
            if index < 10 {
                (10 - index) as f32
            } else {
                f32::MAX
            }
        });
        sort_target_stands(&mut stands, &mut distances);
        assert_eq!(
            &stands[..10],
            &[169, 168, 167, 166, 165, 164, 163, 162, 161, 160]
        );
        assert!(stands[10..].iter().all(|stand| *stand == u32::MAX));
    }
    #[test]
    fn target_stand_sort_swaps_equal_distances() {
        let mut stands = target_stand_scratch();
        let original = stands;
        let mut distances = [f32::MAX; 20];
        sort_target_stands(&mut stands, &mut distances);
        assert_ne!(stands, original);
        let mut values = stands;
        values.sort_unstable();
        let mut expected = original;
        expected.sort_unstable();
        assert_eq!(values, expected);
    }
    #[test]
    fn target_stand_sort_orders_nearest_first_and_swaps_ties() {
        let mut stands: [u32; 20] = std::array::from_fn(|index| 150 + index as u32);
        let mut distances = [f32::MAX; 20];
        distances[1] = 2.0;
        distances[2] = 2.0;
        distances[10] = 5.0;
        distances[15] = 1.0;
        sort_target_stands(&mut stands, &mut distances);
        assert_eq!(stands[..4], [165, 152, 151, 160]);
        assert_eq!(distances[..4], [1.0, 2.0, 2.0, 5.0]);
    }
}
