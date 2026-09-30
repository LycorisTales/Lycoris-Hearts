use super::*;
use std::borrow::Cow;

#[test]
fn prepared_section_queries_sample_actual_controller_and_keep_wrap() -> io::Result<()> {
    let channel = fas::Channel {
        offset: 0,
        raw_out_of_range: [0, 0],
        axis: 0,
        slot: 10,
        type_id: 0,
        key_count: 2,
        size: 32,
        per_object_flag: 0,
        parameter_kind: 0,
        unknown_0e: [0; 2],
        class: Some(fas::ControllerClass::FloatLinear),
        parameter: Cow::Borrowed(&[]),
        keys: fas::Keys::Float(vec![
            fas::FloatKey {
                time: 0.0,
                value: 0.0,
                tangent_in: None,
                tangent_out: None,
            },
            fas::FloatKey {
                time: 10.0,
                value: 2.0,
                tangent_in: None,
                tangent_out: None,
            },
        ]),
        spare: Cow::Borrowed(&[]),
        data: Cow::Borrowed(&[]),
    };
    let animation = fas::Animation {
        header_offset: 0,
        track_count: 1,
        controller_count: 1,
        version: fas::HFAS_VERSION,
        duration: 10.0,
        flags: [0; 2],
        header_unknown: [0; 14],
        track_offsets: vec![0],
        tracks: vec![fas::Track {
            offset: 0,
            name: Cow::Borrowed(b"TitleSignalDummy\0"),
            flags: 0,
            channel_count: 1,
            unknown_16: 0,
            name_hash: 0,
            unknown_1c: 0,
            channels: vec![channel],
        }],
    };
    let animation = fas::OwnedAnimation::try_from_animation(animation, 1024 * 1024)?
        .ok_or_else(|| io::Error::other("fixture exceeds ownership allowance"))?;
    let mut scratch = lycoris_assets::animation::Scratch::new();
    scratch.prepare(animation.animation())?;
    let mut sections = Sections {
        animation: animation.into(),
        scratch,
    };
    assert_eq!(sections.sample(b"TitleSignalDummy", 5.0)?, Some(1.0));
    assert_eq!(
        sections.sample(b"TitleSignalDummy\0padding", 10.0)?,
        Some(2.0)
    );
    assert_eq!(sections.sample(b"TitleSignalDummy", 20.0)?, Some(2.0));
    assert_eq!(sections.sample(b"missing", 5.0)?, None);
    assert_eq!(
        sections
            .sample(b"TitleSignalDummy", f32::NAN)
            .err()
            .map(|e| e.kind()),
        Some(io::ErrorKind::InvalidInput)
    );
    Ok(())
}
