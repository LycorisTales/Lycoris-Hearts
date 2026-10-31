use crate::{
    catalog,
    geometry_view::{CaptureTarget, FrameRequest, GeometryView},
    live_actors::{self, PreparedActors},
    map_view::{self, ConsoleCamera, EnvironmentControls, PreparedMap},
    scene_pass::SceneOptions,
};
use egui_wgpu::wgpu;
use lycoris_render::{
    map_scene::BackgroundColour,
    overlay,
    view::{self, GameCamera},
};
use lycoris_validation::{
    console::{
        self, AttributedDifference, BlitFilter, BlitGeometry, ConsoleCompareReport,
        ExcludedContentOptions, FrameRecord, GRID_COLUMNS, GRID_ROWS,
    },
    image::{self, Rgba8},
    mask::{Mask, MaskRegion},
};
use std::{
    io,
    path::{Path, PathBuf},
};

pub const ANTIALIAS_SCALE_X: f32 = 0.9;

pub const ANTIALIAS_SCALE_Y: f32 = 1.85;

pub const FIELD_ONE_V_OFFSET_INTERLACED: f32 = 0.875;

pub const FIELD_ONE_V_OFFSET_PROGRESSIVE: f32 = 0.4375;

const CONFIG_POINTER: u64 = 0x003B_2664;
/// One in-game day in clock ticks: 86,400 seconds at 60 a second.
const DAY_TICKS: u32 = 0x004F_1A00;

const DAY_FRAME_DIVISOR: f64 = 43563.0;
/// EE main memory is 32 MiB and `eeMemory.bin` is a flat image of it, so a
/// pointer's low 25 bits are its file offset.
const EE_MASK: u64 = 0x01FF_FFFF;

const MAP_ANIMATION_FRAME: u64 = 0x718;

const MAP_OBJECT_PLAY_TABLE: u64 = 0x710;

const MAP_OBJECT_PLAY_STRIDE: u64 = 28;

const MAP_OBJECT_PLAY_SLOTS: u32 = 64;

fn other(message: impl ToString) -> io::Error {
    io::Error::other(message.to_string())
}

// --------------------------------------------------------------- state facts

/// Everything one savestate says about the frame it froze.
#[derive(Debug, Clone)]
pub struct ConsoleState {
    /// The savestate stem, e.g. `1 - Map6`.
    pub stem: String,
    pub camera: ConsoleCamera,
    pub map_file_number: u32,

    pub world_clock_ticks: u32,
    /// Both counters and the three `[cfg+0x00]` bits that steer them, as
    /// `lycoris_engine::world::clock` holds them. `world_clock_ticks` above is
    /// the *selected* one; this says which, and whether the console was
    /// advancing it at all.
    pub world_clock_state: lycoris_engine::world::clock::WorldClock,

    pub day_frame: f64,

    pub map_animation_frame: Option<f32>,

    pub map_object_play_records: Vec<(String, f32)>,

    pub display: [u32; 2],
    /// True when `SMODE2` has both `INT` and `FFMD`, so the read is a
    /// half-height field read.
    pub interlaced: bool,

    pub draw_target: [u32; 2],
    /// `XYOFFSET` in whole pixels, cross-checked against the `.gs.json`.
    pub xyoffset: [f32; 2],
    /// `SCISSOR` as `[x0, x1, y0, y1]`, cross-checked against the `.gs.json`.
    pub scissor: [u16; 4],
    /// The draw target's `FRAME.FBP`, for the report.
    pub frame_fbp: u32,
    /// The console's own widescreen option, read out of this savestate's
    /// configuration block rather than defaulted.
    pub display_option: DisplayOptionState,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DisplayOptionState {
    pub config_byte: u8,
    pub mode: view::DisplayMode,

    pub primitive_group: u32,
    /// Its `+0x118`.
    pub overlay_scale: f32,

    pub camera_aspect: f32,

    pub expected_aspect: f32,
}

/// Read a savestate's camera report, GS register report and EE memory.
///
/// `state` is the directory `scripts/extract-savestate.py` wrote (it supplies
/// `eeMemory.bin`); `frame` is the decoded console PNG, beside which
/// `savestate-camera` and `savestate-frames` put `<stem>.camera.json` and
/// `<stem>.gs.json`. Every value is cross-checked against another source and a
/// disagreement is a named refusal, never a preference.
pub fn read_state(state: &Path, frame: &Path) -> io::Result<ConsoleState> {
    let stem = state
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .ok_or_else(|| other("--state must name an extracted savestate directory"))?;
    let reports = frame
        .parent()
        .ok_or_else(|| other("--frame must be a file inside the decoded-frame directory"))?;
    let camera_path = reports.join(format!("{stem}.camera.json"));
    let gs_path = reports.join(format!("{stem}.gs.json"));
    let camera_text = std::fs::read_to_string(&camera_path)
        .map_err(|error| other(format!("{}: {error}", camera_path.display())))?;
    let gs_text = std::fs::read_to_string(&gs_path)
        .map_err(|error| other(format!("{}: {error}", gs_path.display())))?;
    let camera = map_view::parse_console_camera(&stem, &camera_text)?;
    let field = |text: &str, key: &str| -> io::Result<f64> {
        map_view::json_number(text, key)
            .ok_or_else(|| other(format!("no \"{key}\" in the report for {stem}")))
    };
    let map_file_number = field(&camera_text, "map_file_number")? as u32;

    // The display buffer: the first "width"/"height" in the GS report are the
    // read circuit's own, which is what the decoded PNG was written at.
    let display = [
        field(&gs_text, "width")? as u32,
        field(&gs_text, "height")? as u32,
    ];
    let interlaced = json_flag(&gs_text, "half_height_read").ok_or_else(|| {
        other(format!(
            "no \"half_height_read\" in the GS report for {stem}"
        ))
    })?;
    let frame_fbp = field(&gs_text, "fbp")? as u32;
    let gs_offset = [
        field(&gs_text, "ofx")? as f32 / 16.0,
        field(&gs_text, "ofy")? as f32 / 16.0,
    ];
    let gs_scissor = [
        field(&gs_text, "scax0")? as u16,
        field(&gs_text, "scax1")? as u16,
        field(&gs_text, "scay0")? as u16,
        field(&gs_text, "scay1")? as u16,
    ];

    // The camera has to agree with the GS context it was frozen beside: the
    // window minimum is `XYOFFSET` and the window span less one is `SCISSOR`.
    // Reproducing the console's framing from the camera alone is the whole
    // point, so a disagreement is refused rather than papered over.
    let resolved = GameCamera::new(&camera.projection, camera.placement, &camera.world)?;
    let xyoffset = resolved.gs_offset();
    let scissor = resolved.gs_scissor()?;
    if xyoffset != gs_offset {
        return Err(other(format!(
            "console_xyoffset_mismatch: {stem} camera window minimum {xyoffset:?} against the GS context's XYOFFSET {gs_offset:?}"
        )));
    }
    if scissor != gs_scissor {
        return Err(other(format!(
            "console_scissor_mismatch: {stem} camera window span gives SCISSOR {scissor:?} against the GS context's {gs_scissor:?}"
        )));
    }
    let size = resolved.framebuffer_size();
    let draw_target = [
        whole(size[0], "draw target width")?,
        whole(size[1], "draw target height")?,
    ];
    if draw_target
        != [
            crate::geometry_view::CONSOLE_DRAW_TARGET.0,
            crate::geometry_view::CONSOLE_DRAW_TARGET.1,
        ]
    {
        return Err(other(format!(
            "console_draw_target_unexpected: {stem} camera window is {draw_target:?}, not the 576x416 antialias target sizing derives"
        )));
    }

    let (world_clock_ticks, day_frame) = world_clock(&state.join("eeMemory.bin"))?;
    let world_clock_state = world_clock_state(&state.join("eeMemory.bin"))?;
    let map_animation_frame = map_animation_frame(&state.join("eeMemory.bin"))?;
    let map_object_play_records = map_object_play_records(&state.join("eeMemory.bin"))?;
    let display_option = display_option(
        &state.join("eeMemory.bin"),
        camera.projection.ratio_27c,
        &stem,
    )?;
    Ok(ConsoleState {
        stem,
        camera,
        map_file_number,
        world_clock_ticks,
        world_clock_state,
        day_frame,
        map_animation_frame,
        map_object_play_records,
        display,
        interlaced,
        draw_target,
        xyoffset,
        scissor,
        frame_fbp,
        display_option,
    })
}

fn whole(value: f32, what: &str) -> io::Result<u32> {
    if !value.is_finite() || value <= 0.0 || value.fract() != 0.0 || value > 4096.0 {
        return Err(other(format!("{what} is not a whole 1..=4096 pixel count")));
    }
    Ok(value as u32)
}

/// `true`/`false` for a JSON boolean named anywhere in the text.
fn json_flag(text: &str, key: &str) -> Option<bool> {
    let value = map_view::json_value_at(text, key)?;
    if value.starts_with("true") {
        Some(true)
    } else if value.starts_with("false") {
        Some(false)
    } else {
        None
    }
}

pub fn world_clock(memory: &Path) -> io::Result<(u32, f64)> {
    let bytes =
        std::fs::read(memory).map_err(|error| other(format!("{}: {error}", memory.display())))?;
    let word = |address: u64| -> io::Result<u32> {
        let offset = usize::try_from(address & EE_MASK).map_err(other)?;
        bytes
            .get(offset..offset + 4)
            .and_then(|slice| <[u8; 4]>::try_from(slice).ok())
            .map(u32::from_le_bytes)
            .ok_or_else(|| other(format!("{address:#010x} is outside {}", memory.display())))
    };
    let config = u64::from(word(CONFIG_POINTER)?);
    if config == 0 {
        return Err(other(
            "world_clock_unavailable: configuration pointer is null, so no configuration block is live",
        ));
    }
    let flags = word(config)?;
    let clock = word(config + if flags & (1 << 29) != 0 { 0x0C } else { 0x08 })?;
    let day_frame = f64::from(clock % DAY_TICKS) / DAY_FRAME_DIVISOR;
    Ok((clock, day_frame))
}

pub fn map_animation_frame(memory: &Path) -> io::Result<Option<f32>> {
    let bytes =
        std::fs::read(memory).map_err(|error| other(format!("{}: {error}", memory.display())))?;
    let background = u64::from(ee_word(&bytes, BACKGROUND_POINTER)?);
    if background == 0 {
        return Ok(None);
    }
    let frame = f32::from_bits(ee_word(&bytes, background + MAP_ANIMATION_FRAME)?);
    if !frame.is_finite() {
        return Ok(None);
    }
    Ok(Some(frame - 1.0))
}

pub fn map_object_play_records(memory: &Path) -> io::Result<Vec<(String, f32)>> {
    let bytes =
        std::fs::read(memory).map_err(|error| other(format!("{}: {error}", memory.display())))?;
    let background = u64::from(ee_word(&bytes, BACKGROUND_POINTER)?);
    if background == 0 {
        return Ok(Vec::new());
    }
    let mut wanted: Vec<(u32, f32)> = Vec::new();
    for slot in 1..MAP_OBJECT_PLAY_SLOTS {
        let base = background + MAP_OBJECT_PLAY_TABLE + MAP_OBJECT_PLAY_STRIDE * slot as u64;
        let object = ee_word(&bytes, base + 0x04)?;
        let frame = f32::from_bits(ee_word(&bytes, base + 0x08)?);
        if object == 0 || !frame.is_finite() {
            continue;
        }
        wanted.push((object, frame));
    }
    if wanted.is_empty() {
        return Ok(Vec::new());
    }
    let mut named: Vec<(String, f32)> = Vec::new();
    named.try_reserve(wanted.len()).map_err(other)?;
    let limit = bytes.len().saturating_sub(0x20);
    for entry in (0..limit).step_by(4) {
        let object = ee_word(&bytes, entry as u64 + 0x08)?;
        let Some(index) = wanted.iter().position(|(want, _)| *want == object) else {
            continue;
        };
        let node = ee_word(&bytes, entry as u64 + 0x0C)? as usize;
        if node < 0x0010_0000 || node + 0x40 > bytes.len() {
            continue;
        }
        let offset = usize::from(u16::from_le_bytes([bytes[node + 2], bytes[node + 3]]));
        if offset == 0 || offset >= 0x100 || node + offset + 16 > bytes.len() {
            continue;
        }
        let raw = &bytes[node + offset..node + offset + 16];
        let end = raw.iter().position(|byte| *byte == 0).unwrap_or(raw.len());
        if end == 0 || !raw[..end].iter().all(|byte| (32..127).contains(byte)) {
            continue;
        }
        let Ok(name) = std::str::from_utf8(&raw[..end]) else {
            continue;
        };
        let (_, frame) = wanted.remove(index);
        named.push((name.to_owned(), frame));
        if wanted.is_empty() {
            break;
        }
    }
    named.sort_by(|left, right| left.0.cmp(&right.0));
    Ok(named)
}

pub fn world_clock_state(memory: &Path) -> io::Result<lycoris_engine::world::clock::WorldClock> {
    let bytes =
        std::fs::read(memory).map_err(|error| other(format!("{}: {error}", memory.display())))?;
    let config = u64::from(ee_word(&bytes, CONFIG_POINTER)?);
    if config == 0 {
        return Err(other(
            "world_clock_unavailable: configuration pointer is null, so no configuration block is live",
        ));
    }
    let flags = ee_word(&bytes, config)?;
    Ok(lycoris_engine::world::clock::WorldClock {
        counters: [
            ee_word(&bytes, config + 0x08)? as i32,
            ee_word(&bytes, config + 0x0C)? as i32,
        ],
        selected: ((flags >> 29) & 1) as u8,
        running: [flags & (1 << 30) != 0, flags & (1 << 31) != 0],
        enabled: flags & (1 << 28) != 0,
        saved: None,
    })
}

const PRIMITIVE_GROUP_POINTER: u64 = 0x003B_2CB8;

const ASPECT_TOLERANCE: f32 = 1e-4;

pub fn display_option(
    memory: &Path,
    camera_aspect: f32,
    stem: &str,
) -> io::Result<DisplayOptionState> {
    let bytes =
        std::fs::read(memory).map_err(|error| other(format!("{}: {error}", memory.display())))?;
    let at = |address: u64, len: usize| -> io::Result<&[u8]> {
        let offset = usize::try_from(address & EE_MASK).map_err(other)?;
        bytes
            .get(offset..offset + len)
            .ok_or_else(|| other(format!("{address:#010x} is outside {}", memory.display())))
    };
    let word = |address: u64| -> io::Result<u32> {
        Ok(u32::from_le_bytes(
            <[u8; 4]>::try_from(at(address, 4)?).map_err(other)?,
        ))
    };
    let config = u64::from(word(CONFIG_POINTER)?);
    if config == 0 {
        return Err(other(
            "display_option_unavailable: configuration pointer is null, so no configuration block is live",
        ));
    }
    let config_byte = *at(config, 1)?
        .first()
        .ok_or_else(|| other("display_option_unavailable: configuration byte is unreadable"))?;
    let mode = view::DisplayMode::from_config_byte(config_byte);

    let base = view::system_aspect(
        u16::try_from(crate::geometry_view::CONSOLE_DRAW_TARGET.0)
            .map_err(other)?
            .into(),
        u16::try_from(crate::geometry_view::CONSOLE_DRAW_TARGET.1)
            .map_err(other)?
            .into(),
    );
    let expected_aspect = match mode {
        view::DisplayMode::FourThree => base,

        view::DisplayMode::SixteenNine => lycoris_engine::camera_runtime::widescreen_aspect(base),
    };
    let residual = (camera_aspect - expected_aspect).abs() / expected_aspect;
    let agrees = residual.is_finite() && residual <= ASPECT_TOLERANCE;
    if !agrees {
        return Err(other(format!(
            "console_display_option_mismatch: {stem} configuration byte {config_byte:#04x} selects {mode:?}, whose camera aspect ratio is {expected_aspect}, against this savestate's live {camera_aspect} (relative residual {residual:e})"
        )));
    }

    let primitive_group = word(PRIMITIVE_GROUP_POINTER)?;
    if primitive_group == 0 {
        return Err(other(format!(
            "display_option_unavailable: {stem} has no live overlay manager, so the 2-D plane's horizontal scale cannot be read back"
        )));
    }
    let overlay_scale = f32::from_bits(word(u64::from(primitive_group) + 0x118)?);
    if overlay_scale.to_bits() != mode.overlay_horizontal_scale().to_bits() {
        return Err(other(format!(
            "console_overlay_scale_mismatch: {stem} configuration byte {config_byte:#04x} selects {mode:?}, whose overlay horizontal scale is {:#010X} (display-option update /), against this savestate's live {:#010X}",
            mode.overlay_horizontal_scale().to_bits(),
            overlay_scale.to_bits()
        )));
    }
    Ok(DisplayOptionState {
        config_byte,
        mode,
        primitive_group,
        overlay_scale,
        camera_aspect,
        expected_aspect,
    })
}

// ------------------------------------------------------------- the 2-D pass

const FADE_MANAGER_POINTER: u64 = 0x003B_2CC8;

const FADE_COLOUR_SLOT: u64 = 0x00;

const RENDER_MODE_WORD: u64 = 0x003B_2B08;

#[derive(Debug, Clone, PartialEq)]
pub struct ColourFadeState {
    pub object: u32,

