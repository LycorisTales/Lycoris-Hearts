use std::io;

use crate::{movement::PointOperand, trigger_entry::StandPose};

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) enum RoutePointResolution {
    Literal([f32; 3]),
    Stand { code: u32, position: [f32; 3] },
    MissingStand { code: u32 },
    UnownedStand { code: u32 },
}

impl RoutePointResolution {
    pub(super) fn position(self) -> [f32; 3] {
        match self {
            Self::Literal(position) | Self::Stand { position, .. } => position,
            Self::MissingStand { .. } | Self::UnownedStand { .. } => [0.0; 3],
        }
    }
}

/// The shared stand lookup's result, keeping unsupported sources distinct
/// from native `-1` results.
pub(super) enum StandLookup {
    Pose(StandPose),
    NativeMissing,
    Unowned,
}

/// Resolve one decoded point using the caller's live script slot and displayed
/// map through `World::stand_pose`. The callback runs only for a flagged point.
pub(super) fn resolve_route_point(
    point: &PointOperand,
    stand_lookup: impl FnOnce(u32) -> io::Result<StandLookup>,
) -> io::Result<RoutePointResolution> {
    if !point.stand_code {
        return Ok(RoutePointResolution::Literal([
            f32::from(point.x),
            f32::from(point.y),
            f32::from(point.z),
        ]));
    }
    let code = u32::from(point.x as u16);
    Ok(match stand_lookup(code)? {
        StandLookup::Pose(pose) => RoutePointResolution::Stand {
            code,
            position: pose.authored,
        },
        StandLookup::NativeMissing => RoutePointResolution::MissingStand { code },
        StandLookup::Unowned => RoutePointResolution::UnownedStand { code },
    })
}

#[cfg(test)]
#[path = "../../tests/unit/world/stand_routes/tests.rs"]
mod tests;

impl super::World {
    pub(super) fn route_battle_flag(
        &self,
        script_values: Option<&crate::interpreter::ScriptValueAccess<'_>>,
    ) -> Option<bool> {
        script_values
            .map(|values| values.flags().get(220))
            .or_else(|| {
                self.session_seed
                    .as_ref()
                    .map(|seed| seed.state.flags.get(220))
            })
    }

    pub(super) fn route_stand_unowned(
        &self,
        code: u32,
        script_values: Option<&crate::interpreter::ScriptValueAccess<'_>>,
    ) -> bool {
        match code {
            1000..=1009 | 1011 | 1013 => script_values.is_none(),
            1012 => self.route_battle_flag(script_values) != Some(false),
            _ => false,
        }
    }
}
