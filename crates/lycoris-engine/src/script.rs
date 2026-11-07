use lycoris_formats::evd::{
    ENTRY_OFFSET, Instruction, MarkerEntry, MarkerWalk, MarkerWalkEnd, Script,
};
use std::io;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Cursor(pub Option<usize>);

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum EntryDiagnostic {
    NoMarkerAtOrBelow {
        schedule_percent: f32,
        /// Table entries whose command word the walk read before stopping.
        markers_examined: usize,
        /// The kind-2 entry above the float that stopped the walk, when the
        /// walk stopped that way rather than running out of table.
        stopped_at: Option<MarkerEntry>,
    },
}

/// Where a freshly started script begins, and why.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ScriptEntry {
    pub cursor: Cursor,
    pub walk: MarkerWalk,
    pub diagnostic: Option<EntryDiagnostic>,
}

pub fn entry(script: &Script<'_>, schedule_percent: f32) -> io::Result<ScriptEntry> {
    let walk = script.entry_walk(schedule_percent)?;
    let diagnostic = walk
        .walked_without_match()
        .then_some(EntryDiagnostic::NoMarkerAtOrBelow {
            schedule_percent,
            markers_examined: walk.examined,
            stopped_at: match walk.end {
                MarkerWalkEnd::Exceeded(entry) => Some(entry),
                MarkerWalkEnd::NotWalked | MarkerWalkEnd::TableExhausted => None,
            },
        });
    debug_assert!(walk.entry >= ENTRY_OFFSET);
    Ok(ScriptEntry {
        cursor: Cursor(Some(walk.entry)),
        walk,
        diagnostic,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum StepEnd {
    Yielded,
    Stopped,
    BudgetExhausted,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StepReport {
    pub executed: usize,
    pub end: StepEnd,
}

/// Invoke handlers in order, with cursor already advanced past the header.
/// Raw signed handler results: <=0 ordinary advance,1 stop this call,2 force
/// continuation,other positive results preserve cursor and obey header bit31.
/// Budget/cancellation are host boundaries, never successful simulated yields.
/// On error, prior world/cursor writes remain; caller must halt the session.
pub fn step(
    script: &Script<'_>,
    cursor: &mut Cursor,
    command_budget: usize,
    mut cancelled: impl FnMut() -> bool,
    mut dispatch: impl FnMut(&Instruction<'_>, &mut Cursor) -> io::Result<i32>,
) -> io::Result<StepReport> {
    if cursor.0.is_none() {
        return Ok(StepReport {
            executed: 0,
            end: StepEnd::Stopped,
        });
    }
    for executed in 0..command_budget {
        if cancelled() {
            return Ok(StepReport {
                executed,
                end: StepEnd::Cancelled,
            });
        }
        let offset = cursor.0.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "script handler continued with a null cursor",
            )
        })?;
        let instruction = script.instruction(offset).map_err(|error| {
            io::Error::new(error.kind(), format!("EVD byte {offset:#x}: {error}"))
        })?;
        cursor.0 = Some(offset + 4);
        let result = dispatch(&instruction, cursor).map_err(|error| {
            io::Error::new(
                error.kind(),
                format!(
                    "EVD byte {offset:#x} opcode {:#04x}: {error}",
                    instruction.opcode()
                ),
            )
        })?;
        let report = |end| StepReport {
            executed: executed + 1,
            end,
        };
        if result <= 0 {
            let Some(current) = cursor.0 else {
                return Ok(report(StepEnd::Stopped));
            };
            if instruction.opcode() < 0xf0 {
                cursor.0 = Some(current.checked_add(instruction.operands.len()).ok_or_else(
                    || io::Error::new(io::ErrorKind::InvalidData, "script cursor overflow"),
                )?);
            }
        } else if result == 1 {
            return Ok(report(StepEnd::Yielded));
        }
        if result != 2 && !instruction.keep_going() {
            return Ok(report(StepEnd::Yielded));
        }
    }
    Ok(StepReport {
        executed: command_budget,
        end: StepEnd::BudgetExhausted,
    })
}
