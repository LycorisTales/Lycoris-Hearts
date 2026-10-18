use super::super::*;
use lycoris_engine::message::camp_windows::PartyCharacterInfo;
use lycoris_render::font_glyphs::{CELL_ASPECT, DEFAULT_CELL_SCALE, DEFAULT_CUT, GlyphFont};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Instant,
};

pub(super) fn status_facts() -> CampPersonalPresentation {
    CampPersonalPresentation {
        character: 1,
        leader: true,
        party_count: 4,
        technique_costs: None,
        commands_available: true,
        current_hero: true,
        volty_second_row: None,
        ailment: 0,
        weapon_level: 0,
        technique_requirements: None,
        name_words: [108, 125, 127, 135, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        total_experience: 548444,
        experience_group: 1,
        equipment: [Some(165), Some(331), Some(628), Some(583)],
        attacks: lycoris_engine::world::camp_personal::CampAttackFacts {
            style: 17,
            weapon_class: 1,
            capacity: 9,
            configured: Some([0, 3, 0, 3, 15]),
        },
        commands: lycoris_engine::world::camp_personal::CampCommandFacts {
            page: 0,
            scroll: 0,
            ids: [
                1, 2, 3, 4, 5, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
                0, 0,
            ],
            count: 6,
        },
        stats: PartyCharacterInfo {
            character: 1,
            level: 52,
            experience_left: -1,
            hp: 1032,
            max_hp: 1398,
            strength: 321,
            defense: 301,
            evasion: 222,
            luck: 228,
            skill: 39,
            skill_rank: 5,
            skill_known: true,
            face_variant: 0,
        },
    }
}

/// An explicit source/font diagnostic: report steady-state CPU composition
/// without making a machine-dependent timing threshold a correctness test.
#[test]
fn source_tekton_status_steady_state() -> io::Result<()> {
    let Some(path) = super::source_path() else {
        eprintln!("skipped: set LYCORIS_GAME_SOURCE, LYCORIS_GAME_PATH or LYCORIS_USA_ISO");
        return Ok(());
    };
    let Some(font_path) = std::env::var_os("LYCORIS_TEST_TEKTON_FONT").map(PathBuf::from) else {
        eprintln!("skipped: set LYCORIS_TEST_TEKTON_FONT to the supplied outline font");
        return Ok(());
    };
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    let build = lycoris_formats::build::identify(source.as_ref())?.build;
    let page = CampPersonalPage::load(source.as_ref(), build)?;
    let font = Font::load(
        source.as_ref(),
        build,
        &lycoris_formats::font::Limits::default(),
    )?;
    let mut menu = CampMenu::default();
    assert!(menu.start(3));
    assert!(menu.select_tag(1));
    assert!(menu.confirm());
    assert!(menu.start_status_party(4, 0));
    assert!(menu.start_status_personal(1));
    menu.tick_animation(9.0);
    let facts = status_facts();
    let outline = Mutex::new(GlyphFont::load(&font_path, Some(DEFAULT_CUT))?);
    let original_outline =
        Mutex::new(GlyphFont::load(&font_path, Some(DEFAULT_CUT))?.without_atlas_cache());
    let raster = GlyphRaster {
        font: &outline,
        cell_scale: [DEFAULT_CELL_SCALE, DEFAULT_CELL_SCALE * CELL_ASPECT],
        format: lycoris_render::font_glyphs::CellFormat::SignedDistance,
    };
    let original_raster = GlyphRaster {
        font: &original_outline,
        cell_scale: raster.cell_scale,
        format: raster.format,
    };
    let render = |raster: Option<&GlyphRaster<'_>>| {
        let (mut items, mut images, mut notes) = (Vec::new(), Vec::new(), Vec::new());
        draw(
            &mut items,
            &mut images,
            &page,
            &menu,
            &facts,
            DisplayMode::SixteenNine,
            &font,
            raster,
            &mut notes,
        )?;
        Ok::<_, io::Error>((items, images, notes))
    };
    let original = render(Some(&original_raster))?;
    let cached = render(Some(&raster))?;
    assert_eq!(
        cached, original,
        "atlas reuse altered ordered quads, pixels, SDF metadata or diagnostics"
    );
    let repeated = render(Some(&raster))?;
    assert_eq!(repeated, original);
    let mut retained_atlases = 0;
    for (first, next) in cached.1.iter().zip(&repeated.1) {
        if first.sdf.is_some() {
            assert!(
                Arc::ptr_eq(&first.pixels, &next.pixels),
                "Status atlas {:#x} was rebuilt after warm-up",
                first.key.id
            );
            retained_atlases += 1;
        }
    }
    assert!(retained_atlases > 0);
    eprintln!(
        "Status Tekton: {retained_atlases} atlas buffers reused, cached/uncached output exactly equal"
    );
    for (label, chosen) in [
        ("game-glyphs", None),
        ("tekton-original", Some(&original_raster)),
        ("tekton", Some(&raster)),
    ] {
        let reference = render(chosen)?;
        for _ in 0..3 {
            let warmed = render(chosen)?;
            assert_eq!(reference, warmed, "warmed Status output changed");
        }
        let mut samples = Vec::with_capacity(60);
        for _ in 0..60 {
            let started = Instant::now();
            std::hint::black_box(render(chosen)?);
            samples.push(started.elapsed().as_secs_f64() * 1000.0);
        }
        samples.sort_by(f64::total_cmp);
        let bytes: usize = reference.1.iter().map(|image| image.pixels.len() * 4).sum();
        eprintln!(
            "Status {label}: {} quads, {} images, {bytes} bytes, CPU median {:.3} ms p95 {:.3} ms (60 frames)",
            reference.0.len(),
            reference.1.len(),
            samples[30],
            samples[57],
        );
    }
    Ok(())
}
