use lycoris_engine::message::{
    AttachMode, Dimensions, FixedPitch, FontMetrics, MessagePacket, PageStyle, SpacingTable,
};
use lycoris_engine::world::EventAssets;
use lycoris_formats::font::{self, Font};
use lycoris_session_assets::SourceAssets;
use std::io;

const TOKEN_LIMIT: usize = 1 << 16;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

fn game_path() -> Option<std::path::PathBuf> {
    for key in ["LYCORIS_GAME_SOURCE", "LYCORIS_GAME_PATH"] {
        if let Some(value) = std::env::var_os(key) {
            let path = std::path::PathBuf::from(value);
            if path.exists() {
                return Some(path);
            }
        }
    }
    None
}

/// Every placed token of every page of one packet: `(page, x, y, advance,
/// word)`, in draw order.
fn page_positions(
    packet: &MessagePacket<'_>,
    metrics: &dyn lycoris_engine::message::GlyphMetrics,
) -> Vec<(usize, i32, i32, i32, u16)> {
    let mut out = Vec::new();
    for index in 0..packet.pages.len() {
        let Some(page) = packet.layout(index, [0, 0], metrics) else {
            continue;
        };
        for line in &page.lines {
            for glyph in &line.glyphs {
                out.push((index, glyph.x, glyph.y, glyph.advance, glyph.word));
            }
        }
    }
    out
}

#[test]
#[ignore = "requires original USA game source through LYCORIS_GAME_PATH"]
fn the_provider_attaches_the_basic_font_and_the_spacing_arrays_the_disc_ships() -> io::Result<()> {
    let Some(path) = game_path() else {
        return Err(invalid("set LYCORIS_GAME_PATH"));
    };
    let (mut provider, build, _) = SourceAssets::open(&path)?;
    let metrics = provider.glyph_metrics()?;
    let font = metrics
        .font()
        .ok_or_else(|| invalid(format!("no font: {:?}", metrics.reason())))?;
    assert_eq!(font.build(), build);
    assert!(
        !font.fixed_pitch(),
        "a 2005 build's PutText branches on the spacing pointer (0x002D5CB4)"
    );

    assert_eq!(font.spacing(1, 0).map(<[u8]>::len), Some(304));
    assert_eq!(font.spacing(1, 1).map(<[u8]>::len), Some(121));
    assert_eq!(font.spacing(2, 0), None);
    assert_eq!(font.spacing(2, 1), None);

    assert_eq!(font.spacing(0, 0), None);
    assert_eq!(font.spacing(0, 1), None);

    assert!(font.spacing(font::DIALOGUE_FONT_PAGE, 0).is_some());
    let counts = provider.counts();
    assert!(counts.font_attached);
    assert_eq!(
        counts.font_spacing_arrays, 2,
        "two of AttachFont's four spacing slots are filled on this disc"
    );

    let second = provider.glyph_metrics()?;
    let again = second
        .font()
        .ok_or_else(|| invalid("the cached answer disappeared"))?;
    assert!(
        std::ptr::eq(font as *const Font, again as *const Font),
        "the second ask hands back the same Arc, not a second read of disc file 26"
    );
    Ok(())
}

#[test]
#[ignore = "requires original USA game source through LYCORIS_GAME_PATH"]
fn event_500_script_13_packet_3_lays_identically_through_both_fonts() -> io::Result<()> {
    let Some(path) = game_path() else {
        return Err(invalid("set LYCORIS_GAME_PATH"));
    };
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    let build = lycoris_formats::build::identify(source.as_ref())?.build;
    let (mut provider, _, _) = SourceAssets::open(&path)?;
    let metrics = provider.glyph_metrics()?;
    let FontMetrics::Attached(session_font) = &metrics else {
        return Err(invalid(format!(
            "the provider answered no font: {:?}",
            metrics.reason()
        )));
    };

    let overlay_font = Font::load(source.as_ref(), build, &font::Limits::default())?;
    assert!(
        overlay_font.clut().is_some(),
        "the overlay path attaches a CLUT; the provider deliberately does not"
    );

    let bytes = provider
        .message_packet(AttachMode::ScriptMessages, 500, 13, None, (0, 0), 3)?
        .ok_or_else(|| invalid("event 500 script 13 has no packet 3"))?;
    let packet = MessagePacket::parse(3, &bytes, PageStyle::default(), TOKEN_LIMIT)?;
    assert!(
        !packet.pages.is_empty(),
        "packet 3 carries at least one page"
    );

    let session = page_positions(&packet, &SpacingTable::new(session_font));
    let overlay = page_positions(&packet, &SpacingTable::new(&overlay_font));
    assert_eq!(
        session, overlay,
        "one layout law, one page: the CLUT-less provider font and the overlay's own font \
         charge the identical advance for every glyph"
    );
    assert!(!session.is_empty(), "packet 3 places glyphs");

    // And it is genuinely the spacing arm, not the fallback wearing its name.
    let fixed = page_positions(&packet, &FixedPitch);
    assert_ne!(
        session, fixed,
        "the spacing table must move glyphs that (mes+0x10 << 5) >> 12 would not"
    );
    let step = font::default_advance(Dimensions::DIALOGUE_2005.width) as i32;
    let widest_proportional = session
        .iter()
        .map(|(_, _, _, advance, _)| *advance)
        .max()
        .unwrap_or(0);
    let narrowest = session
        .iter()
        .map(|(_, _, _, advance, _)| *advance)
        .min()
        .unwrap_or(0);
    assert!(
        narrowest < widest_proportional,
        "a proportional face charges different advances; every one measured {narrowest}"
    );
    assert!(
        widest_proportional <= step,
        "no shipped spacing byte exceeds the 32 the fallback substitutes"
    );
    Ok(())
}

