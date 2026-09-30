use lycoris_assets::shadow::{ColourRateUpdate, HeightFade, colour_rate, prepare_colour_rate};
use lycoris_formats::ssf::VolumeShadowParameters;
use std::io;

const RATE_CONSTANT: f32 = 0.01;

const THRESHOLD: f32 = 0.001;
/// Live colour rate recorded in `500_13_jacksreadyatlast`.
const RECORDED_RATE: f32 = 0.653_01;

fn value(rate: Option<f32>) -> io::Result<f32> {
    rate.ok_or_else(|| io::Error::other("colour rate suppressed"))
}

/// Model 1209's authored volume parameters, as decoded by the workspace SSF
/// reader.
fn authored_1209() -> VolumeShadowParameters {
    VolumeShadowParameters {
        caster_node: 91,
        flag_91: true,
        height_fade_enabled: false,
        max_shadows: 3,
        projection_mode: 2,
        parameter_98: 2.0,
        plane: [0.0, 1.0, 0.0, 0.0],
        colour_scale: 100.0,
        height_fade_scale: 50.0,
        colour_rgb: [19, 51, 43],
    }
}

/// Claim: the authored scale and the shared rate are live inputs read from the
/// records, multiplied in the engine's order, and the cap is applied last.
#[test]
fn shadow_colour_rate_order() -> std::io::Result<()> {
    assert_eq!(RATE_CONSTANT.to_bits(), 0x3c23_d70a);
    assert_eq!(THRESHOLD.to_bits(), 0x3a83_126f);

    // 0.01 * 100.0 * (0.653010 * 1.0) reproduces the recorded live rate.
    let live = value(colour_rate(RECORDED_RATE, 1.0, 100.0, None)?)?;
    assert!((live - RECORDED_RATE).abs() < 1e-6);

    // The authored scale is an input, not the hardcoded 100.0 of `choose`.
    let stove = value(colour_rate(RECORDED_RATE, 1.0, 70.0, None)?)?;
    let world = value(colour_rate(RECORDED_RATE, 1.0, 50.0, None)?)?;
    assert!((stove - 0.457_107).abs() < 1e-6);
    assert!((world - 0.326_505).abs() < 1e-6);
    assert!(stove < live && world < stove);

    // The shared rate (`+0x840`, `f21`) is an input, not the hardcoded 1.0.
    let halved = value(colour_rate(RECORDED_RATE, 0.5, 100.0, None)?)?;
    assert!((halved - world).abs() < 1e-6);

    // `min.s` is last: a rate above one is capped, not rejected.
    assert_eq!(colour_rate(2.0, 1.0, 100.0, None)?, Some(1.0));
    // A nonpositive product returns before the fade block.
    assert_eq!(colour_rate(0.0, 1.0, 100.0, None)?, None);
    assert_eq!(colour_rate(-1.0, 1.0, 100.0, None)?, None);

    let mut parameters = authored_1209();
    parameters.flag_91 = false;
    assert_eq!(
        prepare_colour_rate(&parameters, RECORDED_RATE, 1.0, [0., -1., 0., 0.], [0.; 3])?,
        ColourRateUpdate::Preserve
    );
    parameters.flag_91 = true;
    let update = prepare_colour_rate(&parameters, RECORDED_RATE, 1.0, [0., -1., 0., 0.], [0.; 3])?;
    match update {
        ColourRateUpdate::Set(rate) => assert!((rate - RECORDED_RATE).abs() < 1e-6),
        other => return Err(io::Error::other(format!("unexpected update {other:?}"))),
    }

    Ok(())
}

#[test]
fn shadow_colour_rate_squared_normal_fade() -> std::io::Result<()> {
    let unit = HeightFade {
        plane: [0., -1., 0., 0.],
        shadow_world_position: [0., 2000., 0.],
        scale: 5.0,
    };
    let doubled = HeightFade {
        plane: [0., -2., 0., 0.],
        ..unit
    };

    let faded = value(colour_rate(RECORDED_RATE, 1.0, 100.0, Some(unit))?)?;
    assert!((faded - 0.065_301).abs() < 1e-7);
    // squared = 4, plane value = -4000, height = 16000, term = 80000,
    // divisor = 80.
    let quartered = value(colour_rate(RECORDED_RATE, 1.0, 100.0, Some(doubled))?)?;
    assert!((quartered - 0.008_162_625).abs() < 1e-8);
    assert!((faded / quartered - 8.0).abs() < 1e-4);

    // A divisor of one or less does not divide (`c.le.s f10, f1`, f1 = 1.0).
    let weak = HeightFade { scale: 0.0, ..unit };
    let undivided = value(colour_rate(RECORDED_RATE, 1.0, 100.0, Some(weak))?)?;
    assert!((undivided - RECORDED_RATE).abs() < 1e-6);
    // A point behind the plane gives a negative term, so no division either.
    let behind = HeightFade {
        shadow_world_position: [0., -2000., 0.],
        ..unit
    };
    assert!(
        (value(colour_rate(RECORDED_RATE, 1.0, 100.0, Some(behind))?)? - RECORDED_RATE).abs()
            < 1e-6
    );

    // The fade runs before the cap: 2.0 / 10 = 0.2, not min(2.0, 1.0) / 10.
    let over = value(colour_rate(2.0, 1.0, 100.0, Some(unit))?)?;
    assert!((over - 0.2).abs() < 1e-6);

    // The fade runs before the rejection, and can push a live rate under it.
    let strong = HeightFade {
        scale: 1000.0,
        ..unit
    };
    assert_eq!(colour_rate(1.4, 1.0, 100.0, Some(strong))?, None);

    Ok(())
}

