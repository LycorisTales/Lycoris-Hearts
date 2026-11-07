use super::PoseSnapshot;
use crate::animation_colour::{ColourControllerTrack, ControllerInterface, ModelColourState};
use std::io;

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum CapturedEntryStamp {
    Scalar(f32),
    Vector([f32; 3]),
}

impl PoseSnapshot {
    pub fn capture_stamps(&self) -> Option<&[Vec<Option<CapturedEntryStamp>>]> {
        self.capture_stamps.as_deref()
    }

    pub(super) fn prepare_capture_stamp_rows(
        &mut self,
        tracks: &[ColourControllerTrack],
    ) -> io::Result<()> {
        let same = self.capture_stamps.as_ref().is_some_and(|rows| {
            rows.len() == tracks.len()
                && rows
                    .iter()
                    .zip(tracks)
                    .all(|(row, track)| row.len() == track.channels.len())
        });
        if same {
            if let Some(rows) = &mut self.capture_stamps {
                for row in rows {
                    row.fill(None);
                }
            }
            return Ok(());
        }
        let mut rows = Vec::new();
        rows.try_reserve_exact(tracks.len())
            .map_err(io::Error::other)?;
        for track in tracks {
            let mut row = Vec::new();
            row.try_reserve_exact(track.channels.len())
                .map_err(io::Error::other)?;
            row.resize(track.channels.len(), None);
            rows.push(row);
        }
        self.capture_stamps = Some(rows);
        Ok(())
    }

    /// Set one source-qualified value. The row is the incoming controller
    /// entry, not the source animation's similarly named track.
    pub fn set_capture_stamp(
        &mut self,
        track: usize,
        channel: usize,
        stamp: CapturedEntryStamp,
    ) -> io::Result<()> {
        let cell = self
            .capture_stamps
            .as_mut()
            .and_then(|rows| rows.get_mut(track))
            .and_then(|row| row.get_mut(channel))
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "complement stamp outside controller entry layout",
                )
            })?;
        *cell = Some(stamp);
        Ok(())
    }

    pub fn freeze_renderer_stamps(
        &mut self,
        state: &ModelColourState,
        targets: &[Option<usize>],
    ) -> io::Result<()> {
        let entries = state
            .main_entries
            .as_ref()
            .ok_or_else(|| io::Error::other("missing complement controller entries"))?;
        let tracks = state
            .main_tracks
            .as_ref()
            .ok_or_else(|| io::Error::other("missing complement controller tracks"))?;
        if entries.len() != targets.len() {
            return Err(io::Error::other(
                "complement renderer entry/target count mismatch",
            ));
        }
        // Preflight every source before mutating retained rows. A later
        // unqualified colour target must not leave an earlier stamp frozen.
        for (entry, target) in entries.iter().zip(targets) {
            if entry.interface != ControllerInterface::Present {
                continue;
            }
            let Some(target) = *target else { continue };
            let channel = tracks
                .get(entry.track)
                .and_then(|track| track.channels.get(entry.channel))
                .ok_or_else(|| io::Error::other("complement renderer entry outside tracks"))?;
            if matches!(channel.type_id, 37..=44) {
                let value = state
                    .colour_value_for_node(target)
                    .map_err(io::Error::other)?;
                if matches!(channel.type_id, 40 | 41)
                    && usize::from(channel.axis & 0xf) >= value.len()
                {
                    return Err(io::Error::other("complement renderer axis outside quad"));
                }
                if self
                    .capture_stamps
                    .as_ref()
                    .and_then(|rows| rows.get(entry.track))
                    .and_then(|row| row.get(entry.channel))
                    .is_none()
                {
                    return Err(io::Error::other(
                        "complement renderer entry outside capture rows",
                    ));
                }
            }
        }
        for (entry, target) in entries.iter().zip(targets) {
            if entry.interface != ControllerInterface::Present {
                continue;
            }
            let Some(target) = *target else {
                continue;
            };
            let channel = tracks
                .get(entry.track)
                .and_then(|track| track.channels.get(entry.channel))
                .ok_or_else(|| io::Error::other("complement renderer entry outside tracks"))?;
            let stamp = match channel.type_id {
                37..=39 => {
                    let value = state
                        .colour_value_for_node(target)
                        .map_err(io::Error::other)?;
                    Some(CapturedEntryStamp::Vector([value[0], value[1], value[2]]))
                }
                40 | 41 => {
                    let axis = usize::from(channel.axis & 0xf);
                    let value = state
                        .colour_value_for_node(target)
                        .map_err(io::Error::other)?;
                    Some(CapturedEntryStamp::Scalar(*value.get(axis).ok_or_else(
                        || io::Error::other("complement renderer axis outside quad"),
                    )?))
                }
                42..=44 => {
                    let value = state
                        .colour_value_for_node(target)
                        .map_err(io::Error::other)?;
                    Some(CapturedEntryStamp::Scalar(value[3]))
                }
                _ => None,
            };
            if let Some(stamp) = stamp {
                self.set_capture_stamp(entry.track, entry.channel, stamp)?;
            }
        }
        Ok(())
    }

    pub(super) fn fold_capture_stamp_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(u32::from(self.capture_stamps.is_some()));
        if let Some(rows) = &self.capture_stamps {
            fold(rows.len() as u32);
            for row in rows {
                fold(row.len() as u32);
                for stamp in row {
                    match stamp {
                        None => fold(0),
                        Some(CapturedEntryStamp::Scalar(value)) => {
                            fold(1);
                            fold(value.to_bits());
                        }
                        Some(CapturedEntryStamp::Vector(value)) => {
                            fold(2);
                            for lane in value {
                                fold(lane.to_bits());
                            }
                        }
                    }
                }
            }
        }
    }

    pub(super) fn capture_stamps_retained_bytes(&self) -> usize {
        self.capture_stamps.as_ref().map_or(0, |rows| {
            rows.capacity() * std::mem::size_of::<Vec<Option<CapturedEntryStamp>>>()
                + rows
                    .iter()
                    .map(|row| row.capacity() * std::mem::size_of::<Option<CapturedEntryStamp>>())
                    .sum::<usize>()
        })
    }
}

#[cfg(test)]
#[path = "../../tests/unit/animation_driver/complement_capture/tests.rs"]
mod tests;