    pub helper: u32,
    /// `+0x08`.
    pub flags: u32,
    /// `+0x0C`.
    pub elapsed: f32,
    /// `+0x10`.
    pub total: f32,
    /// `+0x14`.
    pub start: u32,
    /// `+0x18`.
    pub end: u32,
    /// `+0x1C`.
    pub max_delay: f32,

    pub delays: [f32; 4],
    /// `+0x30`..`+0x3C`, `{x, y, w, h}` in primitive-plane units.
    pub rect: [i32; 4],

    pub half_alpha: bool,
}

impl ColourFadeState {
    pub fn corners(&self) -> io::Result<[u32; 4]> {
        if !self.elapsed.is_finite() || !self.total.is_finite() || !self.max_delay.is_finite() {
            return Err(other("nonfinite colour fade timing"));
        }
        let denominator = (self.total as i32).wrapping_sub(self.max_delay as i32);
        if denominator <= 0 {
            return Err(other(
                "colour_fade_denominator: (int)total - (int)max_delay is not positive",
            ));
        }
        let mut corners = [0u32; 4];
        for (corner, delay) in corners.iter_mut().zip(self.delays) {
            if !delay.is_finite() {
                return Err(other("nonfinite colour fade vertex delay"));
            }
            let numerator = (self.elapsed as i32).wrapping_sub(delay as i32);
            let ratio = (numerator as f32 / denominator as f32).clamp(0., 1.);
            let mut packed = 0u32;
            for shift in [0, 8, 16, 24] {
                let start = ((self.start >> shift) & 255) as f32;
                let end = ((self.end >> shift) & 255) as f32;
                packed |= ((start * (1. - ratio) + end * ratio) as u32) << shift;
            }
            *corner = if self.half_alpha {
                (packed & 0x00ff_ffff) | ((packed & 0xfe00_0000) >> 1)
            } else {
                packed
            };
        }
        Ok(corners)
    }

