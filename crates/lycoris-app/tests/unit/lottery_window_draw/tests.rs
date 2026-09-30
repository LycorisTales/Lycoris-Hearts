use super::*;
use lycoris_core::GameBuild;
use lycoris_engine::{
    message::{lottery_window::LotteryWindow, window::WindowProcessState},
    pad::Ps2PadState,
    rng::EngineRandom,
};
use std::path::{Path, PathBuf};

fn path(variable: &str) -> io::Result<PathBuf> {
    std::env::var_os(variable)
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other(format!("{variable} required")))
}

fn capture(
    page: &CampCardPage,
    state: &LotterySnapshot,
    widescreen: bool,
    output: &Path,
    name: &str,
) -> io::Result<Vec<OverlayItem>> {
    let mut items = Vec::new();
    let mut images = Vec::new();
    draw_lottery(
        &mut items,
        &mut images,
        page,
        state,
        widescreen,
        &mut Vec::new(),
    )?;
    let mode = if widescreen {
        lycoris_render::view::DisplayMode::SixteenNine
    } else {
        lycoris_render::view::DisplayMode::FourThree
    };
    crate::camp_dynamic_draw::widen_plane_items(&mut items, mode);
    crate::window_visual_verification::compose(&items, &images)?.save(&output.join(name))?;
    // Keep the authored slide-out capture, and also show the complete card for
    // colour inspection after it has moved partly beyond the game viewport.
    let mut detail = items.clone();
    if !detail.is_empty() {
        let points: Vec<_> = detail
            .iter()
            .flat_map(|item| {
                if let lycoris_render::overlay::OverlayKind::ScriptSprite { points, .. } = item.kind
                {
                    points.map(|point| point.map(f64::from_bits))
                } else {
                    let [x, y, width, height] = item.rect;
                    [
                        [x, y],
                        [x + width, y],
                        [x, y + height],
                        [x + width, y + height],
                    ]
                }
            })
            .collect();
        let left = points
            .iter()
            .map(|point| point[0])
            .fold(f64::INFINITY, f64::min);
        let right = points
            .iter()
            .map(|point| point[0])
            .fold(f64::NEG_INFINITY, f64::max);
        let top = points
            .iter()
            .map(|point| point[1])
            .fold(f64::INFINITY, f64::min);
        let bottom = points
            .iter()
            .map(|point| point[1])
            .fold(f64::NEG_INFINITY, f64::max);
        let center = [(left + right) * 0.5, (top + bottom) * 0.5];
        for item in &mut detail {
            item.rect[0] -= center[0];
            item.rect[1] -= center[1];
            if let lycoris_render::overlay::OverlayKind::ScriptSprite { points, .. } =
                &mut item.kind
            {
                for point in points {
                    for axis in 0..2 {
                        point[axis] = (f64::from_bits(point[axis]) - center[axis]).to_bits();
                    }
                }
            }
        }
        let stem = name.strip_suffix(".png").unwrap_or(name);
        crate::window_visual_verification::compose(&detail, &images)?
            .save(&output.join(format!("{stem}-detail.png")))?;
    }
    Ok(items)
}

