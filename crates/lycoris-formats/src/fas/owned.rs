//! Optional ownership of an already accepted FAS parse; no second decoder.
use super::{Animation, Channel, Cow, Keys, LookAtBlock, NamedKey, Track};
use std::{io, mem::size_of};

/// A parsed clip with no borrowed source spans. Numeric keys move unchanged.
/// The caller owns the original clip identity and aggregate cache allowance.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct OwnedAnimation {
    animation: Animation<'static>,
    retained_bytes: usize,
}

impl OwnedAnimation {
    /// Convert only within the caller's remaining aggregate allowance. None is
    /// a retention deferral, not a parser refusal. Allocation errors likewise
    /// permit callers to retain their original bytes and parse at use time.
    pub fn try_from_animation(
        animation: Animation<'_>,
        max_bytes: usize,
    ) -> io::Result<Option<Self>> {
        let planned = charged_bytes(&animation, true);
        if planned == usize::MAX || planned > max_bytes {
            return Ok(None);
        }
        let mut tracks = reserved(animation.tracks.len())?;
        for track in animation.tracks {
            let mut channels = reserved(track.channels.len())?;
            for channel in track.channels {
                channels.push(Channel {
                    parameter: own(channel.parameter)?,
                    keys: own_keys(channel.keys)?,
                    spare: own(channel.spare)?,
                    data: own(channel.data)?,
                    ..channel
                });
            }
            tracks.push(Track {
                name: own(track.name)?,
                channels,
                ..track
            });
        }
        let animation = Animation {
            tracks,
            ..animation
        };
        let retained_bytes = charged_bytes(&animation, false);
        // An allocator may grant more capacity than requested. Charge that
        // actual capacity and defer rather than exceed the aggregate allowance.
        if retained_bytes == usize::MAX || retained_bytes > max_bytes {
            return Ok(None);
        }
        Ok(Some(Self {
            animation,
            retained_bytes,
        }))
    }

    pub fn animation(&self) -> &Animation<'_> {
        &self.animation
    }

    /// Includes this wrapper, all Vec capacities and owned byte-span capacities.
    /// Excludes the original source allocation, if a caller keeps it separately.
    pub fn retained_bytes(&self) -> usize {
        self.retained_bytes
    }
}

fn reserved<T>(count: usize) -> io::Result<Vec<T>> {
    let mut result = Vec::new();
    result.try_reserve_exact(count).map_err(io::Error::other)?;
    Ok(result)
}

fn own(bytes: Cow<'_, [u8]>) -> io::Result<Cow<'static, [u8]>> {
    match bytes {
        Cow::Owned(bytes) => Ok(Cow::Owned(bytes)),
        Cow::Borrowed(bytes) => {
            let mut result = reserved(bytes.len())?;
            result.extend_from_slice(bytes);
            Ok(Cow::Owned(result))
        }
    }
}

fn own_keys(keys: Keys<'_>) -> io::Result<Keys<'static>> {
    Ok(match keys {
        Keys::Vector(keys) => Keys::Vector(keys),
        Keys::Float(keys) => Keys::Float(keys),
        Keys::Quaternion(keys) => Keys::Quaternion(keys),
        Keys::Squad(keys) => Keys::Squad(keys),
        Keys::CompRot(keys) => Keys::CompRot(keys),
        Keys::LowCompRot(keys) => Keys::LowCompRot(keys),
        Keys::Named(keys) => {
            let mut result = reserved(keys.len())?;
            for key in keys {
                result.push(NamedKey {
                    name: own(key.name)?,
                    ..key
                });
            }
            Keys::Named(result)
        }
        Keys::LookAt(block) => Keys::LookAt(LookAtBlock {
            name: own(block.name)?,
            values: block.values,
        }),
        Keys::Undecoded => Keys::Undecoded,
    })
}

fn vector_bytes<T>(vector: &Vec<T>) -> usize {
    vector.capacity().saturating_mul(size_of::<T>())
}

// The enum representation is required to charge owned capacity rather than
// slice length, and to distinguish planned copies from bytes actually held.
#[allow(clippy::ptr_arg)]
fn span_bytes(span: &Cow<'_, [u8]>, planning: bool) -> usize {
    match span {
        Cow::Owned(bytes) => bytes.capacity(),
        Cow::Borrowed(bytes) if planning => bytes.len(),
        Cow::Borrowed(_) => 0,
    }
}

fn charged_bytes(animation: &Animation<'_>, planning: bool) -> usize {
    let mut total = size_of::<OwnedAnimation>()
        .saturating_add(vector_bytes(&animation.track_offsets))
        .saturating_add(vector_bytes(&animation.tracks));
    for track in &animation.tracks {
        total = total
            .saturating_add(span_bytes(&track.name, planning))
            .saturating_add(vector_bytes(&track.channels));
        for channel in &track.channels {
            total = total
                .saturating_add(span_bytes(&channel.parameter, planning))
                .saturating_add(span_bytes(&channel.spare, planning))
                .saturating_add(span_bytes(&channel.data, planning));
            let keys = match &channel.keys {
                Keys::Vector(keys) => vector_bytes(keys),
                Keys::Float(keys) => vector_bytes(keys),
                Keys::Quaternion(keys) => vector_bytes(keys),
                Keys::Squad(keys) => vector_bytes(keys),
                Keys::CompRot(keys) => vector_bytes(keys),
                Keys::LowCompRot(keys) => vector_bytes(keys),
                Keys::Named(keys) => keys.iter().fold(vector_bytes(keys), |sum, key| {
                    sum.saturating_add(span_bytes(&key.name, planning))
                }),
                Keys::LookAt(block) => span_bytes(&block.name, planning),
                Keys::Undecoded => 0,
            };
            total = total.saturating_add(keys);
        }
    }
    total
}
