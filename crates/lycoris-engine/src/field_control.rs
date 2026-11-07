#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FieldIntent {
    pub yaw: f32,
    /// Whether the native heading branch installs the requested yaw. Neutral
    /// input hard-writes the current posture instead of retaining an old turn.
    pub heading_requested: bool,

    pub motion: u8,
    /// Native selector passed as the variant group byte.
    pub group: u8,
    /// Animation playback multiplier, before hero skill adjustment.
    pub rate: f32,
}

/// Retail caller passes look.z in f12 and look.x in f13 to atan2f.
pub fn camera_base_yaw(look_x: f32, look_z: f32) -> f32 {
    let tau = f32::from_bits(0x40c90fdb);
    let mut yaw = (f32::from_bits(0x4096cbe4) - look_z.atan2(look_x)) % tau;
    if yaw < 0. {
        yaw += tau;
    }
    yaw
}

pub fn hero_speed_percent(configured: i32, flag0: bool, flag507: bool) -> i32 {
    if flag0 {
        100
    } else if flag507 {
        200
    } else if configured == 0 {
        120
    } else {
        configured.min(150)
    }
}

/// Inputs are the native processed analog polar values, camera-relative base
/// yaw and the two character option fields. Raw PS2 calibration belongs to pad.
pub fn select_intent(
    camera_yaw: f32,
    analog_angle: f32,
    analog_radius: f32,
    analog_present: bool,
    held: u16,
    option1: u8,
    option2: u8,
) -> FieldIntent {
    let radius = if analog_present { analog_radius } else { 0. };
    let mut result = FieldIntent {
        yaw: camera_yaw,
        heading_requested: true,
        motion: 2,
        group: 1,
        rate: 1.,
    };
    if radius > 15. {
        let mut upper = 82.;
        let mut lower = 50.;
        if option1 & 3 == 0 {
            upper = 90.;
        }
        if option2 & 3 == 0 {
            lower = upper;
        }
        result.yaw = analog_angle + (camera_yaw - f32::from_bits(0x3fc90fdb));
        if radius <= lower {
            result.rate = radius / lower;
            result.group = 0;
        } else if radius <= upper {
            result.group = 2;
        }
        return result;
    }
    // The retail switch explicitly accepts these eight D-pad combinations.
    let angle = match held & 0xf0 {
        0x10 => 0x40490fdb, // pi
        0x30 => 0x4016cbe4, // 3pi/4
        0x20 => 0x3fc90fdb, // pi/2
        0x60 => 0x3f490fdb, // pi/4
        0x40 => 0,
        0xc0 => 0x40afeddf, // 7pi/4
        0x80 => 0x4096cbe4, // 3pi/2
        0x90 => 0x407b53d1, // 5pi/4
        _ => {
            result.motion = 1;
            result.group = 0;
            result.heading_requested = false;
            return result;
        }
    };
    result.yaw = camera_yaw - f32::from_bits(angle);
    result
}

pub(crate) fn constrain_motion(
    intent: &mut FieldIntent,
    effect_2074: bool,
    flag334: bool,
    flag890: bool,
) {
    if effect_2074 {
        intent.group = 2;
    }
    if flag334 {
        intent.group = 0;
    }
    if intent.group == 0 && flag890 {
        intent.motion = 1;
    }
}

pub(crate) fn field_playback_rate(
    intent: FieldIntent,
    current_motion: u32,
    counter: f32,
    hero_percent: i32,
) -> f32 {
    let rate = if (2..=6).contains(&(current_motion & 0x00ff_ffff)) && counter >= 0.0 {
        intent.rate
    } else {
        1.0
    };
    if intent.motion == 2 && hero_percent != 100 {
        rate * (hero_percent as f32 * f32::from_bits(0x3c23d70a))
    } else {
        rate
    }
}

#[cfg(test)]
#[path = "../tests/unit/field_control/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "../tests/unit/field_control/retail_full_stick_tests.rs"]
mod retail_full_stick_tests;