#[test]
#[ignore = "requires both source ISOs and LYCORIS_APP_TEST_OUTPUT"]
fn source_lottery_exit_preserves_rgb_and_fades_each_primitive() -> io::Result<()> {
    let output = path("LYCORIS_APP_TEST_OUTPUT")?;
    std::fs::create_dir_all(&output)?;
    for (build, variable) in [
        (GameBuild::Usa, "LYCORIS_USA_ISO"),
        (GameBuild::Japan, "LYCORIS_JAPAN_ISO"),
    ] {
        let source = lycoris_formats::source::open_source(
            &path(variable)?,
            lycoris_formats::source::DEFAULT_READ_LIMIT,
        )?;
        let page = CampCardPage::load(source.as_ref(), build)?;
        for widescreen in [false, true] {
            let mut state = LotteryWindow::default();
            let mut random = EngineRandom::from_seed(1);
            state.send(11);
            state.run(11.0, None, &mut random);
            state.revealed = 4;
            state.faces = [0, 1, 2, 3];
            state.result = 1;
            state.send(12);
            let mut initial = Vec::new();
            let mut previous: Vec<[u32; 4]> = Vec::new();
            let mut violations = Vec::new();
            for frame in 0..=10 {
                let items = capture(
                    &page,
                    &state,
                    widescreen,
                    &output,
                    &format!("lottery-{build:?}-{widescreen}-exit-{frame:02}.png"),
                )?;
                let colours: Vec<_> = items.iter().map(|item| item.corners).collect();
                if frame == 0 {
                    initial = colours.clone();
                } else {
                    assert_eq!(colours.len(), initial.len());
                    for (primitive, corners) in colours.iter().enumerate() {
                        for (corner, value) in corners.iter().enumerate() {
                            assert_eq!(
                                value & 0x00ff_ffff,
                                initial[primitive][corner] & 0x00ff_ffff
                            );
                            if value >> 24 > previous[primitive][corner] >> 24 {
                                violations.push((
                                    frame,
                                    primitive,
                                    corner,
                                    previous[primitive][corner],
                                    *value,
                                ));
                            }
                        }
                    }
                }
                eprintln!(
                    "LOTTERY_SOURCE {build:?} wide={widescreen} frame={frame} colours={colours:08x?}"
                );
                previous = colours;
                state.run(1.0, None, &mut random);
            }
            assert!(
                violations.is_empty(),
                "source fade increased opacity: {violations:?}"
            );
            assert_eq!(state.phase, LotteryPhase::Finished);
            assert_eq!(state.result, -1);
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires source lottery state, ISO, and LYCORIS_APP_TEST_OUTPUT"]
fn source_lottery_saved_fade_capture() -> io::Result<()> {
    use crate::lycostate::research_state::{open_source_state, replay_source_step};
    let source_path = path("LYCORIS_GAME_PATH")?;
    let output = path("LYCORIS_APP_TEST_OUTPUT")?;
    std::fs::create_dir_all(&output)?;
    let (mut session, request, target) =
        open_source_state(&path("LYCORIS_RESEARCH_STATE")?, &source_path)?;
    let source = lycoris_formats::source::open_source(
        &source_path,
        lycoris_formats::source::DEFAULT_READ_LIMIT,
    )?;
    let page = CampCardPage::load(source.as_ref(), GameBuild::Usa)?;
    let mut saw_saved_lottery = false;
    for _ in 0..target + 15 {
        if session.tick().0 < target {
            replay_source_step(&mut session, target)?;
        } else {
            let mut pad = Ps2PadState::default();
            pad.sample(true, 0, [128; 4], [0; 12]);
            session.set_pad_state(pad);
            session.run()?;
        }
        let tick = session.tick().0;
        if tick + 12 < target {
            continue;
        }
        if let Some(process) = session.world().messages.windows.get(12)
            && let WindowProcessState::Lottery(state) = &process.state
        {
            eprintln!(
                "LOTTERY_STATE tick={tick} target={target} phase={:?} clock={} revealed={} faces={:?} result={}",
                state.phase,
                state.phase_clock(),
                state.revealed,
                state.faces,
                state.result
            );
            let items = capture(
                &page,
                state,
                request.widescreen,
                &output,
                &format!("saved-lottery-{tick}.png"),
            )?;
            eprintln!(
                "LOTTERY_COLOURS tick={tick} colours={:08x?}",
                items.iter().map(|item| item.corners).collect::<Vec<_>>()
            );
            if tick == target {
                assert_eq!(state.phase, LotteryPhase::Exiting);
                assert_eq!(state.result, 1);
                saw_saved_lottery = true;
            }
        }
    }
    assert!(
        saw_saved_lottery,
        "supplied saved frame did not retain its loss exit"
    );
    assert!(
        session.world().messages.windows.get(12).is_none(),
        "actual lottery caller must retire its window after the fade"
    );
    Ok(())
}
