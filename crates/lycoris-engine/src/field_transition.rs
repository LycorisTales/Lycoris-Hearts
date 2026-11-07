use std::io;

pub const EXIT_RECORD_BYTES: usize = 0x28;
const MAX_EXIT_RECORDS: usize = 4_096;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ExitCondition {
    pub id: u8,
    pub operand: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ExitRecord {
    pub conditions: [ExitCondition; 4],
    pub destination: u16,
    pub entrance: u8,
    pub exit_id: u8,
    pub script: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PreloadExclusion {
    ConstantFalse,
    Shadowed,
    NoContact,
}

/// Prove a single RBAD row cannot supply an ordinary authored contact.
/// USA ChangeMap3872F0 selects the first passing row; condition0 is true,
/// condition80 is its inverse. The optional census covers ALL normal RLF
/// groups, including hidden/moving groups and native preload-only contacts.
/// None means unknown: absence of a decoded landscape is never exclusion.
/// This does not assert that the destination is globally inaccessible; a
/// script, native demand or accepted Warp can still request it normally.
pub fn preload_exclusion(
    records: &[ExitRecord],
    index: usize,
    contacts: Option<u64>,
) -> Option<PreloadExclusion> {
    let record = records.get(index)?;
    if record.conditions.iter().any(|c| c.id == 0x80) {
        return Some(PreloadExclusion::ConstantFalse);
    }
    if records[..index]
        .iter()
        .any(|prior| prior.exit_id == record.exit_id && prior.conditions.iter().all(|c| c.id == 0))
    {
        return Some(PreloadExclusion::Shadowed);
    }
    if record.exit_id < 64 && contacts.is_some_and(|bits| bits & (1u64 << record.exit_id) == 0) {
        return Some(PreloadExclusion::NoContact);
    }
    None
}

pub fn decode_exit_records(bytes: &[u8]) -> io::Result<Vec<ExitRecord>> {
    if bytes.len() < 0x10 || &bytes[..4] != b"RBAD" {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid RBAD exit header",
        ));
    }
    let word =
        |at: usize| u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
    let count = word(8) as usize;
    let offset = word(12) as usize;
    if count > MAX_EXIT_RECORDS {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "RBAD exit count exceeds bound",
        ));
    }
    let length = count
        .checked_mul(EXIT_RECORD_BYTES)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "RBAD exit size overflow"))?;
    let table = bytes
        .get(
            offset..offset.checked_add(length).ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "RBAD exit offset overflow")
            })?,
        )
        .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "truncated RBAD exits"))?;
    Ok(table
        .as_chunks::<EXIT_RECORD_BYTES>()
        .0
        .iter()
        .map(|row| {
            let conditions = std::array::from_fn(|index| {
                let at = index * 8;
                ExitCondition {
                    id: row[0x20 + index],
                    operand: u64::from_le_bytes(std::array::from_fn(|lane| row[at + lane])),
                }
            });
            let packed = u16::from_le_bytes([row[0x24], row[0x25]]);
            ExitRecord {
                conditions,
                destination: packed & 0x3ff,
                entrance: (packed >> 10) as u8,
                exit_id: row[0x26] & 0x3f,
                script: row[0x27],
            }
        })
        .collect())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ExitContact {
    /// Character collision +0x10, supplied by the real landscape query.
    pub normal_payload: u32,

    pub collision_attribute: u32,
    pub character: u32,
    pub hero: u32,

    pub request_busy: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StageDestination {
    pub map: u16,
    pub entrance: u8,

    pub preload_only: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ExitAction {
    PreloadOnly,
    RunMapScript(u8),
    RequestTravel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SelectedExit {
    pub record_index: usize,
    pub exit_id: u8,
    pub stage: Option<StageDestination>,
    pub action: ExitAction,
}

/// First matching record whose four native conditions pass, in file order.
/// The callback must use the live script condition evaluator, including its
/// inversion bits and state; no preview trigger table supplies these answers.
pub fn select_exit<E>(
    records: &[ExitRecord],
    contact: ExitContact,
    mut condition: impl FnMut(ExitCondition) -> Result<bool, E>,
) -> Result<Option<SelectedExit>, E> {
    if contact.request_busy {
        return Ok(None);
    }
    let raw_exit = ((contact.normal_payload >> 16) & 0xff) as u8;
    if raw_exit == 0 || contact.collision_attribute & 0x10 == 0 {
        return Ok(None);
    }
    let preload_only = raw_exit >= 101;
    if preload_only && contact.character != contact.hero {
        return Ok(None);
    }
    let exit_id = if preload_only {
        raw_exit - 100
    } else {
        raw_exit
    };
    // USA 3873A8 seeds a0 = 1; a failed candidate clears it (387410), and the
    // next row for another exit then ends the scan with no transition (387420).
    let mut skip_other_exits = true;
    for (record_index, record) in records.iter().enumerate() {
        if record.exit_id != exit_id {
            if !skip_other_exits {
                return Ok(None);
            }
            continue;
        }
        let mut accepted = true;
        for check in record.conditions {
            if !condition(check)? {
                accepted = false;
                break;
            }
        }
        if !accepted {
            skip_other_exits = false;
            continue;
        }
        let stage = (record.destination != 0).then_some(StageDestination {
            map: record.destination,
            entrance: record.entrance,
            preload_only,
        });
        let action = if preload_only {
            ExitAction::PreloadOnly
        } else if record.script != 0 {
            ExitAction::RunMapScript(record.script)
        } else {
            ExitAction::RequestTravel
        };
        return Ok(Some(SelectedExit {
            record_index,
            exit_id,
            stage,
            action,
        }));
    }
    Ok(None)
}

#[cfg(test)]
#[path = "../tests/unit/field_transition/tests.rs"]
mod tests;