#[test]
fn shadow_colour_rate_inclusive_rejection() -> std::io::Result<()> {
    let boundary = colour_rate(0.1, 1.0, 1.0, None)?;
    assert_eq!(boundary, None);
    // The next representable weight above lands one ulp over the threshold.
    let above = value(colour_rate(f32::from_bits(0x3dcc_cccf), 1.0, 1.0, None)?)?;
    assert_eq!(above.to_bits(), 0x3a83_1270);
    assert!(above > THRESHOLD);
    Ok(())
}

#[test]
fn cap_before_rejection() -> std::io::Result<()> {
    use lycoris_assets::shadow::{CandidateLight, select_lights};

    let candidate = |weight| CandidateLight {
        casts_shadow: true,
        require_above: false,
        world_y: 0.,
        weight,
    };
    // Map 6's two casting TGIL weights plus a third, weaker caster.
    let lights = [candidate(1.4), candidate(0.5), candidate(0.05)];

    // Truncation first: exactly min(count, limit) indices survive, and the rate
    // of the excluded light is never computed. Evaluating first and capping
    // afterwards would have computed three rates.
    let selected = select_lights(&lights, 0., 2, 4)?;
    assert_eq!(selected, [0, 1]);
    let mut evaluated = Vec::new();
    let mut submitted = Vec::new();
    for &index in &selected {
        evaluated.push(index);
        if colour_rate(lights[index].weight, 1.0, 100.0, None)?.is_some() {
            submitted.push(index);
        }
    }
    assert_eq!(evaluated, [0, 1]);
    assert_eq!(submitted, [0, 1]);

    // A suppressed survivor keeps its slot. Each selected light prepares its own
    // plane, so the stronger light can be the one the height fade suppresses.
    let fades = [
        Some(HeightFade {
            plane: [0., -1., 0., 0.],
            shadow_world_position: [0., 2000., 0.],
            scale: 1000.0,
        }),
        None,
    ];
    let capped = select_lights(&lights, 0., 1, 4)?;
    assert_eq!(capped, [0]);
    let mut computed = Vec::new();
    let mut kept = Vec::new();
    for &index in &capped {
        computed.push(index);
        if colour_rate(lights[index].weight, 1.0, 100.0, fades[index])?.is_some() {
            kept.push(index);
        }
    }
    // Index 0 consumed the only slot and was then suppressed; index 1 was never
    // evaluated and is not promoted, so this object submits nothing.
    assert_eq!(computed, [0]);
    assert!(kept.is_empty());
    // The legacy `continue` spelling would have reached index 1, whose rate
    // survives, and submitted it instead.
    assert!(colour_rate(lights[1].weight, 1.0, 100.0, fades[1])?.is_some());

    // The single caller in shadow.rs performs the same order: truncate, then
    // evaluate each survivor once, keeping a suppressed survivor's slot.
    use lycoris_assets::shadow::{ColourRateUpdate, ShadowSubmission, prepare_shadow_submissions};
    use lycoris_formats::ssf::VolumeShadowParameters;
    let parameters = VolumeShadowParameters {
        caster_node: 0,
        flag_91: true,
        height_fade_enabled: true,
        max_shadows: 4,
        projection_mode: 0,
        parameter_98: 0.,
        plane: [0., -1., 0., 0.],
        colour_scale: 100.0,
        height_fade_scale: 1000.0,
        colour_rgb: [0; 3],
    };
    let mut asked = Vec::new();
    let submissions = prepare_shadow_submissions(&lights, 0., 1, 4, 1.0, &parameters, |index| {
        asked.push(index);
        Ok(([0., -1., 0., 0.], [0., 2000., 0.]))
    })?;
    assert_eq!(asked, [0]);
    assert_eq!(
        submissions,
        [ShadowSubmission {
            light_index: 0,
            update: ColourRateUpdate::Suppress
        }]
    );

    Ok(())
}