    /// One line for the report.
    #[must_use]
    pub fn summary(&self) -> String {
        format!(
            "colour fade at {:#010x}: helper {:#010x}, flags {:#x}, elapsed {} of {}, start {:#010x} -> end {:#010x}, max delay {}, delays {:?}, rect {:?}, half alpha {}",
            self.object,
            self.helper,
            self.flags,
            self.elapsed,
            self.total,
            self.start,
            self.end,
            self.max_delay,
            self.delays,
            self.rect,
            self.half_alpha,
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScreenAdjustState {
    /// `cfg+0x04`..`cfg+0x06`.
    pub channels: [u8; 3],
    /// `cfg+0x07`.
    pub gain: u8,
    /// The three `>> 7` products; a channel differing from 128 draws a quad.
    pub products: [i32; 3],
}

impl ScreenAdjustState {
    /// Channels that would submit a quad.
    #[must_use]
    pub fn active(&self) -> usize {
        self.products.iter().filter(|value| **value != 128).count()
    }
}

/// Everything the 2-D pass produced for one comparison, and what it did not.
#[derive(Debug, Clone, Default)]
pub struct OverlayOutcome {
    pub fade: Option<ColourFadeState>,
    pub fade_corners: Option<[u32; 4]>,
    pub screen_adjust: Option<ScreenAdjustState>,
    /// Items the 2-D pass produced, on either side of the split.
    pub items: usize,
    /// Items whose rectangle met the raster, on either side of the split.
    pub drawn: usize,
    /// Items handed to `OverlayPass::composite` — textured or gouraud.
    pub gpu_items: usize,

    pub cpu_items: Vec<String>,
    /// Pixels the whole-frame integer oracle was evaluated over. Zero when a
    /// textured item is present, because this path supplies no texel to the
    /// oracle and will not guess one.
    pub checked_pixels: usize,
    /// Pixels whose composited value differed from `overlay::composite_pixel`,
    /// and the worst channel deviation, over the whole draw target.
    pub deviating_pixels: usize,
    pub max_deviation: u8,
    /// Glyph runs the live message runtime produced.
    pub message_runs: Vec<crate::live_message::TextRun>,
    /// Items those runs contributed.
    pub message_items: usize,
    /// Producers the live runtime could be read for but not drawn.
    pub message_diagnostics: Vec<crate::live_message::LiveMessageDiagnostic>,
    /// Worst |computed - live| over every glyph edge, in draw-target pixels.
    pub message_placement_deviation: Option<f64>,
    /// Live 2-D sprite producers — PAF sequences evaluated at the console's own
    /// clock, and the primitives the engine authors in code — one summary line
    /// each, and the total number of field disagreements against the console's
    /// own primitives.
    pub sprite_sequences: Vec<String>,
    pub sprite_disagreements: usize,
    /// `gpCPrimGrp+0x118` this state was frozen with — `1.0` in 4:3.
    pub overlay_scale: f32,
    /// Plane-space items the widescreen squeeze moved. Zero in 4:3, where the
    /// scale is exactly `1.0` and no rectangle is touched at all.
    pub wide_items: usize,
}

/// A word out of an EE memory image; the low 25 bits of a pointer are its
/// offset, since `eeMemory.bin` is a flat image of the 32 MiB of main memory.
fn ee_word(bytes: &[u8], address: u64) -> io::Result<u32> {
    let offset = usize::try_from(address & EE_MASK).map_err(other)?;
    bytes
        .get(offset..offset + 4)
        .and_then(|slice| <[u8; 4]>::try_from(slice).ok())
        .map(u32::from_le_bytes)
        .ok_or_else(|| other(format!("{address:#010x} is outside the EE memory image")))
}

const CAMERA_MANAGER_POINTER: u64 = 0x003B_0CE8;

fn focus_state(
    memory: &std::path::Path,
) -> io::Result<lycoris_engine::depth_of_field::FocusDepthState> {
    if !crate::dof_pass::enabled_by_environment() {
        println!(
            "Depth of field: LYCORIS_DEPTH_OF_FIELD is off, so this render is the one this viewer drew before depth-of-field filter's filter was ported"
        );
        return Ok(lycoris_engine::depth_of_field::FocusDepthState::off());
    }
    let bytes = std::fs::read(memory)?;
    let manager = u64::from(ee_word(&bytes, CAMERA_MANAGER_POINTER)?);
    if manager == 0 {
        return Ok(lycoris_engine::depth_of_field::FocusDepthState::off());
    }
    let camera = u64::from(ee_word(&bytes, manager + 0x94)?);
    if camera == 0 {
        return Ok(lycoris_engine::depth_of_field::FocusDepthState::off());
    }
    let byte = |offset: u64| -> io::Result<u8> {
        let address = camera + offset;
        let index = usize::try_from(address & EE_MASK).map_err(other)?;
        bytes
            .get(index)
            .copied()
            .ok_or_else(|| other(format!("{address:#010x} is outside the EE memory image")))
    };
    let float =
        |offset: u64| -> io::Result<f32> { Ok(f32::from_bits(ee_word(&bytes, camera + offset)?)) };
    Ok(lycoris_engine::depth_of_field::FocusDepthState {
        behind: byte(0x3E0)? != 0,
        front: byte(0x3E1)? != 0,
        focus_distance: float(0x244)?,
        f_value: float(0x250)?,
        scale_x: float(0x278)?,
        window_width: float(0x2A0)? - float(0x290)?,

        near_z: float(0x298)?,
        far_z: float(0x2A8)?,
        window_height: float(0x2A4)? - float(0x294)?,
        ratio_27c: float(0x27C)?,
        // CCameraManager::Run's +0x3D4/+0x3D8/+0x3D9 (1B5E5C..1B5F20) and
        // MakeCameraMatrix's `cvt.s.w` depth words (1B506C, 1B5080).
        layer_base_3d4: ee_word(&bytes, camera + 0x3D4)? as i32,
        shift_3d8: byte(0x3D8)?,
        mode_3d9: byte(0x3D9)?,
        depth_3cc: lycoris_engine::camera_runtime::r5900::cvt_s_w(
            ee_word(&bytes, camera + 0x3CC)? as i32
        ),
        depth_3d0: lycoris_engine::camera_runtime::r5900::cvt_s_w(
            ee_word(&bytes, camera + 0x3D0)? as i32
        ),
    })
}

const BACKGROUND_POINTER: u64 = 0x003B_2CE8;

const CAMERA_SYSTEM_SLOT: u64 = 0x1514;

const FOG_COLOUR_ANIM_SLOT: u64 = 0x02C0;

const LINEAR_INTERPOLATOR_OFFSET: u64 = 0x40;

#[derive(Debug, Clone, PartialEq)]
pub struct FogColourAnimState {
    pub object: u32,
    pub controller: u32,
    /// `+0x00`; `byte[+0x01] & 3` selects the Hermite pool, so zero is linear.
    pub flags: u32,

    pub time: f32,
    /// `+0x0C`, the per-tick multiplier of `gfSyncCount`.
    pub speed: f32,
    /// `+0x10`, `duration + 0.1`.
    pub end: f32,
    pub keys: [([f32; 3], f32); 2],

    pub value: [f32; 3],
}

impl FogColourAnimState {
    /// One report line.
    #[must_use]
    pub fn summary(&self) -> String {
        let word = lycoris_engine::camera_runtime::environment_colour_word(self.value);
        format!(
            "colour animation at {:#010x} (fog-colour animation), controller {:#010x}: flags {:#x}, t {} of end {} at speed {}, keys {:?} -> {:?} -> ({}, {}, {}) = {word:#08x}",
            self.object,
            self.controller,
            self.flags,
            self.time,
            self.end,
            self.speed,
            self.keys[0],
            self.keys[1],
            word & 0xff,
            (word >> 8) & 0xff,
            (word >> 16) & 0xff,
        )
    }
}

pub fn fog_colour_anim_state(memory: &Path) -> io::Result<Option<FogColourAnimState>> {
    use lycoris_engine::camera_runtime::{ControlPoint, Controller};
    let bytes =
        std::fs::read(memory).map_err(|error| other(format!("{}: {error}", memory.display())))?;
    let background = u64::from(ee_word(&bytes, BACKGROUND_POINTER)?);
    if background == 0 {
        return Ok(None);
    }
    let system = u64::from(ee_word(&bytes, background + CAMERA_SYSTEM_SLOT)?);
    if system == 0 {
        return Ok(None);
    }
    let object = ee_word(&bytes, system + FOG_COLOUR_ANIM_SLOT)?;
    if object == 0 {
        return Ok(None);
    }
    let base = u64::from(object);
    let float =
        |offset: u64| -> io::Result<f32> { Ok(f32::from_bits(ee_word(&bytes, base + offset)?)) };
    let controller = ee_word(&bytes, base + 0x04)?;
    if controller == 0 {
        return Err(other(format!(
            "console_fog_anim_without_controller: colour animation at {object:#010x} has no controller, so value sampling writes nothing and the colour is not reproducible"
        )));
    }
    let interpolator = u64::from(controller) + LINEAR_INTERPOLATOR_OFFSET;
    let mut keys = [([0.0f32; 3], 0.0f32); 2];
    for (index, key) in keys.iter_mut().enumerate() {
        let value = interpolator + 0x20 + 0x10 * index as u64;
        key.0 = [
            f32::from_bits(ee_word(&bytes, value)?),
            f32::from_bits(ee_word(&bytes, value + 4)?),
            f32::from_bits(ee_word(&bytes, value + 8)?),
        ];
        key.1 = f32::from_bits(ee_word(&bytes, interpolator + 0x40 + 4 * index as u64)?);
    }
    let flags = ee_word(&bytes, base)?;
    let time = float(0x08)?;
    let curve = Controller::new(
        (flags >> 8) & 3 == 0,
        3,
        keys.iter()
            .map(|(value, frame)| ControlPoint::new(*frame, *value))
            .collect(),
    )?;
    Ok(Some(FogColourAnimState {
        object,
        controller,
        flags,
        time,
        speed: float(0x0C)?,
        end: float(0x10)?,
        keys,
        value: curve.value(time),
    }))
}

fn caster_view_depth(
    caster: &crate::scene_pass::RetainedShadow,
    view: &lycoris_assets::skin::MatrixRows,
) -> Option<f32> {
    if caster.vertices.is_empty() {
        return None;
    }
    let mut low = [f32::MAX; 3];
    let mut high = [f32::MIN; 3];
    for vertex in &caster.vertices {
        for lane in 0..3 {
            low[lane] = low[lane].min(vertex[lane]);
            high[lane] = high[lane].max(vertex[lane]);
        }
    }
    let centre: [f32; 3] = std::array::from_fn(|lane| 0.5 * (low[lane] + high[lane]));
    let depth =
        view[2][0] * centre[0] + view[2][1] * centre[1] + view[2][2] * centre[2] + view[2][3];
    depth.is_finite().then_some(depth)
}

pub fn overlay_state(memory: &Path) -> io::Result<(Option<ColourFadeState>, ScreenAdjustState)> {
    let bytes =
        std::fs::read(memory).map_err(|error| other(format!("{}: {error}", memory.display())))?;
    let config = u64::from(ee_word(&bytes, CONFIG_POINTER)?);
    if config == 0 {
        return Err(other(
            "overlay_state_unavailable: configuration pointer is null, so no configuration block is live",
        ));
    }
    let byte = |address: u64| -> io::Result<u8> {
        let offset = usize::try_from(address & EE_MASK).map_err(other)?;
        bytes
            .get(offset)
            .copied()
            .ok_or_else(|| other(format!("{address:#010x} is outside {}", memory.display())))
    };
    let channels = [byte(config + 4)?, byte(config + 5)?, byte(config + 6)?];
    let gain = byte(config + 7)?;

    let scale = i32::from((256i32 - i32::from(gain)) as u8);
    let screen_adjust = ScreenAdjustState {
        channels,
        gain,
        products: channels.map(|channel| ((scale * i32::from(channel)) >> 7) & 0xff),
    };

    let manager = u64::from(ee_word(&bytes, FADE_MANAGER_POINTER)?);
    if manager == 0 {
        return Ok((None, screen_adjust));
    }
    let object = ee_word(&bytes, manager + FADE_COLOUR_SLOT)?;
    if object == 0 {
        return Ok((None, screen_adjust));
    }
    let base = u64::from(object);
    let float =
        |offset: u64| -> io::Result<f32> { Ok(f32::from_bits(ee_word(&bytes, base + offset)?)) };
    let signed = |offset: u64| -> io::Result<i32> { Ok(ee_word(&bytes, base + offset)? as i32) };
    let helper = ee_word(&bytes, base + 0x04)?;
    if helper == 0 {
        return Ok((None, screen_adjust));
    }
    let render_mode = ee_word(&bytes, RENDER_MODE_WORD)?;
    let state = ColourFadeState {
        object,
        helper,
        flags: ee_word(&bytes, base + 0x08)?,
        elapsed: float(0x0C)?,
        total: float(0x10)?,
        start: ee_word(&bytes, base + 0x14)?,
        end: ee_word(&bytes, base + 0x18)?,
        max_delay: float(0x1C)?,
        delays: [float(0x20)?, float(0x24)?, float(0x28)?, float(0x2C)?],
        rect: [signed(0x30)?, signed(0x34)?, signed(0x38)?, signed(0x3C)?],
        half_alpha: render_mode & (1 << 31) != 0,
    };
    let expected = [
        overlay::FADE_RECT.x,
        overlay::FADE_RECT.y,
        overlay::FADE_RECT.width,
        overlay::FADE_RECT.height,
    ];
    if state.rect != expected {
        return Err(other(format!(
            "console_fade_rect_mismatch: the live colour fade rect is {:?} and overlay::fade_quad places {expected:?}; a different rectangle is not composited here",
            state.rect
        )));
    }
    Ok((Some(state), screen_adjust))
}

fn live_message_overlay(
    request: &ConsoleCompareRequest,
    state: &ConsoleState,
    source: &dyn lycoris_formats::source::AssetSource,
    placement: &overlay::Placement,
    first_sequence: u32,
) -> io::Result<crate::live_message::LiveMessageOverlay> {
    let memory = std::fs::read(request.state.join("eeMemory.bin"))?;
    let build = lycoris_formats::build::identify(source)?.build;
    let font = lycoris_formats::font::Font::load(
        source,
        build,
        &lycoris_formats::font::Limits::default(),
    )?;
    // `LiveSprite::draw_rect` works in the GS's own 12.4 units; `ConsoleState`
    // carries `XYOFFSET` in whole pixels, cross-checked against the `.gs.json`.
    let xyoffset = [
        (state.xyoffset[0] * 16.0) as u32,
        (state.xyoffset[1] * 16.0) as u32,
    ];
    crate::live_message::compose(&memory, &font, placement, xyoffset, first_sequence)
}

#[must_use]
fn cpu_composite_tail(items: &[overlay::OverlayItem], images: &[overlay::OverlayImage]) -> usize {
    let mut start = items.len();
    while start > 0 {
        let Some(item) = items.get(start - 1) else {
            break;
        };
        // `oracle_ready` is `flat` plus the planar-gouraud case
        // `overlay::composite_pixel` answers (`overlay-pass.md`, the name plate).
        if !item.oracle_ready() {
            break;
        }

        if let Some(reference) = &item.texture
            && !images
                .iter()
                .any(|image| image.key == reference.key && image.sdf.is_none())
        {
            break;
        }
        start -= 1;
    }
    start
}

fn composite_on_cpu(
    raster: &Rgba8,
    items: &[overlay::OverlayItem],
    placement: &overlay::Placement,
    images: &[overlay::OverlayImage],
) -> io::Result<Rgba8> {
    if let Some(item) = items.iter().find(|item| {
        item.texture
            .as_ref()
            .is_some_and(|reference| !images.iter().any(|image| image.key == reference.key))
    }) {
        return Err(other(format!(
            "console_cpu_composite_texture_absent: the {} item at sequence {} addresses a texture this frame did not upload, and no texel is substituted for it",
            item.kind.name(),
            item.sequence
        )));
    }
    let (width, height) = (raster.width(), raster.height());
    let mut pixels = Vec::new();
    pixels
        .try_reserve_exact(raster.pixels().len())
        .map_err(other)?;
    for y in 0..height {
        for x in 0..width {
            let Some(source) = raster.pixel(x, y) else {
                return Err(other(format!(
                    "cpu overlay composite: no pixel at ({x}, {y})"
                )));
            };
            let blended = overlay::composite_pixel(
                items,
                placement,
                [x, y],
                [source[0], source[1], source[2]],
                |item, reference| {
                    let image = images.iter().find(|image| image.key == reference.key)?;
                    let [u, v] = overlay::nearest_texel(item, placement, [x, y], image.dimensions)?;
                    let row = (v as usize).checked_mul(image.dimensions[0] as usize)?;
                    image.pixels.get(row + u as usize).copied()
                },
            )?;
            pixels.extend_from_slice(&[blended[0], blended[1], blended[2], source[3]]);
        }
    }
    Rgba8::new(width, height, pixels)
}

// ------------------------------------------------------------- the final blit

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyField {
    Zero,
    One,
}

impl CopyField {
    /// The packet's `V` offset in source texels.
    #[must_use]
    pub fn v_offset(self, interlaced: bool) -> f32 {
        match self {
            Self::Zero => 0.0,
            Self::One if interlaced => FIELD_ONE_V_OFFSET_INTERLACED,
            Self::One => FIELD_ONE_V_OFFSET_PROGRESSIVE,
        }
    }
    #[must_use]
    pub fn index(self) -> u32 {
        match self {
            Self::Zero => 0,
            Self::One => 1,
        }
    }
}

#[must_use]
pub fn blit_geometry(state: &ConsoleState, field: CopyField) -> BlitGeometry {
    let [width, height] = state.display;
    let [source_width, source_height] = state.draw_target;
    let scale_u = f64::from(source_width) / f64::from(width);
    let scale_v = f64::from(source_height) / f64::from(height);
    BlitGeometry {
        source: [0, 0, source_width, source_height],
        destination: [0, 0, width, height],
        display: [width, height],
        filter: BlitFilter::Bilinear,
        sample_offset: [
            (-0.5 * scale_u) as f32,
            (-0.5 * scale_v) as f32 + field.v_offset(state.interlaced),
        ],
        evidence: format!(
            "frame copy through antialias copy construction, queued by frame presentation at from the main loop. PRIM 0x316 (sprite, TME, FST, CTXT 2, ABE clear,); TEX1_2 = 0x61, MMAG = MMIN = LINEAR; TEX0_2 TBP0 = FBP {} x 32, TBW 9, PSMCT32, TFX MODULATE with RGBAQ 0x808080; CLAMP_2 = 5. 18 strips of 32 texels, UV 0..{source_width} x 0..{source_height} over the whole {width}x{height} display buffer at FBP 117 FBW 10 (draw environment framebuffer manager, queued). Draw target {source_width}x{source_height} from antialias target sizing on antialias scale selection({ANTIALIAS_SCALE_X}, {ANTIALIAS_SCALE_Y}) : align64(640 * {ANTIALIAS_SCALE_X}) and align32(dstH * {ANTIALIAS_SCALE_Y} / divisor). {} display: system display settings = {}, which doubles the destination height and, when set, forces the copy field to zero. Copy field {} ({:+.4} source texels of V), measured against this savestate's own VRAM.",
            state.frame_fbp,
            if state.interlaced {
                "Interlaced field"
            } else {
                "Progressive"
            },
            u32::from(!state.interlaced),
            field.index(),
            field.v_offset(state.interlaced),
        ),
    }
}

// ---------------------------------------------------------------- the command

/// One console comparison, entirely stated by the caller.
pub struct ConsoleCompareRequest {
    pub game_path: PathBuf,
    /// The extracted savestate directory (supplies `eeMemory.bin`).
    pub state: PathBuf,
    /// The decoded console frame PNG.
    pub frame: PathBuf,
    /// The debug-HUD exclusion mask.
    pub mask: PathBuf,
    /// A caller-supplied mask of console-only content. Without it the
    /// rectangles are estimated from the difference heatmap.
    pub extra_mask: Option<PathBuf>,
    /// Output directory. Created if absent; individual files never overwrite.
    pub out: PathBuf,
    pub backends: wgpu::Backends,
    pub requested_backend: String,
    pub field: CopyField,
    pub scene_options: SceneOptions,
    pub background: BackgroundColour,
    pub excluded: ExcludedContentOptions,
    /// Draw the live characters `<stem>.world.json` names, posed at their own
    /// recorded animation frame and placed by their own recorded object matrix.
    ///
    /// **On by default when the report exists.** Without it this path draws the
    /// map archive alone, which is what `content.event-placed` names as the
    /// largest measured difference on every state whose map reproduces.
    pub live_actors: bool,
}

fn build_scene_with_actors(
    owner: &crate::scene_pass::ordered_alpha_admission::Owner,
    prepared: &PreparedMap,
    actors: &PreparedActors,
    target: CaptureTarget,
    options: SceneOptions,
    facing_hidden: &[(usize, u32)],
) -> io::Result<(
    GeometryView,
    Option<crate::materials::LightBindings>,
    Vec<String>,
)> {
    if let Some(reason) = &prepared.blocked {
        return Err(other(reason.clone()));
    }
    let mut notes = Vec::new();
    let mut lights = match crate::materials::LightBindings::from_packages(
        &prepared.address,
        &[&prepared.scene],
    ) {
        Ok(lights) => lights,
        Err(error) => {
            notes.push(format!(
                    "lighting: {} binds authored lights whose static pose walk refused ({error}), so every record keeps its stored vertex colour",
                    prepared.address
                ));
            None
        }
    };
    if let (Some(bindings), Some(map)) = (&mut lights, &prepared.ambient) {
        bindings.ambient = map.selected(bindings.hemisphere_390(map.manager_310));
        bindings.ambient_source = map.source;
    }

    if let (Some(bindings), Some(rates)) = (&mut lights, &prepared.live_lights) {
        match bindings.apply_live_light_rates(rates.clone()) {
            Ok(rows) => notes.extend(rows),
            Err(error) => notes.push(format!(
                "lighting: the live light rate for {} could not be applied ({error}), so every light keeps scene-tree construction's authored ",
                prepared.address
            )),
        }
    }
    let mut hidden_nodes = prepared.script_hidden_nodes();
    if !hidden_nodes.is_empty() {
        notes.push(format!(
            "script visibility: {} node(s) the slot-2 entry script hides with background visibility are not submitted ({hidden_nodes:?}, as (tree, node))",
            hidden_nodes.len(),
        ));
    }
    // The facing gate's own list, resolved once by the caller at the
    // savestate's camera and shared, so this scene and every report of it
    // agree on one hide list.
    if !facing_hidden.is_empty() {
        hidden_nodes.extend_from_slice(facing_hidden);
        hidden_nodes.sort_unstable();
        hidden_nodes.dedup();
    }
    crate::map_view::apply_hide_probe(prepared.map, &mut hidden_nodes);
    let (actor_packages, actor_live) = actors.packages();
    let mut packages = Vec::new();
    packages
        .try_reserve_exact(actor_packages.len() + 1)
        .map_err(other)?;

    packages.push(crate::scene_pass::ScenePackage {
        model_camera_binding: None,
        renderer_constructor_flags_59d: None,
        prepared_materials: None,
        label: prepared.address.clone(),
        bytes: &prepared.scene,
        filter_capture_mode: Some(prepared.capture_mode),
        position: [0.; 3],
        model_index: 0,
        receiver: prepared.is_receiver(),
        focus: true,
        hidden_nodes: &hidden_nodes,

        palette_morph: lycoris_formats::palette_morph::LiveParameters::default(),
        node_palette_morphs: &[],
        texture_modifiers: &[],
        static_texture_comparison: false,
        colour_rate: [1.0; 4],
        // Not a bust-up clone: this path draws no portrait.
        bustup: None,
    });
    packages.extend(actor_packages);
    let mut live = Vec::new();
    live.try_reserve_exact(actor_live.len() + 1)
        .map_err(other)?;

    live.push(crate::map_view::map_live_placement(prepared));
    live.extend(actor_live);
    let view = GeometryView::new_with_live_scene_owned(
        owner,
        &packages,
        &live,
        target,
        options,
        lights.as_ref(),
    )?;

    Ok((view, lights, notes))
}

/// Run one comparison end to end and write every artefact.
#[allow(clippy::too_many_lines)]
pub fn run(request: &ConsoleCompareRequest) -> Result<(), Box<dyn std::error::Error>> {
    use lycoris_formats::source::{DEFAULT_READ_LIMIT, open_source};
    let state = read_state(&request.state, &request.frame)?;
    let console = Rgba8::load(&request.frame)?;
    if [console.width(), console.height()] != state.display {
        return Err(format!(
            "console_frame_size_mismatch: {} is {}x{} but the GS report says the CRTC read {}x{}; neither side is ever rescaled",
            request.frame.display(),
            console.width(),
            console.height(),
            state.display[0],
            state.display[1]
        )
        .into());
    }
    std::fs::create_dir_all(&request.out)?;
    println!(
        "Savestate {}: map {} (disk {}), {} display {}x{}, draw target {}x{} at FRAME FBP {}, XYOFFSET {:?}, SCISSOR {:?}",
        state.stem,
        state.camera.map,
        state.map_file_number,
        if state.interlaced {
            "interlaced field"
        } else {
            "progressive"
        },
        state.display[0],
        state.display[1],
        state.draw_target[0],
        state.draw_target[1],
        state.frame_fbp,
        state.xyoffset,
        state.scissor,
    );
    println!(
        "World clock: {} ticks -> day frame {:.4} (world-clock value, map update)",
        state.world_clock_ticks, state.day_frame
    );
    {
        use lycoris_engine::world::clock::TimeParts;
        let clock = state.world_clock_state;
        let parts = TimeParts::split(clock.current());
        println!(
            " counters [0x08]={} [0x0C]={}; [cfg] bit 28 (may run) {}, bit 29 (selected) {}, bit 30 (clock 0 running) {}, bit 31 (clock 1 running) {}; the selected counter is day {} {:02}:{:02}:{:02}.{:02}. A session that states world_clock_start_ticks={} reproduces this frame",
            clock.counters[0],
            clock.counters[1],
            clock.enabled,
            clock.selected,
            clock.running[0],
            clock.running[1],
            parts.day,
            parts.hour,
            parts.minute,
            parts.second,
            parts.frame,
            clock.current(),
        );
    }
    println!(
        "Display option: configuration flags = {:#04x}, bit 1 {} -> {:?}; camera aspect ratio {} against the {} this option asks for (relative {:e}, the R5900's chopped rounding); overlay manager {:#010X} = {:#010X} ({}), the 2-D plane's horizontal scale display-option update writes at /. No framebuffer manager register reads this bit: XYOFFSET, SCISSOR and the copy primitive are the same in both modes.",
        state.display_option.config_byte,
        if state.display_option.mode == view::DisplayMode::SixteenNine {
            "set"
        } else {
            "clear"
        },
        state.display_option.mode,
        state.display_option.camera_aspect,
        state.display_option.expected_aspect,
        (state.display_option.camera_aspect - state.display_option.expected_aspect).abs()
            / state.display_option.expected_aspect,
        state.display_option.primitive_group,
        state.display_option.overlay_scale.to_bits(),
        state.display_option.overlay_scale,
    );

    let source = open_source(&request.game_path, DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let archive = catalog::map_archive(
        source.as_ref(),
        state.camera.map,
        DEFAULT_READ_LIMIT as usize,
    )?;
    source.validate_revision(&revision)?;
    let controls = EnvironmentControls {
        day_frame: state.day_frame,
        background: request.background,
        ..EnvironmentControls::default()
    };
    let mut prepared = map_view::prepare(&archive, &controls, DEFAULT_READ_LIMIT as usize)?;

    let play_frames = match prepared.play_frames_from_records(&state.map_object_play_records) {
        Ok(frames) => {
            if !frames.is_empty() {
                println!(
                    "Map object play records: {} of {} map animation record(s) bound to a node of the slot-3 tree (animation value sampling) [{}]",
                    frames.len(),
                    state.map_object_play_records.len(),
                    state
                        .map_object_play_records
                        .iter()
                        .map(|(name, frame)| format!("{name}@{frame}"))
                        .collect::<Vec<_>>()
                        .join(", "),
                );
            }
            frames
        }
        Err(error) => {
            println!(
                "Map object play records: could not be bound to the slot-3 tree ({error}); every played node keeps scene-tree construction's authored channels"
            );
            Vec::new()
        }
    };
    match prepared.map_pose_with_objects_at(state.map_animation_frame, &play_frames) {
        Ok(pose) => {
            if let Some(pose) = &pose {
                println!("Map animation pose: {}", pose.summary());
            }
            prepared.pose = pose;
        }
        Err(error) => println!(
            "Map animation pose: slot 4 could not be posed ({error}); every map node keeps scene-tree construction's authored channels"
        ),
    }
    let live_rate_mode = std::env::var("LYCORIS_LIGHT_RATE").unwrap_or_default();
    let live_rate_off = live_rate_mode.eq_ignore_ascii_case("off");

    let day_only = live_rate_mode.eq_ignore_ascii_case("day");
    if live_rate_off {
        prepared.live_lights = None;
        println!(
            "Live light rate: disabled by LYCORIS_LIGHT_RATE=off; every light keeps scene-tree construction's authored light. This is the before column"
        );
    } else {
        if day_only {
            println!(
                "Live light rate: LYCORIS_LIGHT_RATE=day; only the WLD_ population map setup registers at is evaluated, and map animation clock is ignored"
            );
        }
        let animation = archive.decode_attachment(4, DEFAULT_READ_LIMIT as usize)?;
        match map_view::live_light_rates_with_objects(
            &prepared.lights,
            animation.as_deref(),
            state.day_frame,
            if day_only {
                None
            } else {
                state.map_animation_frame
            },
            if day_only { &[] } else { &play_frames },
        ) {
            Ok(rates) => {
                println!("Live light rate: {}", rates.summary());
                prepared.live_lights = Some(rates);
            }
            Err(error) => println!(
                "Live light rate: slot 4 could not be sampled ({error}); every light keeps scene-tree construction's authored light"
            ),
        }
    }
    let prepared = prepared;
    println!(
        "Map {} ({}): {}",
        prepared.map,
        prepared.address,
        prepared.summary()
    );

    let environment_off = std::env::var_os("LYCORIS_SCENE_ENVIRONMENT")
        .is_some_and(|value| value.to_string_lossy().eq_ignore_ascii_case("off"));
    if environment_off {
        println!(
            "Environment colour: disabled by LYCORIS_SCENE_ENVIRONMENT=off; the frame clears to the viewer backdrop, fog-colour animation is ignored and no shadow volume is faded. This is the before column."
        );
    }
    let fog_anim = match environment_off {
        true => None,
        false => fog_colour_anim_state(&request.state.join("eeMemory.bin"))?,
    };
    match &fog_anim {
        Some(anim) => println!("Fog colour animation: {}", anim.summary()),
        None => println!(
            "Fog colour animation: none live (fog-colour animation is null), so world-fog update's colour is the slot-4 fog colour channel or, with no channel, the map install's own word"
        ),
    }

    {
        let memory = request.state.join("eeMemory.bin");
        let mut found = None;
        for (label, run) in [
            ("usa", MESSAGE_BOX_RUN_USA),
            ("debug", MESSAGE_BOX_RUN_DEBUG),
        ] {
            if let Some(window) = message_box_window(&memory, run)? {
                found = Some((label, window));
                break;
            }
        }
        match found {
            Some((build, window)) => println!(
                "Live message window ({build} message-window update): object {:#010x}, stage {}, rows {}, dialogue state slot {} packet {}, priority {}, timeout {:.1} (0 disables the auto-close), parameter.. {:?}; drawn frame {}x{}, emblem {}x{} at source U0 {}, decoration {}x{}, underline {}x{} at x scale {}",
                window.address,
                window.stage,
                window.rows,
                window.packet[0],
                window.packet[1],
                window.priority,
                window.timeout,
                window.parameter,
                window.frame[0],
                window.frame[1],
                window.emblem[0],
                window.emblem[1],
                window.emblem_u0,
                window.decoration[0],
                window.decoration[1],
                window.underline[0],
                window.underline[1],
                window.underline_scale_x,
            ),
            None => println!(
                "Live message window: none — no object in this savestate carries the class's vtable, so no message-window command window was open when it was frozen"
            ),
        }
    }
    let fog_state = {
        let slot_four = archive.decode_attachment(4, DEFAULT_READ_LIMIT as usize)?;
        let segments = lycoris_formats::chain::segments(&prepared.scene, 65536)?;
        let seed = lycoris_render::ambient::seed_from_package(&segments, 65536, 65536)?;
        let channels = lycoris_render::fog::sample_day_fog(
            slot_four.as_deref(),
            65536,
            lycoris_formats::fas::Limits::default(),
            state.day_frame,
        )?;
        lycoris_render::fog::FogState::resolve_with_anim(
            lycoris_render::fog::record_from_seed(&seed),
            channels,
            fog_anim.as_ref().map(|anim| anim.value),
        )?
    };
    println!("Fog: {}", fog_state.summary());
    for note in &fog_state.notes {
        println!("Fog channel: {note}");
    }
    // `LYCORIS_SCENE_FOG=off` measures the before column from the same build,
    // the way `LYCORIS_SCENE_SHADOWS` did in wave 5. It is a measurement
    // switch, never a policy: the run states which of the two it was.
    let fog_off = std::env::var_os("LYCORIS_SCENE_FOG")
        .is_some_and(|value| value.to_string_lossy().eq_ignore_ascii_case("off"));
    if fog_off {
        println!("Fog: disabled by LYCORIS_SCENE_FOG=off; this is the before column");
    }
    let scene_options = {
        let mut options = request.scene_options;
        options.fog = (!fog_off)
            .then(|| crate::scene_pass::SceneFog::from_state(&fog_state))
            .transpose()?;
        options
    };
    for row in &prepared.unsupported {
        println!("Map preparation: {row}");
    }
    match &prepared.ambient {
        Some(ambient) => println!("Map ambient: {}", ambient.summary()),
        None => println!("Map ambient: not decoded; the light manager keeps its constructed value"),
    }

    let target = CaptureTarget::console_draw_target();
    if [target.width, target.height] != state.draw_target {
        return Err(format!(
            "console_draw_target_mismatch: this path renders {}x{} and the savestate's window is {:?}",
            target.width, target.height, state.draw_target
        )
        .into());
    }
    let descriptor = wgpu::InstanceDescriptor {
        backends: request.backends,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    };
    let compiler_policy = format!("{:?}", descriptor.backend_options.dx12.shader_compiler);
    let instance = wgpu::Instance::new(descriptor);
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let _ordered_alpha_admission = crate::scene_pass::ordered_alpha_admission::qualify(
        &adapter,
        &device,
        &queue,
        compiler_policy,
    );

    let world_path = live_actors::world_report_path(&request.frame, &state.stem);
    let world = match (&world_path, request.live_actors) {
        (Some(path), true) if path.exists() => Some(live_actors::read_world(path)?),
        (Some(path), true) => {
            println!(
                "Live actors: requested but {} does not exist; the map is drawn alone",
                path.display()
            );
            None
        }
        _ => None,
    };
    let actors = match &world {
        Some(world) => {
            if world.map != state.camera.map {
                return Err(format!(
                    "console_world_map_mismatch: {} names map {} and the camera report names {}",
                    world.path.display(),
                    world.map,
                    state.camera.map
                )
                .into());
            }
            live_actors::prepare(source.as_ref(), world, DEFAULT_READ_LIMIT as usize, 1)?
        }
        None => PreparedActors::default(),
    };
    source.validate_revision(&revision)?;
    for line in &actors.skipped {
        println!("Live actor skipped: {line}");
    }
    for actor in &actors.actors {
        println!("Live actor: {}", actor.summary());
        println!(
            " {} track(s), {} unbound, {} refused channel(s), {} pose diagnostic(s){}",
            actor.tracks,
            actor.unbound_tracks,
            actor.refused_channels,
            actor.pose.diagnostics().len(),
            if actor.notes.is_empty() {
                String::new()
            } else {
                format!("; {}", actor.notes.join("; "))
            }
        );
    }
    for note in &actors.notes {
        println!("Live actor note: {note}");
    }

    let gate_camera = GameCamera::new(
        &state.camera.projection,
        state.camera.placement,
        &state.camera.world,
    )?;
    let (facing, facing_refusals) =
        crate::map_workspace::facing_hidden_nodes(&prepared, Some(&gate_camera));
    for refusal in &facing_refusals {
        println!("Map scene: {refusal}");
    }
    if !facing.is_empty() {
        println!("Map scene: {}", crate::map_workspace::facing_note(&facing));
    }
    let (view, lights, notes) = if actors.actors.is_empty() {
        map_view::build_scene(
            &_ordered_alpha_admission,
            &prepared,
            target,
            scene_options,
            None,
            &facing,
        )?
    } else {
        build_scene_with_actors(
            &_ordered_alpha_admission,
            &prepared,
            &actors,
            target,
            scene_options,
            &facing,
        )?
    };
    for note in &notes {
        println!("Map scene: {note}");
    }

    let forced = std::env::var("LYCORIS_DISPLAY_OPTION").ok();
    let mut projection = state.camera.projection;
    let forced_mode = match forced.as_deref() {
        None => None,
        Some("4x3") => Some(view::DisplayMode::FourThree),
        Some("16x9") => Some(view::DisplayMode::SixteenNine),
        Some(other) => {
            return Err(format!(
                "LYCORIS_DISPLAY_OPTION={other} is not 4x3 or 16x9; the option is the console's own configuration byte and this override exists only to measure what it is worth"
            )
            .into());
        }
    };
    if let Some(mode) = forced_mode {
        let zoom_base = view::system_zoom_base(&projection, state.display_option.mode)?;

        projection.ratio_27c = view::system_aspect(
            f32::from(u16::try_from(state.draw_target[0])?),
            f32::from(u16::try_from(state.draw_target[1])?),
        );
        view::apply_system_zoom(&mut projection, mode, zoom_base)?;
        println!(
            "Display option FORCED to {mode:?} by LYCORIS_DISPLAY_OPTION: this savestate's byte is {:#04x} ({:?}), zoom_base recovered as {zoom_base} from zoom {} and zoom multiplier {}, giving zoom {} and aspect ratio {}. This is a measurement control and not a console comparison configuration.",
            state.display_option.config_byte,
            state.display_option.mode,
            state.camera.projection.scale_258,
            state.camera.projection.angle_260,
            projection.scale_258,
            projection.ratio_27c,
        );
    }
    // What the rest of this run draws in: the console's own option unless the
    // control above replaced it.
    let effective_option = DisplayOptionState {
        mode: forced_mode.unwrap_or(state.display_option.mode),
        overlay_scale: forced_mode.map_or(state.display_option.overlay_scale, |mode| {
            mode.overlay_horizontal_scale()
        }),
        camera_aspect: projection.ratio_27c,
        ..state.display_option
    };
    let camera = GameCamera::new(&projection, state.camera.placement, &state.camera.world)?;
    println!(
        "Console camera: live projection scale {} against this port's {}, near {} far {}; the draw target is the camera's own window, so there is no letterbox viewport",
        state.camera.stored_scale_x,
        camera.screen_scales()[0],
        camera.near(),
        camera.far(),
    );
    // Where the prepared scene is against where the camera is. A console
    // comparison is only meaningful if the two are in the same world, so the
    // report states the scene's own bounds and the eye rather than assuming it.
    let centre = view.scene().center();
    let extent = view.scene().extent();
    let eye = crate::scene_pass::camera_eye(&camera);
    let framing = format!(
        "scene centre {centre:?} extent {extent}, camera eye {eye:?}, scene centre projected to the GS window {:?} of {:?}",
        camera.project_to_window(centre)?,
        state.draw_target,
    );
    println!("Framing: {framing}");
    // Where each live character's own node origin lands in this render, against
    // where the world report's own projection put it. The report projects
    // through the savestate's `+0x2C0`/`+0x300` matrices and this projects
    // through `GameCamera`, so an agreement is two independent routes from the
    // same camera to the same pixel, and a disagreement is a placement defect
    // rather than a rendering one.
    let mut placements = Vec::new();
    for actor in &actors.actors {
        let origin = [
            actor.root.world[0][3],
            actor.root.world[1][3],
            actor.root.world[2][3],
        ];
        let projected = camera.project_to_window(origin)?;
        let offset = camera.gs_offset();
        let line = match projected {
            Some(window) => {
                let draw = [window[0] - offset[0], window[1] - offset[1]];
                let frame = [
                    draw[0] * state.display[0] as f32 / state.draw_target[0] as f32,
                    draw[1] * state.display[1] as f32 / state.draw_target[1] as f32,
                ];
                // The report has no pixel for an origin behind its own eye, so
                // the deviation is only stated where both routes produced one.
                let deviation = actor.draw_target_pixel.map(|reported| {
                    (draw[0] - reported[0])
                        .abs()
                        .max((draw[1] - reported[1]).abs())
                });
                format!(
                    "slot {} number {}: origin {origin:?} projects to draw-target pixel ({:.2}, {:.2}) and frame pixel ({:.1}, {:.1}); the world report's own projection is {} / {}, deviation {}",
                    actor.character_slot,
                    actor.number,
                    draw[0],
                    draw[1],
                    frame[0],
                    frame[1],
                    super::live_actors::ActorPackage::pixel_text(actor.draw_target_pixel),
                    super::live_actors::ActorPackage::pixel_text(actor.frame_pixel),
                    match deviation {
                        Some(value) => format!("{value:.4} px"),
                        None => "not compared, the report has no pixel".to_owned(),
                    },
                )
            }
            None => format!(
                "slot {} number {}: origin {origin:?} is behind the eye, so it has no window coordinate; its geometry is still submitted and clipped. The world report agrees: its own projection is {}",
                actor.character_slot,
                actor.number,
                super::live_actors::ActorPackage::pixel_text(actor.frame_pixel),
            ),
        };
        println!("Live actor placement: {line}");
        placements.push(line);
    }

    let casters = view.scene().shadows.len();
    let shadows =
        match map_view::prepare_shadows(&prepared, view.scene(), lights.as_ref(), Some(&camera)) {
            Ok(shadows) => shadows,
            Err(error) => {
                println!("Scene shadow: refused: {error}");
                map_view::MapShadows::none(casters)
            }
        };
    for diagnostic in &shadows.plan.diagnostics {
        println!("Scene shadow: {diagnostic}");
    }
    for branch in &shadows.branches {
        println!("Scene shadow branch: {branch}");
    }
    for draw in &shadows.plan.draws {
        println!(
            "Scene shadow volume: caster node {}, manager light {}, plane {:?}, rgb {:?}, alpha {}, {} volume vertices",
            draw.caster_node,
            draw.light_index,
            draw.plane,
            draw.rgb,
            draw.alpha,
            draw.vertices.len(),
        );
    }

    let mut shadows = shadows;
    if !fog_off && !environment_off {
        let (a, b) = fog_state.coefficients();
        let colour = fog_state.colour_bytes();
        for index in 0..shadows.plan.draws.len() {
            let caster = shadows.plan.draws[index].caster;
            let Some(depth) = view
                .scene()
                .shadows
                .get(caster)
                .and_then(|retained| caster_view_depth(retained, camera.view()))
            else {
                continue;
            };
            let Some(t) = fog_state
                .enabled()
                .then(|| lycoris_render::fog::volume_fade(a, b, depth))
                .flatten()
            else {
                continue;
            };
            let before = shadows.plan.draws[index].rgb;
            let after = lycoris_render::fog::fade_volume_colour(before, colour, t);
            shadows.plan.draws[index].rgb = after;
            println!(
                "Scene shadow fade: caster {caster} at view depth {depth:.1} -> t {t:.5}, rgb {before:?} -> {after:?} toward FOGCOL {colour:?}"
            );
        }
    }
    // The render target *is* the GS window, so the viewport is the whole target
    // and nothing is letterboxed: `window_projection` already maps
    // `+0x290..+0x2A0` onto NDC, and the console's own 16:9 is anamorphic.
    let ([clear_r, clear_g, clear_b], clear_alpha) = fog_state.clear_colour();
    let background = if environment_off {
        println!(
            "Frame clear: the viewer backdrop {:?}",
            request.background.rgb
        );
        map_view::clear_colour(request.background)
    } else {
        println!(
            "Frame clear: ({clear_r}, {clear_g}, {clear_b}) alpha {clear_alpha} from {} — clear-colour update hands clear-state update the same RGB it writes to camera clear colour, and that fills the three clear buffers and framebuffer manager",
            fog_state.environment_source.name(),
        );
        wgpu::Color {
            r: f64::from(clear_r) / 255.,
            g: f64::from(clear_g) / 255.,
            b: f64::from(clear_b) / 255.,
            a: 1.,
        }
    };
    let focus = focus_state(&request.state.join("eeMemory.bin"))?;
    if focus.active() {
        println!(
            "Depth of field: camera enabled flag {} / filter mode {}, focus focus distance {:.4}, F aperture {:.4}, projection scale {:.4} over a {:.0}-wide window -> depth-of-field filter near blur radius {} / far blur radius {} (camera update -, script opcode 0x5A)",
            u8::from(focus.behind),
            u8::from(focus.front),
            focus.focus_distance,
            focus.f_value,
            focus.scale_x,
            focus.window_width,
            focus.layers_behind(),
            focus.layers_front(),
        );
    } else {
        println!(
            "Depth of field: camera enabled flag is clear in this savestate, so camera update zeroes depth-of-field filter near blur radius/ far blur radius and no filter runs"
        );
    }
    let frame = FrameRequest {
        projected: &[],
        clip: camera.wgpu_clip()?,
        view: *camera.view(),
        viewport: None,
        background,
        shadows: &[],
        camera: Some(&camera),

        focus: Some(focus),
        shadow_clip: None,
    };
    let shadow_volumes = view.render_scene_shadows_frame(
        &device,
        &queue,
        &frame,
        &shadows.plan,
        crate::shadow_pass::SCENE_COUNTER_SETUP,
    )?;
    let (resolve_at, submissions) = view.scene().resolve_point();
    println!(
        "Scene pass: {} paint items, {} depth-writing, {} distinct pipelines, {} triangles rejected by the near-plane stage, {casters} retained casters; shadow resolve point {resolve_at:?} of {submissions}",
        view.scene().stats.items,
        view.scene().stats.depth_writing,
        view.scene().stats.distinct_pipelines,
        view.scene().rejected_triangles(),
    );
    println!(
        "Scene shadow pass (map-terrain planes, {} sample): {}; {shadow_volumes} batches at the resolve point",
        target.sample_count,
        shadows.summary(casters),
    );
    // A prepared volume that draws nothing and a volume that draws and counts
    // nothing are different failures, so the counter pass's own scissors and
    // draw counts are reported rather than left to a pixel diff.
    for (index, (row, draw)) in view
        .shadow_batch_rows()
        .iter()
        .zip(&shadows.plan.draws)
        .enumerate()
    {
        let bounds = |points: &[[f32; 3]]| {
            let mut low = [f32::INFINITY; 3];
            let mut high = [f32::NEG_INFINITY; 3];
            for point in points {
                for axis in 0..3 {
                    low[axis] = low[axis].min(point[axis]);
                    high[axis] = high[axis].max(point[axis]);
                }
            }
            (low, high)
        };
        let (low, high) = bounds(&draw.vertices);
        let source = view
            .scene()
            .shadows
            .get(draw.caster)
            .map(|caster| bounds(&caster.vertices));
        println!(
            "Scene shadow volume batching: caster node {} light {}: {row}; extruded world box {low:?}..{high:?}, source mesh box {source:?} (draw {index})",
            draw.caster_node, draw.light_index,
        );
    }
    let draw_stats = view.shadow_draw_stats();
    println!(
        "Scene shadow counter draws: {} issued, {} skipped for an empty scissor, {} scissor set(s), {} transform set(s), {} vertex-buffer set(s)",
        draw_stats.draw_calls,
        draw_stats.empty_scissors,
        draw_stats.scissor_sets,
        draw_stats.transform_sets,
        draw_stats.vertex_sets,
    );

    let (fade, screen_adjust) = overlay_state(&request.state.join("eeMemory.bin"))?;
    let mut outcome = OverlayOutcome {
        fade: fade.clone(),
        screen_adjust: Some(screen_adjust),
        ..OverlayOutcome::default()
    };
    println!(
        "Screen adjust: config bytes {:?} with gain {:#04x} give products {:?}; a channel is only drawn when its product differs from 128 (screen-adjust update), so {} channel(s) submit a quad",
        screen_adjust.channels,
        screen_adjust.gain,
        screen_adjust.products,
        screen_adjust.active(),
    );
    let mut items = Vec::new();
    match &fade {
        Some(state) => {
            let corners = state.corners()?;
            outcome.fade_corners = Some(corners);
            println!("Colour fade: {}", state.summary());
            println!(
                "Colour fade corners (colour-fade update, elapsed before increment): {corners:08X?}",
            );
            items.push(overlay::fade_quad(corners, 0));
        }
        None => println!(
            "Colour fade: none live — fade manager's colour slot has no primitive helper, which is colour-fade update returning at "
        ),
    }
    let placement = overlay::Placement::draw_target([target.width, target.height])?;

    let message = live_message_overlay(request, &state, source.as_ref(), &placement, 1)?;
    source.validate_revision(&revision)?;
    for line in &message.state {
        println!("{line}");
    }
    for run in &message.runs {
        println!("Live message run: {}", run.summary());
    }
    for diagnostic in &message.diagnostics {
        println!(
            "Live message not composited [{}]: {}",
            diagnostic.code, diagnostic.summary
        );
    }
    for sequence in &message.sprite_sequences {
        println!("Live sprite sequence: {}", sequence.summary());
        for primitive in &sequence.primitives {
            println!(" {}", primitive.summary());
        }
    }
    outcome.sprite_sequences = message
        .sprite_sequences
        .iter()
        .map(crate::live_message::SpriteSequenceReport::summary)
        .collect();
    outcome.sprite_disagreements = message
        .sprite_sequences
        .iter()
        .map(crate::live_message::SpriteSequenceReport::disagreements)
        .sum();
    outcome.message_items = message.items.len();
    outcome.message_runs = message.runs.clone();
    outcome.message_diagnostics = message.diagnostics.clone();
    outcome.message_placement_deviation = message
        .runs
        .iter()
        .filter_map(|run| run.placement_deviation)
        .fold(None, |worst: Option<f64>, value| {
            Some(worst.map_or(value, |current| current.max(value)))
        });
    let overlay_images = message.images.clone();

    let squeezed = effective_option.mode.overlay_horizontal_scale() != 1.0;
    let mut wide_items = 0usize;
    for item in &message.items {
        let mut item = item.clone();
        if item.space == overlay::Space::Plane && squeezed {
            item.rect = view::overlay_wide_plane_rect(effective_option.mode, item.rect);
            wide_items += 1;
        }
        items.push(item);
    }
    outcome.overlay_scale = effective_option.overlay_scale;
    outcome.wide_items = wide_items;
    if squeezed {
        println!(
            "Overlay widescreen: {wide_items} of {} message item(s) squeezed horizontally by {:#010X} about the plane centre; the colour fade and the screen-adjust quad are not (no config read at screen adjustment's flat-quad construction,)",
            message.items.len(),
            effective_option.overlay_scale.to_bits(),
        );
    }
    let draw_path = request.out.join(format!("{}.draw.png", state.stem));
    if items.is_empty() {
        view.export_png(&device, &queue, &draw_path)?;
    } else {
        // The scene alone is kept beside the composited frame, and every pixel
        // of the composite is checked against `overlay::composite_pixel`, the
        // integer GS oracle — the same rule `check_overlay_arithmetic` enforces,
        // measured here on the picture that is actually compared.
        let scene_path = request.out.join(format!("{}.scene.png", state.stem));
        let scene_raster = Rgba8::new(
            target.width,
            target.height,
            view.read_pixels(&device, &queue)?,
        )?;
        scene_raster.save(&scene_path)?;
        overlay::submission_order(&mut items);
        outcome.items = items.len();

        let split = cpu_composite_tail(&items, &overlay_images);
        let (gpu_items, cpu_items) = items.split_at(split);
        if !gpu_items.is_empty() {
            let mut pass = crate::overlay_pass::OverlayPass::new(&device, &queue)?;
            let frame = view.composite_overlay(
                &device,
                &queue,
                &mut pass,
                &placement,
                gpu_items,
                &overlay_images,
            )?;
            outcome.gpu_items = frame.items;
            outcome.drawn += frame.drawn;
        }
        // Read the draw target back — after whatever the GPU pass drew and
        // before the copy — and finish the flat items in integer arithmetic.
        let raster = Rgba8::new(
            target.width,
            target.height,
            view.read_pixels(&device, &queue)?,
        )?;
        for item in cpu_items {
            let covered = item
                .pixels(&placement)
                .span(target.width, target.height)
                .is_some();
            outcome.drawn += usize::from(covered);
            outcome.cpu_items.push(format!(
                "{} priority {} sequence {}{}",
                item.kind.name(),
                item.priority,
                item.sequence,
                if covered { "" } else { " (clipped away)" }
            ));
        }
        let composited = composite_on_cpu(&raster, cpu_items, &placement, &overlay_images)?;
        composited.save(&draw_path)?;

        if items.iter().all(overlay::OverlayItem::oracle_ready) {
            outcome.checked_pixels = (target.width as usize) * (target.height as usize);
            for y in 0..target.height {
                for x in 0..target.width {
                    let (Some(before), Some(after)) =
                        (scene_raster.pixel(x, y), composited.pixel(x, y))
                    else {
                        return Err(format!("overlay check: no pixel at ({x}, {y})").into());
                    };
                    let expected = overlay::composite_pixel(
                        &items,
                        &placement,
                        [x, y],
                        [before[0], before[1], before[2]],
                        |item, reference| {
                            let image = overlay_images
                                .iter()
                                .find(|image| image.key == reference.key)?;
                            let [u, v] =
                                overlay::nearest_texel(item, &placement, [x, y], image.dimensions)?;
                            let row = (v as usize).checked_mul(image.dimensions[0] as usize)?;
                            image.pixels.get(row + u as usize).copied()
                        },
                    )?;
                    let deviation = (0..3)
                        .map(|channel| after[channel].abs_diff(expected[channel]))
                        .max()
                        .unwrap_or(0);
                    if deviation != 0 {
                        outcome.deviating_pixels += 1;
                        outcome.max_deviation = outcome.max_deviation.max(deviation);
                    }
                }
            }
        }
        println!(
            "Overlay pass: {} item(s), {} drawn, over the whole {}x{} plane box {:?}; {} on the GPU, {} composited on the CPU with overlay::composite_pixel [{}]",
            outcome.items,
            outcome.drawn,
            target.width,
            target.height,
            placement.plane,
            outcome.gpu_items,
            outcome.cpu_items.len(),
            outcome.cpu_items.join("; "),
        );
        if outcome.checked_pixels == 0 {
            println!(
                "Overlay check: not evaluated — a textured item is present and this path supplies no texel to overlay::composite_pixel"
            );
        } else {
            println!(
                "Overlay check: against overlay::composite_pixel {} of {} pixels deviate, worst {}",
                outcome.deviating_pixels, outcome.checked_pixels, outcome.max_deviation,
            );
        }
    }
    let draw = Rgba8::load(&draw_path)?;
    let geometry = blit_geometry(&state, request.field);
    println!("Final blit: {}", geometry.summary());
    let rust = console::blit(&draw, &geometry, [0, 0, 0, 255])?;
    let rust_path = request.out.join(format!("{}.rust.png", state.stem));
    rust.save(&rust_path)?;

    let hud = Mask::load(&request.mask)?;
    let mut hud_masked = image::compare_with_mask(&console, &rust, &hud)?;
    hud_masked.expected_path = Some(request.frame.display().to_string());
    hud_masked.actual_path = Some(rust_path.display().to_string());
    let heatmap_path = request.out.join(format!("{}.heatmap.png", state.stem));
    image::heatmap(&console, &rust, hud_masked.p99.max(2))?.save(&heatmap_path)?;
    println!(
        "HUD-masked: MAE {:.6}, p99 {}, max {}, {} of {} measured pixels differ",
        hud_masked.mae,
        hud_masked.p99,
        hud_masked.max_error,
        hud_masked.differing_pixels,
        hud_masked.pixels - hud_masked.masked_pixels,
    );

    // Console-only content: a caller-supplied mask, or an estimate from the
    // heatmap. Either way the rectangles are named as excluded content and the
    // unexcluded comparison above stays in the report.
    let (excluded_regions, global_difference) = match &request.extra_mask {
        Some(path) => (
            Mask::load(path)?
                .regions
                .into_iter()
                .filter(|region| region.applies_to(console.width(), console.height()))
                .collect::<Vec<_>>(),
            Vec::new(),
        ),
        None => {
            let estimate =
                console::estimate_excluded_regions(&console, &rust, Some(&hud), &request.excluded)?;
            for rect in &estimate.global {
                println!(
                    "Global difference: a {}x{} component at ({}, {}) covers more than {}% of the frame, so it is not console-only content and nothing is excluded for it — the two pictures disagree across the picture",
                    rect[2], rect[3], rect[0], rect[1], request.excluded.maximum_frame_percent
                );
            }
            (estimate.regions, estimate.global)
        }
    };
    let (inside, total) = console::error_inside(&console, &rust, Some(&hud), &excluded_regions)?;
    let excluded_error_share = if total == 0 {
        0.
    } else {
        inside as f64 / total as f64
    };
    let mut content_masked = None;
    let mut excluded_pixel_share = 0.;
    if excluded_regions.is_empty() {
        println!("Excluded content: no region reached the estimator's thresholds");
    } else {
        let mut regions = hud.regions.clone();
        regions.extend(excluded_regions.iter().cloned());
        let combined = Mask::new(
            format!(
                "{} Plus {} rectangle(s) of console-only content this render cannot draw; those pixels are excluded, which is not agreement.",
                hud.note,
                excluded_regions.len()
            ),
            regions,
        )?;
        let mask_path = request
            .out
            .join(format!("{}.excluded-content.mask.json", state.stem));
        combined.save(&mask_path)?;
        let mut report = image::compare_with_mask(&console, &rust, &combined)?;
        report.expected_path = Some(request.frame.display().to_string());
        report.actual_path = Some(rust_path.display().to_string());
        excluded_pixel_share = (report
            .masked_pixels
            .saturating_sub(hud_masked.masked_pixels)) as f64
            / (hud_masked.pixels - hud_masked.masked_pixels) as f64;
        let content_heatmap = request
            .out
            .join(format!("{}.heatmap-content-excluded.png", state.stem));
        image::heatmap(&console, &rust, report.p99.max(2))?.save(&content_heatmap)?;
        println!(
            "With {} console-only rectangle(s) excluded: MAE {:.6}, p99 {}, max {}; those rectangles carry {:.2}% of the HUD-masked error over {:.2}% of the measured pixels",
            excluded_regions.len(),
            report.mae,
            report.p99,
            report.max_error,
            excluded_error_share * 100.,
            excluded_pixel_share * 100.,
        );
        for region in &excluded_regions {
            println!(
                " excluded content {}: {}x{} at ({}, {})",
                region.name, region.width, region.height, region.x, region.y
            );
        }
        content_masked = Some(report);
    }

    let grid = console::grid_breakdown(&console, &rust, Some(&hud), GRID_ROWS, GRID_COLUMNS)?;
    for cell in grid.worst(3) {
        println!(
            " worst cell row {} column {} at {:?}: MAE {:.4}, max {}, {:.2}% of the frame's error",
            cell.row,
            cell.column,
            cell.rect,
            cell.mae,
            cell.max_error,
            cell.error_share * 100.
        );
    }

    let facts = view.scene_facts_with_shadows(
        crate::effects_report::SceneKind::Map,
        prepared.address.clone(),
        shadow_volumes,
        shadows.unselected,
    );
    let info = adapter.get_info();
    let graphics = crate::effects_report::GraphicsFacts {
        requested_backend: request.requested_backend.clone(),
        actual_backend: format!("{:?}", info.backend),
        adapter: info.name.clone(),
        // The GS has no MSAA: one sample is the console's own rasteriser, not a
        // reduction, so requested and obtained agree and no `msaa.sample-count`
        // row is produced.
        requested_samples: target.sample_count,
        obtained_samples: target.sample_count,
        surface_format: format!("{:?}", crate::scene_pass::COLOUR_FORMAT),
        offscreen_size: [target.width, target.height],
    };
    let mut reduced_effects: Vec<String> = {
        let mut facts = facts;
        facts.game_projection = true;
        facts.game_near_plane = true;
        crate::effects_report::report(&graphics, Some(&facts))
            .into_iter()
            .map(|entry| format!("{}: {}", entry.code, entry.summary))
            .collect()
    };
    for reference in view.scene().unresolved_materials() {
        reduced_effects.push(format!("materials.unresolved: {}", reference.summary()));
    }
    let attributed = attribute(
        &prepared,
        &excluded_regions,
        &global_difference,
        excluded_error_share,
        &reduced_effects,
        &outcome,
        &actors,
        &shadows,
        casters,
        (!fog_off).then(|| {
            (
                &fog_state,
                view.scene().stats.fogged_packages,
                view.scene().stats.fogged_records,
            )
        }),
        !environment_off,
        effective_option,
    );
    for cause in &attributed {
        println!(
            "Attributed: {} ({}){}",
            cause.code,
            cause.summary,
            cause
                .error_share
                .map(|share| format!(", {:.2}% of the measured error", share * 100.))
                .unwrap_or_else(|| ", share not separated".to_owned()),
        );
    }

    let report = ConsoleCompareReport {
        schema: console::CONSOLE_COMPARE_SCHEMA.to_owned(),
        savestate: state.stem.clone(),
        map_id: state.camera.map,
        map_file_number: state.map_file_number,
        world_clock_ticks: u64::from(state.world_clock_ticks),
        day_frame: state.day_frame,
        day_frame_source:
            "world-clock value in this savestate's eeMemory.bin, divided by 43563.0 as map update does. The console's world-clock HUD line prints the same clock."
                .to_owned(),
        backend: format!("{:?}", info.backend),
        adapter: info.name.clone(),
        driver: (!info.driver.is_empty()).then(|| {
            format!("{} {}", info.driver, info.driver_info)
                .trim()
                .to_owned()
        }),
        draw_target: state.draw_target,
        xyoffset: state.xyoffset,
        scissor: state.scissor,
        sample_count: target.sample_count,
        blit: geometry,
        console_frame: FrameRecord::new(&request.frame, &console),
        rust_frame: FrameRecord::new(&rust_path, &rust),
        rust_draw_target: FrameRecord::new(&draw_path, &draw),
        hud_masked,
        content_masked,
        excluded_regions,
        global_difference,
        excluded_error_share,
        excluded_pixel_share,
        grid,
        attributed,
        reduced_effects,
        notes: vec![
            format!(
                "Backend selection: requested {}; created {:?} on {}.",
                request.requested_backend, info.backend, info.name
            ),
            match forced_mode {
                None => format!(
                    "Display option: configuration flags = {:#04x} -> {:?}, this savestate's own value. camera aspect ratio {} against the {} the option asks for; overlay horizontal scale = {:#010X}. camera zoom calculation is the only projection consumer; no framebuffer manager function reads the bit, so XYOFFSET, SCISSOR and frame copy are identical in both modes.",
                    state.display_option.config_byte,
                    state.display_option.mode,
                    state.display_option.camera_aspect,
                    state.display_option.expected_aspect,
                    state.display_option.overlay_scale.to_bits(),
                ),
                Some(mode) => format!(
                    "Display option FORCED to {mode:?} by LYCORIS_DISPLAY_OPTION. This savestate's own byte is {:#04x} ({:?}); the lens was re-run through view::apply_system_zoom on the zoom_base recovered from zoom and zoom multiplier, giving zoom {} and aspect ratio {}. A measurement control, not a console comparison configuration.",
                    state.display_option.config_byte,
                    state.display_option.mode,
                    projection.scale_258,
                    projection.ratio_27c,
                ),
            },
            format!(
                "Fog: {}. Its parameters are the map's own FSS opcode-4 record (scene-tree construction) after world-fog update evaluated the slot-4 fog colour/fog near distance/fog far distance channels at this day frame; {} package(s) and {} submission(s) carry a non-constant XYZF2 F lane.",
                fog_state.summary(),
                view.scene().stats.fogged_packages,
                view.scene().stats.fogged_records,
            ),
            format!(
                "Rendered at the console's own draw target {}x{} with sample count {}: the GS has no MSAA, so this capture is deliberately not the 1280x720 4x M2 gate configuration and cannot back the gate.",
                target.width, target.height, target.sample_count
            ),
            format!(
                "Camera: the savestate's own camera, projection scale {} against this port's {}, near {}, far {}. The render target is the camera's window.., so the viewport is the whole target and nothing is letterboxed.",
                state.camera.stored_scale_x,
                camera.screen_scales()[0],
                camera.near(),
                camera.far(),
            ),
            format!(
                "Scene: {} paint items, {} depth-writing, {} second passes, {} distinct pipelines, {} triangles rejected by the CPU near-plane stage, {} nodes hidden at spawn, {} retained casters of which {} selected a light. Shadow pass: {shadow_volumes} counter/prime/volume/resolve batches at PaintList::shadow_resolve_index {:?} of {}, on the {}x{} draw target at sample count {} — the volume, counter, stencil and resolve pipelines take the sample count as a parameter, so this is the same pass the 1280x720 4x captures run, at the GS's own one sample. {}",
                view.scene().stats.items,
                view.scene().stats.depth_writing,
                view.scene().stats.second_passes,
                view.scene().stats.distinct_pipelines,
                view.scene().rejected_triangles(),
                view.scene().stats.hidden_at_spawn,
                casters,
                shadows.plan.selected,
                view.scene().resolve_point().0,
                view.scene().resolve_point().1,
                target.width,
                target.height,
                target.sample_count,
                shadows.summary(casters),
            ),
            format!(
                "Framing: {framing}. The camera is the savestate's own, so a scene centre that projects inside the window means the two pictures look at the same place.",
            ),
            format!(
                "Map preparation: {}. {} node(s) hidden at spawn and {} hidden by the slot-2 entry script's background visibility are both skipped at submission ({} paint item(s) over {} node(s) dropped by ScenePackage::hidden_nodes); the engine's own hides are in effect before any gameplay frame, because map setup starts that type-3 script and map transition blocks at until no type-3 script runs.",
                prepared.summary(),
                prepared.report.hidden_at_spawn,
                prepared.report.hidden_by_script,
                view.scene().stats.hidden_by_script_items,
                view.scene().stats.hidden_by_script_nodes,
            ),
            match (&outcome.fade, outcome.fade_corners) {
                (Some(fade), Some(corners)) => format!(
                    "Overlay: {}. Corners {corners:08X?} from colour-fade update, which draws with the stored elapsed before incrementing it, so the frame in the draw target used this value or one delta earlier. Composited over the 576x416 draw target and before the copy, because overlay target selection scales the 640x480 plane by the antialiased magnitudes 576/640 and 416/480. {} item(s), {} drawn; {} on the GPU and {} composited on the CPU with overlay::composite_pixel's integer rule [{}], which is a console-comparison departure from the product path and is why the GS's truncating ALPHA_2 = 0x44 is reproduced exactly rather than rounded once by a Rgba8Unorm blend. {} of {} pixels deviate from that rule, worst {}.",
                    fade.summary(),
                    outcome.items,
                    outcome.drawn,
                    outcome.gpu_items,
                    outcome.cpu_items.len(),
                    outcome.cpu_items.join("; "),
                    outcome.deviating_pixels,
                    outcome.checked_pixels,
                    outcome.max_deviation,
                ),
                _ => "Overlay: no 2-D item was produced. fade manager's colour slot holds no primitive helper, which is colour-fade update returning, and every screen-adjust channel is the identity 128."
                    .to_owned(),
            },
            match world.as_ref() {
                Some(world) => format!(
                    "Live actors: {} of {} live character(s) submitted from {}, {} skipped [{}]. Each is placed by its own hierarchical object (transform calculation, translation in the w lanes) as scene-tree construction's category-3 runtime root, posed at character animation from the clip word (slot << 24) | index resolved through the attached data slot's packed set (kind << 10) | member (animation loading), CPU-skinned through lycoris_assets::skin, and lit from the map's own bindings. A worn weapon is its own live character whose transform already carries the wearer's hand transform (equipment character creation, equipment rendering), so no hand-node attachment is performed. Placements: {}",
                    actors.actors.len(),
                    world.characters.len(),
                    world.path.display(),
                    actors.skipped.len(),
                    actors.skipped.join("; "),
                    placements.join(" | "),
                ),
                None => "Live actors: none — no world report was read, so this render draws the map archive alone and every character in the console frame is absent content."
                    .to_owned(),
            },
            format!(
                "Source {} at revision {}; map package sha256 {}.",
                request.game_path.display(),
                lycoris_validation::capture::provenance_sha256(&revision)?,
                lycoris_core::sha256::Sha256::digest_hex(&prepared.scene),
            ),
            "The 16:9 mode is anamorphic: no code in frame copy, antialias copy construction or frame presentation reads an aspect flag, and the 16:9 frame is a full 640x448 with no black rows. camera zoom calculation reads the dereferenced config byte configuration flags bit 1 (lbu, isolated, branch), which IS set in '7 - 16x9 Map312' (0x03 against 0x01 elsewhere) and matches its ratio_27c of 1.375661 — so the mode is on and the picture is still squeezed. view::ViewerPolicy::Letterbox's [56, 336] is a named viewer departure and is off by default; nothing here applies it."
                .to_owned(),
        ],
    };
    let report_path = request
        .out
        .join(format!("{}.console-compare.json", state.stem));
    report.save(&report_path)?;
    println!("Console comparison report: {}", report_path.display());
    device.poll(wgpu::PollType::wait_indefinitely())?;
    Ok(())
}

/// Name the causes of the difference, worst measurable first.
///
/// Only the excluded-content share is separated by measurement. Everything else
/// is a **named** cause carried from the scene's own reduced-effects report and
/// from what this pipeline does not model, with `error_share` left null rather
/// than given a number nothing produced.
#[allow(clippy::too_many_arguments)]
fn attribute(
    prepared: &PreparedMap,
    excluded: &[MaskRegion],
    global: &[[u32; 4]],
    excluded_share: f64,
    reduced_effects: &[String],
    overlay: &OverlayOutcome,
    actors: &PreparedActors,
    shadows: &map_view::MapShadows,
    casters: usize,
    // The fog this run drew with and how much of the scene carried it, or
    // `None` when `LYCORIS_SCENE_FOG=off` measured the before column.
    fog: Option<(&lycoris_render::fog::FogState, usize, usize)>,
    // False when `LYCORIS_SCENE_ENVIRONMENT=off` measured the before column:
    // the engine's clear colour, the `+0x2C0` animation and the volume fade
    // were all held back, so none of them is a cause of *this* picture.
    environment_applied: bool,

    display: DisplayOptionState,
) -> Vec<AttributedDifference> {
    let mut causes = Vec::new();
    if display.mode == view::DisplayMode::SixteenNine {
        causes.push(AttributedDifference {
            code: "widescreen.applied".to_owned(),
            summary: format!(
                "the configuration byte is {:#04x}, bit 1 set, so this frame is the console's 16:9 picture: camera zoom and aspect ratio carry the widescreen zoom and the {:#010X} aspect gain, and the 2-D plane is squeezed horizontally by {:#010X} for the {} item(s) whose producer opts in",
                display.config_byte,
                view::WIDESCREEN_ASPECT_GAIN.to_bits(),
                display.overlay_scale.to_bits(),
                overlay.wide_items,
            ),
            evidence: "The display option changes camera zoom and aspect ratio, and scales overlay X coordinates for opted-in primitives. The framebuffer copy, scissor and draw environment stay the same in both display modes."
                .to_owned(),
            error_share: None,
        });
    }
    // The entry script's own visibility is applied at submission now, so this
    // is a *residual*: what the union-of-mode-1-calls approximation cannot say,
    // not the whole hide list being ignored.
    if prepared.report.hidden_by_script != 0 {
        causes.push(AttributedDifference {
            code: "map.script-visibility-approximated".to_owned(),
            summary: format!(
                "{} node(s) the slot-2 entry script hides with background visibility are resolved and skipped at submission, but the script is scanned, not run",
                prepared.report.hidden_by_script
            ),
            evidence: "The inspector collects explicit node-visibility commands in file order without evaluating branches. Commands targeting the running script object are skipped. Map initialization applies visibility before gameplay begins."
                .to_owned(),
            error_share: None,
        });
    }
    if !global.is_empty() {
        causes.push(AttributedDifference {
            code: "picture.global-difference".to_owned(),
            summary: format!(
                "{} difference component(s) cover more of the frame than any object could, so the two pictures disagree across the picture rather than in places",
                global.len()
            ),
            evidence: format!(
                "Components {global:?} exceeded the excluded-content estimator's frame share, so none of them was excluded and the honest number is the HUD-masked one."
            ),
            error_share: None,
        });
    }
    if !excluded.is_empty() {
        causes.push(AttributedDifference {
            code: if actors.actors.is_empty() {
                "content.event-placed".to_owned()
            } else {
                "content.excluded-residual".to_owned()
            },
            summary: if actors.actors.is_empty() {
                format!(
                    "{} region(s) of console content this scene does not place — characters and NPCs are put in the map by events (M3), and this render draws the map archive alone",
                    excluded.len()
                )
            } else {
                format!(
                    "{} region(s) the estimator still separates with {} live character(s) drawn; what remains inside them is not absent content but a differing one",
                    excluded.len(),
                    actors.actors.len()
                )
            },
            evidence: if actors.actors.is_empty() {
                "Estimated from the difference heatmap and listed as excluded content in this report; map_view::build_scene submits the slot-3 chain only, with no character package and no event placement."
                    .to_owned()
            } else {
                "Estimated from the difference heatmap. The live characters this savestate's character manager array holds are drawn (live_actors.rs), so a rectangle that survives is a difference in what is drawn there — pose, skin, lighting or shadow — rather than nothing being drawn at all."
                    .to_owned()
            },
            error_share: Some(excluded_share),
        });
    }
    let named = |code: &str, summary: &str, evidence: &str| AttributedDifference {
        code: code.to_owned(),
        summary: summary.to_owned(),
        evidence: evidence.to_owned(),
        error_share: None,
    };
    // The 2-D pass runs; what is named here is only what it could not produce.
    // A producer this milestone does not run supplies no item, and inventing
    // one would be a picture, not evidence.
    if let Some(corners) = overlay.fade_corners {
        causes.push(AttributedDifference {
            code: "overlay.composited".to_owned(),
            summary: format!(
                "the colour fade is composited into the draw target before the blit, corners {corners:08X?}, {} of {} item(s) drawn; {} on the GPU and {} on the CPU [{}]",
                overlay.drawn,
                overlay.items,
                overlay.gpu_items,
                overlay.cpu_items.len(),
                overlay.cpu_items.join("; "),
            ),
            evidence: "The saved colour-fade state is evaluated at its stored elapsed time and scaled to the draw target. Flat quads use the console integer blend on the CPU; textured and shaded items use the GPU overlay pass."
                .to_owned(),
            error_share: None,
        });
    }
    if overlay.message_items != 0 {
        causes.push(AttributedDifference {
            code: "overlay.message-composited".to_owned(),
            summary: format!(
                "the live message runtime contributed {} glyph quad(s) in {} run(s): {}",
                overlay.message_items,
                overlay.message_runs.len(),
                overlay
                    .message_runs
                    .iter()
                    .map(super::live_message::TextRun::summary)
                    .collect::<Vec<_>>()
                    .join("; "),
            ),
            evidence: format!(
                "Read from this savestate's own dialogue state and text-message state slot table and laid out by lycoris_engine::message::layout with the disc's own spacing members: the origin is message data/ (04 20,), the box is sprite construction's (x, y - h)..(x + w, y) with the whole 32x32 cell as its UV window, the reveal is the drawn tokens before the live stream cursor message data, and the name plate's run starts at nameplate + 20 / - 6. Every quad is checked against the console's own PR_SPRT XY at message data - 4* and nameplate: worst deviation {}. Not a difference; recorded so the report says what the picture contains.",
                match overlay.message_placement_deviation {
                    Some(value) => format!("{value:.4} draw-target pixels"),
                    None => "not compared (no live primitives)".to_owned(),
                }
            ),
            error_share: None,
        });
    }
    for diagnostic in &overlay.message_diagnostics {
        causes.push(AttributedDifference {
            code: diagnostic.code.clone(),
            summary: diagnostic.summary.clone(),
            evidence: diagnostic.evidence.clone(),
            error_share: None,
        });
    }
    if !overlay.sprite_sequences.is_empty() {
        causes.push(AttributedDifference {
            code: "overlay.two-d-sprites-read-not-composited".to_owned(),
            summary: format!(
                "{} live 2-D sprite producer(s) are read out of this savestate and none is composited: {}",
                overlay.sprite_sequences.len(),
                overlay.sprite_sequences.join("; "),
            ),
            evidence: format!(
                "A PAF sequence's geometry is read from the resident archive sprite-animation manager holds — sprite-sequence lookup takes [slot] to archive-member lookup — and evaluated at the live sprite sequence's own clock with its own position offset by lycoris_formats::paf, then checked field by field against the console's own sprite record. {} field disagreement(s). The texels are the other half: texture-page preparation resolves them through texture-page lookup, which allocates VRAM from the loaded 2-D texture files at [group] with the base at [group] — undecoded here, so no pixel is drawn rather than a wrong one.",
                overlay.sprite_disagreements,
            ),
            error_share: None,
        });
    }
    if overlay.checked_pixels == 0 && overlay.items != 0 {
        causes.push(named(
            "overlay.integer-rule-unchecked",
            "the whole-frame check against overlay::composite_pixel was not evaluated, because an item has gouraud corners and the oracle refuses one",
            "composite_pixel asks its caller for each textured item's sampled byte and refuses a non-flat quad, because the GS interpolation DDA is not transcribed (overlay-pass.md). Textured items are answered from this frame's own atlases through overlay::nearest_texel, so only a gouraud item skips the check.",
        ));
    }
    if overlay.deviating_pixels != 0 {
        causes.push(AttributedDifference {
            code: "overlay.integer-blend-deviation".to_owned(),
            summary: format!(
                "the composited fade is {} of the draw target's pixels away from the GS's own integer result, by at most {}",
                overlay.deviating_pixels, overlay.max_deviation
            ),
            evidence: "The console alpha blend truncates its scaled source contribution before adding the destination. GPU blending can differ by one least-significant bit. Flat quads use the integer reference on the CPU; remaining textured and shaded differences are measured per pixel."
                .to_owned(),
            error_share: None,
        });
    }
    causes.push(named(
        "overlay.not-composited",
        "2-D producers whose whole state a savestate does not answer supply no item: the title card and the battle transition (effect models, M4), the script sprites (priority 100, script-sprite initialization) and the PAF-driven furniture — the message box, the name plate's background and the talk cursor's tile. The debug HUD is masked",
        "overlay::priority names every producer with its call site. The colour fade and the message runtime's glyphs are both answered by this savestate's own memory and are built; what is left needs either the effect runtime or the PAF file, whose sprite geometry and texels are data this workspace has no reader for (dialogue-box construction's sprite-sequence lookup(3, 3) at, nameplate initialization's helper). Nothing is substituted for them.",
    ));
    if let Some(adjust) = &overlay.screen_adjust
        && adjust.active() != 0
    {
        causes.push(AttributedDifference {
            code: "overlay.screen-adjust-not-composited".to_owned(),
            summary: format!(
                "{} of 3 screen-adjust channels would submit a quad and none is drawn",
                adjust.active()
            ),
            evidence: format!(
                "screen-adjust update : config bytes {:?} with gain {:#04x} give products {:?}, and a product other than 128 creates a flat-quad construction at priority 9.",
                adjust.channels, adjust.gain, adjust.products
            ),
            error_share: None,
        });
    }
    causes.push(named(
        "blit.sampling",
        "the final blit is reproduced from the packet's registers and geometry, not from the console's own rasteriser",
        "frame copy draws 18 strips whose XY are quantised to 1/16 pixel, so the per-strip slope wanders by up to about 0.03 texels from the single linear map applied here; the GS blends on a four-bit UV fraction, which is modelled, and the copy field parity is a stated parameter.",
    ));
    causes.push(match prepared.ambient.as_ref().map(|ambient| ambient.source) {
        Some(lycoris_render::ambient::AmbientSource::DayChannel) => named(
            "lighting.ambient-day-channel",
            "the manager ambient is sampled from the slot-4 day channel at this savestate's own clock",
            "lycoris_render::ambient at the day frame world-clock value gives; the console rewrites light manager every tick from the same channel (map update, stored).",
        ),
        Some(source) => AttributedDifference {
            code: "lighting.ambient".to_owned(),
            summary: format!(
                "the manager ambient is {}, not a day channel sampled at this clock",
                source.name()
            ),
            evidence: "lycoris_render::ambient classified slot 4 for this archive; scene-tree construction's opcode-4 seed is, stored."
                .to_owned(),
            error_share: None,
        },
        None => named(
            "lighting.ambient-undecoded",
            "the ambient could not be decoded, so the light manager keeps its constructed quadword",
            "The light manager starts with a black ambient colour and unit alpha.",
        ),
    });
    causes.push(match fog {
        None => named(
            "fog.disabled-by-request",
            "LYCORIS_SCENE_FOG=off: no pass applies the camera's fog, which is the before column",
            "A measurement switch in console_compare.rs, not an engine reading.",
        ),
        Some((state, _, _)) if !state.enabled() => AttributedDifference {
            code: "fog.map-has-none".to_owned(),
            summary: format!(
                "this map authors no fog ({}), so scene-tree construction never calls fog parameter setup and camera fog flag stays clear",
                state.source.name()
            ),
            evidence: "Maps without authored fog leave fog disabled for all objects. The renderer uses full visibility for their fog lane."
                .to_owned(),
            error_share: None,
        },
        Some((state, packages, records)) => AttributedDifference {
            code: "fog.applied".to_owned(),
            summary: format!(
                "{}; {packages} package(s) and {records} submission(s) carry a per-vertex F",
                state.summary()
            ),
            evidence: "The map fog record and its animation supply colour and near/far distances at the current day frame. Per-vertex visibility is F = trunc(clamp(A + B/z, 0, 255)); the fogged colour is (C*F + FOGCOL*(255-F)) >> 8 before pixel tests and alpha blending."
                .to_owned(),
            error_share: None,
        },
    });
    if let Some((state, _, _)) = fog
        && environment_applied
    {
        causes.push(AttributedDifference {
            code: "clear.environment-colour".to_owned(),
            summary: format!(
                "the frame clears to the engine's own environment colour {:?} from {}, not to a viewer backdrop",
                state.clear_colour().0,
                state.environment_source.name()
            ),
            evidence: "The environment update supplies a 24-bit clear colour with alpha 128. Fog-colour animation updates it each tick when present; otherwise the map's initialized clear colour is retained."
                .to_owned(),
            error_share: None,
        });
    }
    if let Some((state, _, _)) = fog
        && state.enabled()
        && environment_applied
    {
        causes.push(named(
            "shadow.fade-depth-from-bounds",
            "the shadow volumes are faded toward FOGCOL by A + B/z over 255, at a depth taken from the caster's world-space vertex bounds rather than its engine bounding sphere",
            "The shadow pass uses the caster's view-space bounding sphere. Runtime visibility and selected light state determine whether a shadow is drawn.",
        ));
    }
    // The default sampler is now bilinear with no mip chain, matching TEX1
    // 0x61. Do not attribute an error to the obsolete nearest-only sampler.
    // The material upload log reports the actual filter used by this capture.
    // ---- the live characters, and what their pose could not answer ----
    if actors.actors.is_empty() {
        causes.push(named(
            "content.live-actors-not-drawn",
            "no live character was submitted: either no world report exists beside the console frame or --live-actors is off, so the map archive is drawn alone",
            "The matching <stem>.world.json report supplies the characters and transforms captured with the console frame. Without that report, the comparison has no recorded live-character state to render.",
        ));
    } else {
        causes.push(AttributedDifference {
            code: "content.live-actors-drawn".to_owned(),
            summary: format!(
                "{} live character(s) are drawn, posed at their own recorded frame and placed by their own recorded object matrix: {}",
                actors.actors.len(),
                actors
                    .actors
                    .iter()
                    .map(super::live_actors::ActorPackage::summary)
                    .collect::<Vec<_>>()
                    .join(" | "),
            ),
            evidence: "Live characters use the model and active clip selected by their attached data slots. Their saved hierarchical transforms place the geometry, which uses the same CPU skinning as the ordinary render path."
                .to_owned(),
            error_share: None,
        });
        let skinned = actors
            .actors
            .iter()
            .filter(|actor| actor.clip.is_some())
            .count();
        causes.push(named(
            "pose.static-frame",
            "each character is posed at one sampled frame with no blend, no play table and no clock, and the sampler is not bit-exact against the EE",
            "lycoris_render::pose applies one lycoris_assets::animation sample; animation-sampling.md records inverse-cosine approximation and spherical-interpolation approximation as not reproduced and the EE's round-toward-zero COP1 as a divergence of up to 103 ULP over 84 ticks. The compressed rotation classes' handlers 309 and 336 are applied here from their own table rows, which both end in the object vtable call ids 4/5/6 end in.",
        ));
        if skinned != actors.actors.len() {
            causes.push(named(
                "pose.stored-no-clip",
                "a live character with no running block keeps its package's stored pose",
                "No animation data slot is attached, so there is no runtime controller list and the file channels supply the pose.",
            ));
        }
        for code in &actors.codes {
            // Already named above with its own evidence.
            if code == "pose.stored-no-clip" {
                continue;
            }
            let summary: &str = match code.as_str() {
                "pose.blend-unreproduced" => {
                    "a character was frozen mid-blend and the complement snapshot is runtime state no file carries, so the running clip was sampled alone"
                }
                "pose.unbound-tracks" => {
                    "a track's name matched no node of the tree, so the engine builds no controller for it and nothing is written"
                }
                "pose.refused-channels" => {
                    "a channel raised a named refusal in the sampler rather than being guessed"
                }
                "pose.unmapped-handlers" => {
                    "a channel's handler row at is not transcribed, so its sampled value reaches no destination"
                }
                "placement.pivot-not-modelled" => {
                    "a character node's pivot is not the identity, so the children's inherited base is not the recorded this placement uses"
                }
                "equipment.unattached" => {
                    "an equipment element names a character slot that is not a visible live character in this report, so nothing is drawn for it"
                }
                _ => "reported by live_actors.rs",
            };
            causes.push(AttributedDifference {
                code: code.clone(),
                summary: summary.to_owned(),
                evidence: actors.notes.join(" | "),
                error_share: None,
            });
        }
        causes.push(if shadows.plan.draws.is_empty() {
            AttributedDifference {
                code: "shadows.characters-undrawn".to_owned(),
                summary: format!(
                    "{casters} retained caster(s) produced no volume: {} selected a light and the pass submitted nothing",
                    shadows.plan.selected
                ),
                evidence: format!(
                    "scene-tree construction's shadow branch (node bits 0x4080,) produces the retained casters this scene counts. The volume, counter, stencil and resolve pipelines take the sample count as a parameter, so the console draw target's one sample is no longer a reason not to run them; what stopped it here is named by the pass itself: {}",
                    shadows.summary(casters)
                ),
                error_share: None,
            }
        } else {
            AttributedDifference {
                code: "shadows.characters-drawn".to_owned(),
                summary: format!(
                    "{} shadow volume(s) from {} of {casters} retained caster(s) are counted and resolved at the paint order's own resolve point: {}",
                    shadows.plan.draws.len(),
                    shadows.plan.selected,
                    shadows
                        .branches
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join("; "),
                ),
                evidence: "Light selection is shadow::prepare_shadow_submissions over this map's own light manager rows (polygon light selection, then the shadow object's cast/above/weight gates..); the runtime plane is terrain height lookup over the map's slot-5 RLF2 groups through shadow_pass::MapTerrain, with the sideways branch's camera projection scale supplied by this savestate's own camera; the colour is the authored FSS RGB with resolve_alpha of the prepared rate; and the resolve is at PaintList::shadow_resolve_index, between the map receivers and the characters. Not a difference; recorded so the report says what the picture contains."
                    .to_owned(),
                error_share: None,
            }
        });
        causes.push(named(
            "lighting.characters-from-map-bindings",
            "the characters are lit from the map's own authored TGIL rows through the same LightBindings the map objects use",
            "Each polygon selects lights from the saved runtime light manager. Character-specific lighting overrides remain outside this comparison.",
        ));
    }
    for row in reduced_effects {
        let Some((code, summary)) = row.split_once(": ") else {
            continue;
        };
        causes.push(named(
            code,
            summary,
            "Carried from effects_report::report for the scene that was actually built.",
        ));
    }
    causes
}

// ------------------------------------------------------- the live message box

pub const MESSAGE_BOX_RUN_USA: u32 = 0x002F_E4E0;

pub const MESSAGE_BOX_RUN_DEBUG: u32 = 0x0032_3320;
/// `Run` sits at `+0x0C` of the vtable, so the table's base is twelve bytes
/// before the word that holds it.
const MESSAGE_BOX_VTABLE_RUN_SLOT: u64 = 0x0C;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ConsoleMessageBox {
    /// Where the object lives in the EE image.
    pub address: u32,
    /// `+0x0C`, the stage byte.
    pub stage: u32,
    /// `+0x5C`, the option row count.
    pub rows: u32,

    pub packet: [u32; 2],
    /// `+0x70`, the helper priority base.
    pub priority: u32,

    pub timeout: f32,

    pub parameter: [u8; 4],
    /// The frame body's drawn size, `256 * scale` on each axis.
    pub frame: [i32; 2],
    /// The emblem's drawn size and its source `U0`, which is what picks the
    /// symbol out of the page's strip.
    pub emblem: [i32; 2],
    pub emblem_u0: u32,
    /// The choice decoration's drawn size (member 2 primitive 0).
    pub decoration: [i32; 2],
    /// The underline's authored size and live x scale (member 2 primitive 1).
    pub underline: [i32; 2],
    pub underline_scale_x: f32,
}

fn sprite_field(bytes: &[u8], base: u32, index: u32, offset: u64) -> io::Result<u32> {
    let mut at = u64::from(base);
    for _ in 0..index {
        let size = u64::from(ee_word(bytes, at)?);
        if !(0x10..=0x400).contains(&size) {
            return Err(other(format!(
                "the sprite at {at:#010x} declares a {size:#x}-byte record, which is not a sprite"
            )));
        }
        at += size;
    }
    ee_word(bytes, at + offset)
}

/// The drawn size of one sprite in an array: `+0x20`/`+0x22` times
/// `+0x24`/`+0x28`, the product `Run` recomputes at every use.
fn sprite_drawn_size(bytes: &[u8], base: u32, index: u32) -> io::Result<[i32; 2]> {
    let size = sprite_field(bytes, base, index, 0x20)?;
    let scale_x = f32::from_bits(sprite_field(bytes, base, index, 0x24)?);
    let scale_y = f32::from_bits(sprite_field(bytes, base, index, 0x28)?);
    Ok([
        ((size & 0xFFFF) as f32 * scale_x) as i32,
        ((size >> 16) as f32 * scale_y) as i32,
    ])
}

pub fn message_box_window(memory: &Path, run: u32) -> io::Result<Option<ConsoleMessageBox>> {
    let bytes = std::fs::read(memory)?;
    let find_one = |needle: u32| -> Option<u64> {
        let pattern = needle.to_le_bytes();
        let mut found = None;
        let mut at = 0usize;
        while at + 4 <= bytes.len() {
            if bytes[at..at + 4] == pattern {
                if found.is_some() {
                    return None;
                }
                found = Some(at as u64);
            }
            at += 4;
        }
        found
    };

    let pattern = run.to_le_bytes();
    let mut vtable = None;
    let mut at = 0usize;
    while at + 4 <= bytes.len() {
        if bytes[at..at + 4] == pattern && at as u64 >= MESSAGE_BOX_VTABLE_RUN_SLOT {
            let base = at as u64 - MESSAGE_BOX_VTABLE_RUN_SLOT;
            if find_one(u32::try_from(base).unwrap_or(0)).is_some() {
                vtable = Some(base);
                break;
            }
        }
        at += 4;
    }
    let Some(vtable) = vtable else {
        return Ok(None);
    };
    let Some(holder) = find_one(u32::try_from(vtable).map_err(other)?) else {
        return Ok(None);
    };
    // The vtable pointer is the object's `+0x04`.
    let object = u32::try_from(holder.saturating_sub(4)).map_err(other)?;
    let word = |offset: u64| ee_word(&bytes, u64::from(object) + offset);
    let parameter_word = word(0x78)?;
    let frame_sprites = word(0x18)?;
    let decoration_sprites = word(0x30)?;
    Ok(Some(ConsoleMessageBox {
        address: object,
        stage: word(0x0C)?,
        rows: word(0x5C)?,
        packet: [word(0x68)?, word(0x6C)?],
        priority: word(0x70)?,
        timeout: f32::from_bits(word(0x74)?),
        parameter: parameter_word.to_le_bytes(),
        frame: sprite_drawn_size(&bytes, frame_sprites, 0)?,
        emblem: sprite_drawn_size(&bytes, frame_sprites, 1)?,
        emblem_u0: sprite_field(&bytes, frame_sprites, 1, 0x18)? & 0xFFFF,
        decoration: sprite_drawn_size(&bytes, decoration_sprites, 0)?,
        underline: {
            let size = sprite_field(&bytes, decoration_sprites, 1, 0x20)?;
            [(size & 0xFFFF) as i32, (size >> 16) as i32]
        },
        underline_scale_x: f32::from_bits(sprite_field(&bytes, decoration_sprites, 1, 0x24)?),
    }))
}

// ---------------------------------------------------------------------------
// The console's own palette-morph state
// ---------------------------------------------------------------------------

pub const AUTO_RATE_GET_CLASS_ID: u32 = 0x0029_C6C0;

const AUTO_RATE_RECORD_BASE: u32 = 0x20;

pub const PALET_MORPHING_VTABLE: u32 = 0x0015_F8D0;

const TEXTURE_ANIMATION_KIND: u32 = 0x40;

const SSF_NODE_ARRAY: u32 = 0x18;

const SSF_NODE_COUNT: u32 = 0x20;

const SSF_NODE_OBJECT: u32 = 0x08;

const TEXTURE_ANIMATION_LIST: u32 = 0x79C;
/// A walk that has not closed by here is a corrupt image, not a long list.
const TEXTURE_ANIMATION_LIMIT: usize = 256;

const SSF_NODE_LIMIT: u32 = 4096;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ConsolePaletteMorph {
    /// The animation object's EE address.
    pub address: u32,

    pub index: u32,

    pub value: f32,

    pub slot: i32,

    pub base_entries: i16,
    pub morph_entries: i16,

    pub first_for_slot: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConsolePolygonObject {
    pub node: u32,
    pub address: u32,
    pub morphs: Vec<ConsolePaletteMorph>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConsoleAutoRate {
    pub slot: usize,

    pub character: u32,
    /// `[sub7 + 4 * slot + 0x20]`, the record itself.
    pub record: u32,

    pub handler: u32,

    pub character_object: u32,

    pub running: usize,
    pub objects: Vec<ConsolePolygonObject>,
}

impl ConsoleAutoRate {
    #[must_use]
    pub fn value(&self, index: u32) -> Option<f32> {
        self.objects
            .iter()
            .flat_map(|object| object.morphs.iter())
            .find(|morph| morph.index == index)
            .map(|morph| morph.value)
    }

    /// One line for a report.
    #[must_use]
    pub fn summary(&self) -> String {
        let mut line = format!(
            "slot {} character {}: palette-animation record {:#010X} (scene handler {:#010X}), {} running animated value element(s)",
            self.slot, self.character, self.record, self.handler, self.running,
        );

        let mut seen: Vec<u32> = Vec::new();
        for object in &self.objects {
            for morph in &object.morphs {
                if !seen.contains(&morph.index) {
                    seen.push(morph.index);
                    line.push_str(&format!(
                        "; palette-morph value({}) = {:.6}",
                        morph.index,
                        self.value(morph.index).unwrap_or(-1.0),
                    ));
                }
            }
        }
        for object in &self.objects {
            for morph in &object.morphs {
                line.push_str(&format!(
                    "; node {} polygon object {:#010X} palette morph {:#010X} index {} value {:.6} (SPFTEXTURE slot {}, {} base / {} morph entries{})",
                    object.node,
                    object.address,
                    morph.address,
                    morph.index,
                    morph.value,
                    morph.slot,
                    morph.base_entries,
                    morph.morph_entries,
                    if morph.first_for_slot {
                        ", first for slot"
                    } else {
                        ""
                    },
                ));
            }
        }
        line
    }
}

pub fn palette_morph_state(memory: &Path) -> io::Result<Vec<ConsoleAutoRate>> {
    use lycoris_engine::live_world::{self, EeImage};
    let bytes =
        std::fs::read(memory).map_err(|error| other(format!("{}: {error}", memory.display())))?;
    let world = live_world::LiveWorld::read(&bytes, "debug")?;
    let image = EeImage::new(&bytes)?;
    let sub = world
        .manager
        .sub_managers
        .iter()
        .find(|node| node.get_class_id == AUTO_RATE_GET_CLASS_ID)
        .ok_or_else(|| {
            other(
                "no sub-manager in the character manager's list has palette-animation manager identity in vtable slot, so character sub-manager lookup(7) would answer nothing and no palette-animation command palette morph could have been armed",
            )
        })?
        .address;
    let mut output = Vec::new();
    for character in &world.characters {
        let slot = u32::try_from(character.slot).map_err(other)?;
        let at = sub
            .checked_add(AUTO_RATE_RECORD_BASE)
            .and_then(|base| slot.checked_mul(4).and_then(|step| base.checked_add(step)))
            .ok_or_else(|| other("auto-rate record address overflows"))?;
        let record = image.u32_at(at)?;
        if record == 0 {
            continue;
        }
        let handler = image.u32_at(record + 0x10)?;
        let mut running = 0usize;
        let mut cursor = image.u32_at(record)?;
        while cursor != 0 && cursor != record && running < TEXTURE_ANIMATION_LIMIT {
            running += 1;
            cursor = image.u32_at(cursor)?;
        }
        let mut objects = Vec::new();
        if handler != 0 {
            let count = image.u32_at(image.u32_at(handler + SSF_NODE_COUNT)? + 4)?;
            let array = image.u32_at(handler + SSF_NODE_ARRAY)?;
            for node in 0..count.min(SSF_NODE_LIMIT) {
                let object = image.u32_at(array + 16 * node + SSF_NODE_OBJECT)?;
                if object == 0 {
                    continue;
                }
                let list = object + TEXTURE_ANIMATION_LIST;
                let mut anim = image.u32_at(list + 8)?;
                let mut morphs = Vec::new();
                let mut walked = 0usize;
                while anim != 0 && anim != list && walked < TEXTURE_ANIMATION_LIMIT {
                    walked += 1;

                    if image.u32_at(anim)? == PALET_MORPHING_VTABLE
                        && image.u8_at(anim + TEXTURE_ANIMATION_KIND)?
                            == lycoris_engine::auto_rate::PALETTE_MORPH_KIND
                    {
                        morphs.push(ConsolePaletteMorph {
                            address: anim,
                            index: image.u32_at(anim + 0x3C)?,
                            value: image.f32_at(anim + 0x5C)?,
                            slot: i32::from(image.u16_at(anim + 0x38)? as i16),
                            base_entries: image.u16_at(anim + 0x64)? as i16,
                            morph_entries: image.u16_at(anim + 0x60)? as i16,
                            first_for_slot: image.u8_at(anim + 0x66)? != 0,
                        });
                    }
                    anim = image.u32_at(anim + 8)?;
                }
                if !morphs.is_empty() {
                    objects.push(ConsolePolygonObject {
                        node,
                        address: object,
                        morphs,
                    });
                }
            }
        }
        output.push(ConsoleAutoRate {
            slot: character.slot,
            character: character.number,
            record,
            handler,
            character_object: image.u32_at(record + 0x14)?,
            running,
            objects,
        });
    }
    Ok(output)
}
