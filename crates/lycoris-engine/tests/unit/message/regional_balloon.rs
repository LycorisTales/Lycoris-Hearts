use super::*;
use crate::message::{
    BalloonKind, FixedPitch,
    layout::{DrawKind, glyph_box},
};
use lycoris_core::GameBuild;

#[test]
fn idle_dialogue_cleanup_does_not_lower_an_event_obi_or_stop_its_voice() {
    struct Voice(usize);
    impl VoiceSink for Voice {
        fn stop_voice(&mut self) {
            self.0 += 1;
        }
    }
    let mut talk = TalkRuntime::default();
    let mut voice = Voice(0);
    talk.rmf_exit(&mut voice);
    assert_eq!(voice.0, 0);
    assert!(talk.events().is_empty());
}

#[test]
fn japanese_choice_lines_use_square_glyphs_and_independent_centers() -> io::Result<()> {
    let mut raw = Vec::new();
    raw.extend_from_slice(&1_u32.to_le_bytes());
    raw.extend_from_slice(&0_u32.to_le_bytes());
    for word in [0x0010_u16, 0x0011, 0x000a, 0x0012, 0, 0x0013, 0] {
        raw.extend_from_slice(&word.to_le_bytes());
    }
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), 128)?;
    let mut runtime = TalkRuntime::new(TalkConfig {
        build: GameBuild::Japan,
        ..TalkConfig::default()
    });
    runtime
        .balloon
        .open(BalloonKind::Balloon, 0, 0, 0, 2, Vec::new(), &raw, 8, 0);
    runtime.lay_balloon_options(&packet, &FixedPitch);
    let options = runtime.balloon_options();
    assert_eq!(options.len(), 2);
    let first = &options[0];
    assert_eq!(first.lines.len(), 2);
    assert_eq!((first.lines[0].x, first.lines[0].y), (-15, -85));
    assert_eq!((first.lines[1].x, first.lines[1].y), (-3, -61));
    assert_eq!((options[1].lines[0].x, options[1].lines[0].y), (26, 37));
    for glyph in options
        .iter()
        .flat_map(|page| &page.lines)
        .flat_map(|line| &line.glyphs)
    {
        if glyph.kind == DrawKind::Glyph {
            assert_eq!(glyph_box(glyph.dimensions), [24, 24]);
        }
    }
    Ok(())
}
