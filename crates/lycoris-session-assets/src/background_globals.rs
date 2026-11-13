//! Cache-only admission for background controller phases. Sources are parsed
//! during map preparation; numeric sampling never opens or decodes an archive.
use lycoris_assets::animation::{self, PoseKind, Scratch};
use lycoris_engine::world::{
    background_environment::{LightState, PreparedEnvironment},
    background_global::EnvironmentPhases,
};
use lycoris_formats::fas::{self, OwnedAnimation};
use std::{io, sync::Arc};

#[derive(Debug, Clone)]
pub(crate) struct PhaseConsumers {
    animation: Option<Arc<OwnedAnimation>>,
    flare_glare: bool,
    ambient_quad: Option<(usize, usize)>,
    environment: PreparedEnvironment,
}
impl PhaseConsumers {
    pub(crate) fn prepare(scene: Option<&[u8]>, bytes: Option<&[u8]>) -> io::Result<Self> {
        let mut environment = environment_seed(scene)?;
        let Some(bytes) = bytes else {
            return Ok(Self {
                animation: None,
                flare_glare: false,
                ambient_quad: None,
                environment,
            });
        };
        let parsed = match fas::parse(bytes, crate::SEGMENT_LIMIT, fas::Limits::default()) {
            Ok(Some(parsed)) => parsed,
            // The same optional-SAF rejection as existing map controllers.
            Ok(None) | Err(_) => {
                return Ok(Self {
                    animation: None,
                    flare_glare: false,
                    ambient_quad: None,
                    environment,
                });
            }
        };
        let flare_glare = parsed.tracks.iter().any(|track| {
            let name = track.name_bytes();
            name.starts_with(b"LFlare") || name.starts_with(b"LGlare")
        });
        environment.light_writer = flare_glare;
        let mut ambient_count = 0;
        let mut ambient_quad = None;
        for (ti, track) in parsed.tracks.iter().enumerate() {
            for (ci, channel) in track.channels.iter().enumerate() {
                if matches!(
                    animation::pose_kind(channel),
                    PoseKind::AmbientColour | PoseKind::AmbientLane(_)
                ) {
                    ambient_count += 1;
                    if track.name_bytes() == b"AmbientColor"
                        && channel.slot == 0xe0
                        && channel.axis & 0x0f == 0
                    {
                        ambient_quad = Some((ti, ci));
                    }
                }
            }
        }
        environment.ambient_writer = ambient_count != 0;
        // Qualify the single named writer. Multiple/partial ambient
        // lanes keep Picture's existing reader and a partial saved environment.
        if ambient_count != 1 {
            ambient_quad = None;
        }
        let owned = OwnedAnimation::try_from_animation(parsed, 32 * 1024 * 1024)?
            .ok_or_else(|| unsupported("background controller retention exceeds 32 MiB"))?;
        Ok(Self {
            animation: Some(Arc::new(owned)),
            flare_glare,
            ambient_quad,
            environment,
        })
    }
    pub(crate) fn environment(&self) -> PreparedEnvironment {
        self.environment
    }
    pub(crate) fn ambient_quad(&self, frame: f32) -> Option<[u32; 4]> {
        let (ti, ci) = self.ambient_quad?;
        let channel = self
            .animation
            .as_ref()?
            .animation()
            .tracks
            .get(ti)?
            .channels
            .get(ci)?;
        // Refusal means unqualified, not absent. The caller retains the
        // legacy RGB sampler and will report a partial saved environment if requested.
        animation::sample_vector_channel_ambient_quad_profile(channel, frame)
            .ok()
            .map(|quad| quad.map(f32::to_bits))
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

// Building the tree, opcode 4 lower-clamps only RGB. Opcodes 8/9 copy raw GF fields;
// their padding and flag order are not an ambient alpha or an RGB clamp.
fn environment_seed(scene: Option<&[u8]>) -> io::Result<PreparedEnvironment> {
    let mut environment = PreparedEnvironment {
        seed_rgb: None,
        ambient_writer: false,
        light_writer: false,
        glare_write: None,
        flare_write: None,
    };
    let Some(scene) = scene else {
        return Ok(environment);
    };
    for segment in lycoris_formats::chain::segments(scene, crate::SEGMENT_LIMIT)? {
        if segment.magic != *b"FSS\0" {
            continue;
        }
        let tree = lycoris_formats::ssf::parse(
            &segment,
            crate::SCENE_NODE_LIMIT,
            crate::SCENE_NODE_LIMIT,
        )?;
        for command in &tree.commands {
            match command.opcode {
                4 => {
                    let mut rgb = [0; 3];
                    for (lane, word) in rgb.iter_mut().enumerate() {
                        let bytes =
                            command.payload.get(lane * 4..lane * 4 + 4).ok_or_else(|| {
                                io::Error::new(
                                    io::ErrorKind::InvalidData,
                                    "truncated ambient record",
                                )
                            })?;
                        let value = f32::from_le_bytes(bytes.try_into().unwrap());
                        if !value.is_finite() {
                            return Err(unsupported("nonfinite ambient seed"));
                        }
                        *word = if value < 0.0 { 0 } else { value.to_bits() };
                    }
                    environment.seed_rgb = Some(rgb);
                }
                8 | 9 => {
                    let bytes = command.payload.get(..20).ok_or_else(|| {
                        io::Error::new(io::ErrorKind::InvalidData, "truncated glare/flare record")
                    })?;
                    // Payload byte 15 -> AF, byte 16 -> AE. Only these two
                    // flags are normalized; all other saved bits survive.
                    let state = LightState {
                        strength_a0: u32::from_le_bytes(bytes[..4].try_into().unwrap()),
                        falloff_a4: u32::from_le_bytes(bytes[4..8].try_into().unwrap()),
                        colour_a8: u32::from_le_bytes(bytes[8..12].try_into().unwrap()),
                        bytes_ac_af: [
                            bytes[12],
                            bytes[13],
                            u8::from(bytes[16] != 0),
                            u8::from(bytes[15] != 0),
                        ],
                    };
                    if command.opcode == 8 {
                        environment.glare_write = Some(state);
                    } else {
                        environment.flare_write = Some(state);
                    }
                }
                _ => {}
            }
        }
    }
    Ok(environment)
}
