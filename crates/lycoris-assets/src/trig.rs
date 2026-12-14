//! Ordered trigonometric lanes shared with the animation and movement controllers.
use lycoris_core::r5900;
use std::io;

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "unsupported trigonometry range reduction",
    )
}

pub fn zero_sincos() -> [f32; 2] {
    r5900::sincos_lanes(0., true).unwrap_or([1., 0.])
}

pub fn fast_cos(angle: f32) -> io::Result<f32> {
    if !angle.is_finite() {
        return Err(invalid());
    }
    r5900::sine_lane(
        r5900::vector::sub(std::f32::consts::FRAC_PI_2, angle),
        false,
    )
    .ok_or_else(invalid)
}

pub fn fast_sincos(angle: f32) -> io::Result<[f32; 2]> {
    r5900::sincos_lanes(angle, false).ok_or_else(invalid)
}

pub fn precious_sincos(angle: f32) -> io::Result<[f32; 2]> {
    r5900::sincos_lanes(angle, true).ok_or_else(invalid)
}
