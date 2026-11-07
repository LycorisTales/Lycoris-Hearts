use crate::animation_colour::{ControllerInterface, ControllerTarget, ModelColourState};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct PublicationFlags91(u8);

impl Default for PublicationFlags91 {
    fn default() -> Self {
        Self(0x03)
    }
}

impl PublicationFlags91 {
    pub(crate) fn raw(self) -> u8 {
        self.0
    }

    pub(crate) fn clear_root_only_on_switch(&mut self) {
        self.0 &= !0x04;
    }

    pub(crate) fn clear_clone_bits(&mut self) {
        self.0 &= !0x03;
    }

    pub(crate) fn set_move_reflect(&mut self, enabled: bool) {
        self.0 = (self.0 & !3) | u8::from(enabled) | 2;
    }

    pub(crate) fn action(self, live_counter: f32, saved_f23: f32) -> PublicationAction {
        if self.0 & 0x04 == 0 {
            PublicationAction::FullList {
                frame: live_counter,
            }
        } else if live_counter < 0.0 {
            PublicationAction::Skip
        } else {
            PublicationAction::RootOnly { frame: saved_f23 }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) enum PublicationAction {
    FullList {
        frame: f32,
    },
    /// Negative bit2 arm skips controller evaluation and both root folds.
    Skip,

    RootOnly {
        frame: f32,
    },
}

pub(crate) type RootEntry = (usize, usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) enum RootEntryError {
    MetadataUnavailable,
    EntryOutsideMetadata,
    InterfaceUnqualified,
    Type36RequiresNativeDispatch,
    Storage,
}

pub(crate) fn root_only_entries(
    model: &ModelColourState,
    controller_nonnegative_applied: bool,
) -> Result<Vec<RootEntry>, RootEntryError> {
    let entries = model
        .main_entries
        .as_deref()
        .ok_or(RootEntryError::MetadataUnavailable)?;
    let tracks = model
        .main_tracks
        .as_deref()
        .ok_or(RootEntryError::MetadataUnavailable)?;
    let mut selected = Vec::new();
    selected
        .try_reserve(entries.len())
        .map_err(|_| RootEntryError::Storage)?;
    for entry in entries {
        if entry.target != ControllerTarget::Differential {
            continue;
        }
        if entry.interface == ControllerInterface::Unqualified {
            return Err(RootEntryError::InterfaceUnqualified);
        }
        if entry.interface == ControllerInterface::Absent {
            continue;
        }
        let channel = tracks
            .get(entry.track)
            .and_then(|track| track.channels.get(entry.channel))
            .ok_or(RootEntryError::EntryOutsideMetadata)?;

        if matches!(channel.type_id, 28 | 29) {
            continue;
        }
        if channel.type_id == 36 {
            return Err(RootEntryError::Type36RequiresNativeDispatch);
        }
        if channel.per_object_flag != 0 && controller_nonnegative_applied {
            continue;
        }
        selected.push((entry.track, entry.channel));
    }
    Ok(selected)
}

#[cfg(test)]
#[path = "../tests/unit/animation_publication/tests.rs"]
mod tests;

fn final_values_from_tracks(
    sampled: &crate::animation_driver::ActorPose,
    tracks: impl IntoIterator<Item = usize>,
) -> (Option<[f32; 3]>, Option<[f32; 4]>) {
    let (mut position, mut rotation) = (None, None);
    for track in tracks {
        if let Some(row) = sampled.row(track) {
            if let Some(value) = row.position {
                position = Some(value);
            }
            if let Some(value) = row.rotation {
                rotation = Some(value);
            }
        }
    }
    (position, rotation)
}

pub(crate) fn final_root_proxy_values(
    sampled: &crate::animation_driver::ActorPose,
    entries: &[(usize, usize)],
) -> (Option<[f32; 3]>, Option<[f32; 4]>) {
    final_values_from_tracks(sampled, entries.iter().map(|&(track, _)| track))
}

pub(crate) fn final_full_list_proxy_values(
    sampled: &crate::animation_driver::ActorPose,
    model: &ModelColourState,
) -> Option<(Option<[f32; 3]>, Option<[f32; 4]>)> {
    let entries = model.main_entries.as_deref()?;
    Some(final_values_from_tracks(
        sampled,
        entries
            .iter()
            .filter(|entry| {
                entry.target == ControllerTarget::Differential
                    && entry.interface == ControllerInterface::Present
            })
            .map(|entry| entry.track),
    ))
}

pub(crate) fn write_proxy_values(
    persistent: &mut crate::animation_driver::ActorPose,
    values: (Option<[f32; 3]>, Option<[f32; 4]>),
    position_track: Option<usize>,
    rotation_track: Option<usize>,
) {
    let (position, rotation) = values;
    if let Some(track) = position_track
        && let Some(position) = position
        && let Some(row) = persistent.row_mut(track)
    {
        row.position = Some(position);
    }
    if let Some(track) = rotation_track
        && let Some(rotation) = rotation
        && let Some(row) = persistent.row_mut(track)
    {
        row.rotation = Some(rotation);
    }
}

pub(crate) fn merge_root_only_proxy(
    persistent: &mut crate::animation_driver::ActorPose,
    sparse: &crate::animation_driver::ActorPose,
    entries: &[(usize, usize)],
    position_track: Option<usize>,
    rotation_track: Option<usize>,
) {
    write_proxy_values(
        persistent,
        final_root_proxy_values(sparse, entries),
        position_track,
        rotation_track,
    );
}
#[cfg(test)]
#[path = "../tests/unit/animation_publication/proxy_merge_tests.rs"]
mod proxy_merge_tests;

#[cfg(test)]
#[path = "../tests/unit/animation_publication/helpers.rs"]
mod test_helpers;
