//! Cache-only admission for background controller phases. Sources are parsed
//! during map preparation; numeric sampling never opens or decodes an archive.
use lycoris_assets::animation::{self, PoseKind, Scratch};
use lycoris_engine::world::background_global::EnvironmentPhases;
use lycoris_formats::fas::{self, OwnedAnimation};
use std::{io, sync::Arc};

#[derive(Debug, Clone)]
pub(crate) struct PhaseConsumers {
    animation: Option<Arc<OwnedAnimation>>,
    flare_glare: bool,
}
impl PhaseConsumers {
    pub(crate) fn prepare(bytes: Option<&[u8]>) -> io::Result<Self> {
        let Some(bytes) = bytes else {
            return Ok(Self {
                animation: None,
                flare_glare: false,
            });
        };
        let parsed = match fas::parse(bytes, crate::SEGMENT_LIMIT, fas::Limits::default()) {
            Ok(Some(parsed)) => parsed,
            // Same native optional-SAF rejection as existing map controllers.
            Ok(None) | Err(_) => {
                return Ok(Self {
                    animation: None,
                    flare_glare: false,
                });
            }
        };
        let flare_glare = parsed.tracks.iter().any(|track| {
            let name = track.name_bytes();
            name.starts_with(b"LFlare") || name.starts_with(b"LGlare")
        });
        let owned = OwnedAnimation::try_from_animation(parsed, 32 * 1024 * 1024)?
            .ok_or_else(|| unsupported("background controller retention exceeds 32 MiB"))?;
        Ok(Self {
            animation: Some(Arc::new(owned)),
            flare_glare,
        })
    }
    pub(crate) fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>() + self.animation.as_ref().map_or(0, |a| a.retained_bytes())
    }
    pub(crate) fn validate(
        &self,
        phases: EnvironmentPhases,
        phase_changes: bool,
    ) -> io::Result<()> {
        if [
            phases.background,
            phases.ambient,
            phases.flare_glare,
            phases.fog_distance,
        ]
        .iter()
        .any(|f| !f.is_finite())
            || phases.fog_colour_controls.is_some_and(|f| !f.is_finite())
        {
            return Err(unsupported("background controller phase is nonfinite"));
        }
        if phase_changes && self.flare_glare {
            return Err(unsupported(
                "background offset reaches an unqualified flare/glare renderer",
            ));
        }
        let Some(owned) = &self.animation else {
            return Ok(());
        };
        let animation = owned.animation();
        let mut scratch = Scratch::new();
        scratch.prepare(animation)?;
        for track in &animation.tracks {
            for channel in &track.channels {
                let frame = match animation::pose_kind(channel) {
                    PoseKind::AmbientColour | PoseKind::AmbientLane(_) => Some(phases.ambient),
                    _ if track.name_bytes().starts_with(b"WLD_") => Some(phases.background),
                    _ => None,
                };
                // Reader rejection attaches no numeric controller. Link/look-at
                // controllers are admitted by their existing independent owner.
                if let Some(frame) = frame
                    && channel.type_id != 36
                    && !matches!(
                        &channel.keys,
                        fas::Keys::Undecoded | fas::Keys::Named(_) | fas::Keys::LookAt(_)
                    )
                {
                    match animation::try_sample_channel(channel, frame, &mut scratch) {
                        Ok(_)
                        | Err(animation::SampleError::Refused(
                            animation::Refusal::NoKeys | animation::Refusal::NonNumeric,
                        )) => {}
                        Err(error) => return Err(error.into()),
                    }
                }
                if channel.slot == 0xe2
                    && channel.axis & 0x0f == 0
                    && track.name_bytes() == b"FogColor"
                {
                    animation::sample_vector_channel_fog_profile(
                        channel,
                        phases.fog_colour_controls.ok_or_else(|| unsupported(
                            "RBAD GetPlayingAnimationFrame(0) owner is unavailable for FogColor",
                        ))?,
                    )
                    .map_err(io::Error::from)?;
                }
                if channel.axis & 0x0f == 0
                    && ((channel.slot == 0xe5 && track.name_bytes() == b"FogNear")
                        || (channel.slot == 0xe4 && track.name_bytes() == b"FogFar"))
                {
                    let frame = phases.fog_colour_controls.ok_or_else(|| unsupported(
                        "RBAD GetPlayingAnimationFrame(0) owner is unavailable for fog controls",
                    ))?;
                    animation::sample_channel(channel, frame, &mut scratch)?;
                }
            }
        }
        Ok(())
    }
}
fn unsupported(reason: &str) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, reason)
}