#[test]
#[ignore = "requires original USA game source through LYCORIS_GAME_PATH"]
fn the_dialogue_run_width_is_the_engines_and_not_the_glyph_box_sum() -> io::Result<()> {
    let Some(path) = game_path() else {
        return Err(invalid("set LYCORIS_GAME_PATH"));
    };
    let (mut provider, _, _) = SourceAssets::open(&path)?;
    let metrics = provider.glyph_metrics()?;
    let font = metrics
        .font()
        .ok_or_else(|| invalid(format!("no font: {:?}", metrics.reason())))?;
    let glyphs = lycoris_formats::rmf::english_glyph_table()?;
    let bytes = provider
        .message_packet(AttachMode::ScriptMessages, 500, 13, None, (0, 0), 0)?
        .ok_or_else(|| invalid("event 500 script 13 has no packet 0"))?;
    let packet = MessagePacket::parse(0, &bytes, PageStyle::default(), TOKEN_LIMIT)?;
    let spaced = packet
        .layout(0, [0, 0], &SpacingTable::new(font))
        .ok_or_else(|| invalid("packet 0 has no page 0"))?;
    let fixed = packet
        .layout(0, [0, 0], &FixedPitch)
        .ok_or_else(|| invalid("packet 0 has no page 0"))?;
    let line = spaced
        .lines
        .first()
        .ok_or_else(|| invalid("page 0 has no line"))?;
    let fixed_line = fixed
        .lines
        .first()
        .ok_or_else(|| invalid("page 0 has no line"))?;
    assert_eq!(line.text(&glyphs), "Well, Mom and Dad...");
    assert_eq!(line.glyph_count, 20);
    assert_eq!(
        (line.width, fixed_line.width),
        (244, 440),
        "the spacing arm and the NULL arm, in plane units"
    );
    assert_eq!(
        (line.centre_x(), fixed_line.centre_x()),
        (-122, -220),
        "and therefore where sentence's pre-pass centres the line"
    );
    assert!(line.measured(), "no glyph on this line is unmeasured");
    Ok(())
}

#[test]
#[ignore = "requires original USA game source through LYCORIS_GAME_PATH"]
fn the_spacing_table_reaches_the_published_tick_only_through_the_box_extent() -> io::Result<()> {
    let Some(path) = game_path() else {
        return Err(invalid("set LYCORIS_GAME_PATH"));
    };
    // 500/13's first `talk_rmf` opens its window on Run 652.
    const TICKS: u64 = 700;
    let spaced = run_event_500_13(&path, false, TICKS)?;
    let fixed = run_event_500_13(&path, true, TICKS)?;
    assert_eq!(spaced.len(), fixed.len());
    let mut differing = 0usize;
    let mut widths: Vec<(i32, i32)> = Vec::new();
    for (index, (a, b)) in spaced.iter().zip(fixed.iter()).enumerate() {
        let mut normalised = a.1.clone();
        normalised.box_extent = b.1.box_extent;
        assert_eq!(
            normalised, b.1,
            "tick {index}: the spacing table may move the box extent and nothing else"
        );
        if a.1.box_extent != b.1.box_extent {
            differing += 1;
            let pair = (a.1.box_extent[0], b.1.box_extent[0]);
            if widths.last() != Some(&pair) {
                widths.push(pair);
            }
            assert_ne!(a.0, b.0, "a moved extent must move the digest");
        } else {
            assert_eq!(a.0, b.0, "an unchanged extent leaves the digest alone");
        }
    }
    assert!(
        differing > 0,
        "500/13 opens a window inside {TICKS} ticks, so some tick must differ"
    );
    assert!(
        widths.iter().all(|(spaced, fixed)| spaced < fixed),
        "the spacing arm is narrower on every page it changed: {widths:?}"
    );
    Ok(())
}

/// One 500/13 run: `(digest, published message snapshot)` per Run.
fn run_event_500_13(
    path: &std::path::Path,
    refuse_font: bool,
    ticks: u64,
) -> io::Result<Vec<(String, lycoris_engine::message::MessageSnapshot)>> {
    use lycoris_engine::{
        flags::EventFlags,
        rng::EngineRandom,
        session::{
            DiscoveryLimits, EventEntry, LAYOUT_VERSION, PlaybackSession, PreparedEvent,
            PreparedIdentity, SessionOptions,
        },
    };
    let (mut assets, build, revision) = SourceAssets::open(path)?;
    if refuse_font {
        assets
            .refuse_basic_font("forced onto PutText's NULL arm for the before/after measurement")?;
    }
    let payload = assets
        .payload(false, 500, 13)?
        .ok_or_else(|| invalid("event 500 script 13 is absent"))?;
    let prepared = PreparedEvent::discover_with_maps(
        PreparedIdentity {
            source_revision: revision,
            build,
            semantic_version: env!("CARGO_PKG_VERSION"),
            layout_version: LAYOUT_VERSION,
        },
        EventEntry {
            file: 500,
            script: 13,
            mode: 1,
            schedule_percent: 0.0,
        },
        payload,
        DiscoveryLimits::default(),
        |map, mode, script| match (map, mode) {
            (_, 1) => assets.payload(false, 500, script),
            (Some(map), 3) => assets.map_script(map, script),
            _ => Ok(None),
        },
    )?;
    let options = SessionOptions::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(0));
    let mut session = PlaybackSession::start(prepared, Box::new(assets), options)?;
    let mut rows = Vec::new();
    for _ in 0..ticks {
        let (outcome, _timings) = session.run_once()?;
        rows.push((
            outcome.digest.clone(),
            session.world().talk.snapshot.clone(),
        ));
    }
    Ok(rows)
}
