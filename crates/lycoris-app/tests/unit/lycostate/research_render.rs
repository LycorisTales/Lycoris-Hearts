//! Original-input and declared fresh-map source-scene research captures.
//!
//! This is a test child of presentation, so it can submit the ordinary prepared
//! scene and overlay without inventing retained native S/H media. The exported
//! target is explicitly a research source scene, not native AA history, a
//! production cold restore, or a window-presented picture. Original mode keeps
//! archived inputs; fresh mode records its authored entry, clock and pad inputs.
//! Both require the normal production 1280x720/4x MSAA target. Console numeric
//! and native S/H witnesses belong to their separate explicit fixtures.
//! Neither mode changes production admission guards or original files.
use super::{Presenter, Submission};
use crate::{
    live_message::{LiveOverlayChannel, LivePage, MessageFontRequest, OverlayAssets},
    lycostate::research_state::{observation, open_source_state, replay_source_step},
    picture_worker::{LoadingService, MapState, PackageState, PictureWorker},
    playback::{
        FrameBufferSets, FramePacket, PacketSlot, PictureSelector, PlayRequest, SessionSource,
        SharedTimeline, SilentTimeline, SnapshotMailbox, start_session,
    },
    simulation_worker::{AccuracyFaultSender, SimulationStatus},
};
use egui_wgpu::{RenderState, RendererOptions, WgpuConfiguration, WgpuSetupCreateNew, wgpu};
use flate2::read::GzDecoder;
use lycoris_core::sha256::Sha256;
use lycoris_engine::{history::TickLease, session::PlaybackSession};
use lycoris_render::{font_glyphs::MessageFont, view::DisplayMode};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{self, BufWriter, Read, Write},
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};

const MAX_CAPTURES: usize = 64;
const MAX_TICK: u64 = 100_000;
const TOTAL_BUDGET: Duration = Duration::from_secs(600);

/// Late-story states replay tens of thousands of ticks before their capture.
fn total_budget() -> Duration {
    std::env::var("LYCORIS_RESEARCH_BUDGET_SECONDS")
        .ok()
        .and_then(|value| value.parse().ok())
        .map_or(TOTAL_BUDGET, Duration::from_secs)
}
const LOAD_BUDGET: Duration = Duration::from_secs(45);
const POLL: Duration = Duration::from_millis(5);

#[derive(Debug, Clone, serde::Serialize)]
struct FreshMapEntry {
    map: u32,
    stand: u32,
    seed: u32,
    clock_ticks: Option<i32>,
    pads: Vec<(u64, u16, [u8; 4])>,
    required_model: Option<u32>,
}

fn fresh_clock(value: &str) -> io::Result<i32> {
    let ticks = value
        .parse::<i32>()
        .map_err(|_| invalid("invalid fresh clock ticks"))?;
    if ticks < 0 || ticks as u32 >= lycoris_engine::world::clock::WRAP_TICKS {
        return Err(invalid("fresh clock ticks exceed the native clock range"));
    }
    Ok(ticks)
}

fn set_fresh_clock(clock: &mut lycoris_engine::world::clock::WorldClock, ticks: i32) {
    use lycoris_engine::world::clock::{
        DAY_TICKS, HOUR_TICKS, MINUTE_TICKS, SECOND_TICKS, TimeFields,
    };
    // A declared launch input, before ordinary Runs. Preserve the executed
    // initializer's selected/enabled/running owners and its other counter.
    clock.set_time(
        0,
        TimeFields {
            day: ticks / DAY_TICKS,
            hour: ticks % DAY_TICKS / HOUR_TICKS,
            minute: ticks % HOUR_TICKS / MINUTE_TICKS,
            second: ticks % MINUTE_TICKS / SECOND_TICKS,
            frame: ticks % SECOND_TICKS,
        },
    );
}

fn pad_schedule(value: &str, last_tick: u64) -> io::Result<Vec<(u64, u16, [u8; 4])>> {
    if value.len() > 4096 {
        return Err(invalid("fresh pad schedule exceeds input bound"));
    }
    let mut pads = Vec::new();
    if value.trim().is_empty() {
        return Ok(pads);
    }
    for entry in value.split(',') {
        let fields = entry.trim().split(':').collect::<Vec<_>>();
        if !matches!(fields.len(), 2 | 4) || pads.len() >= 128 {
            return Err(invalid(
                "fresh pads require at most 128 tick:mask[:lx:ly] entries",
            ));
        }
        let tick = fields[0]
            .parse::<u64>()
            .map_err(|_| invalid("invalid fresh pad tick"))?;
        let mask = fields[1]
            .parse::<u16>()
            .map_err(|_| invalid("invalid fresh pad mask"))?;
        if tick == 0
            || tick > last_tick
            || pads
                .last()
                .is_some_and(|row: &(u64, u16, [u8; 4])| row.0 >= tick)
        {
            return Err(invalid(
                "fresh pad ticks must be strictly increasing within capture bound",
            ));
        }
        let mut sticks = [128; 4];
        if fields.len() == 4 {
            sticks[0] = fields[2]
                .parse::<u8>()
                .map_err(|_| invalid("invalid fresh left-stick X"))?;
            sticks[1] = fields[3]
                .parse::<u8>()
                .map_err(|_| invalid("invalid fresh left-stick Y"))?;
        }
        pads.push((tick, mask, sticks));
    }
    Ok(pads)
}

impl FreshMapEntry {
    fn read(last_tick: u64) -> io::Result<Self> {
        let number = |name: &str| -> io::Result<u32> {
            std::env::var(name)
                .map_err(|_| invalid(format!("{name} required")))?
                .parse()
                .map_err(|_| invalid(format!("invalid {name}")))
        };
        let map = number("LYCORIS_RESEARCH_FRESH_MAP")?;
        let stand = number("LYCORIS_RESEARCH_FRESH_STAND")?;
        if map >= lycoris_formats::catalog::MAP_ID_LIMIT || stand == 0 {
            return Err(invalid(
                "fresh entry requires a native map and authored stand >=1",
            ));
        }
        let required_model = std::env::var("LYCORIS_RESEARCH_FRESH_REQUIRED_MODEL")
            .ok()
            .map(|value| {
                value
                    .parse::<u32>()
                    .map_err(|_| invalid("invalid required source model"))
            })
            .transpose()?;
        if required_model.is_some_and(|disk| disk == 0 || disk > u16::MAX.into()) {
            return Err(invalid("required source model must be 1..65535"));
        }
        Ok(Self {
            map,
            stand,
            seed: number("LYCORIS_RESEARCH_FRESH_SEED")?,
            clock_ticks: std::env::var("LYCORIS_RESEARCH_FRESH_CLOCK_TICKS")
                .ok()
                .map(|value| fresh_clock(&value))
                .transpose()?,
            required_model,
            pads: pad_schedule(
                &std::env::var("LYCORIS_RESEARCH_FRESH_PADS").unwrap_or_default(),
                last_tick,
            )?,
        })
    }

    fn session(&self, source: &Path) -> io::Result<(PlaybackSession, PlayRequest)> {
        let (mut assets, build, _) = SessionSource::open(source)?;
        if build != lycoris_core::GameBuild::Usa {
            return Err(invalid(
                "fresh scene fixture requires the original USA source",
            ));
        }
        let entry_source = lycoris_engine::game_state::SeedSource::DebugR2;
        let mut seed =
            crate::game::verification_field_seed(&mut assets, entry_source, self.map, self.stand)?;
        if let Some(ticks) = self.clock_ticks {
            let ready = seed
                .ready_mut()
                .ok_or_else(|| invalid("fresh clock requires the executed Ready seed"))?;
            let mut clock = ready.state.config.world_clock();
            set_fresh_clock(&mut clock, ticks);
            ready.state.update_world_clock(clock);
        }
        let request = PlayRequest {
            accuracy_preview: true,
            game_path: source.to_path_buf(),
            file: self.map,
            script: lycoris_engine::world::map_change::MAP_SCRIPT_NUMBER,
            mode: lycoris_engine::world::map_change::MAP_SCRIPT_MODE,
            seed: self.seed,
            fast_seed: None,
            current_character: 1,
            widescreen: true,
            dialogue_mode: lycoris_engine::game_state::DialogueMode::default(),
            sound_output: 0,
            world_clock_start_ticks: self
                .clock_ticks
                .unwrap_or(crate::playback::DEFAULT_WORLD_CLOCK_TICKS),
            ticks: None,
            witness: None,
            fast_forward: None,
            capture_hold: None,
            window_capture_holds: Vec::new(),
            window_capture_fast_forward_lead: None,
            preload_trigger_map: false,
            starting_map: Some(self.map),
            session_seed: Some(seed),
            field_entry: Some(entry_source),
            normal_playtime: None,
            title_save_available: None,
            title_resume_flags: None,
            debug_block: false,
            player_attached: true,
            window_auto_confirm: None,
            message_auto_advance: false,
            voice_source_2: None,
            primary_voice_source: None,
            dual_voice_wait: false,
        };
        let (session, _) = start_session(&request, || false)?;
        Ok((session, request))
    }

    fn validate_packet(
        &self,
        packet: &FramePacket,
        session: &PlaybackSession,
    ) -> io::Result<Value> {
        if packet.map.as_ref().map(|map| map.map) != Some(self.map) {
            return Err(invalid(
                "fresh requested picture has not entered its selected source map",
            ));
        }
        let Some(disk) = self.required_model else {
            return Ok(Value::Null);
        };
        let camera = super::published_game_camera(packet)
            .ok_or_else(|| invalid("required model has no source camera"))?;
        let [x0, y0, x1, y1] = camera.window();
        let mut witnesses = Vec::new();
        for placement in packet.placements.iter().filter(|placement| {
            placement.disk.is_some_and(|value| value.0 == disk)
                && placement.visible
                && placement.package.is_some()
                && placement.triangles > 0
        }) {
            let mut points = vec![placement.position];
            if let Some(walk) = session
                .world()
                .actors
                .get(placement.actor)
                .and_then(|actor| actor.camera_walk)
            {
                let mut middle = placement.position;
                middle[1] -= walk.height * 0.5;
                points.push(middle);
            }
            let projected = points
                .into_iter()
                .map(|point| camera.project_to_window(point))
                .collect::<io::Result<Vec<_>>>()?;
            if projected
                .iter()
                .flatten()
                .any(|point| point[0] >= x0 && point[0] < x1 && point[1] >= y0 && point[1] < y1)
            {
                witnesses.push(json!({"actor": format!("{:?}", placement.actor), "disk": disk,
                    "triangles": placement.triangles, "window": [x0,y0,x1,y1], "projected_points": projected}));
            }
        }
        if witnesses.is_empty() {
            return Err(invalid(format!(
                "required model {disk} has no visible loaded source-camera placement"
            )));
        }
        Ok(json!(witnesses))
    }
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::other(message.into())
}

fn required_path(name: &str) -> io::Result<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .ok_or_else(|| invalid(format!("{name} required")))
}

/// Expand only a bounded set; reject huge ranges before enumerating them.
fn capture_ticks(value: &str) -> io::Result<BTreeSet<u64>> {
    let mut ticks = BTreeSet::new();
    for token in value.split(',').map(str::trim) {
        let (first, last) = match token.split_once("..") {
            Some((first, last)) => (first.trim(), last.trim()),
            None => (token, token),
        };
        let first = first
            .parse::<u64>()
            .map_err(|_| invalid("invalid capture tick"))?;
        let last = last
            .parse::<u64>()
            .map_err(|_| invalid("invalid capture tick"))?;
        if first == 0 || first > last || last > MAX_TICK || last - first >= MAX_CAPTURES as u64 {
            return Err(invalid(
                "capture ticks must be 1..100000, with at most 64 frames",
            ));
        }
        ticks.extend(first..=last);
        if ticks.len() > MAX_CAPTURES {
            return Err(invalid("more than 64 capture ticks requested"));
        }
    }
    if ticks.is_empty() {
        return Err(invalid("at least one capture tick required"));
    }
    Ok(ticks)
}

/// Require a new child of an existing private directory. Research must never
/// append into the original evidence tree or overwrite another run's output.
fn create_output(path: &Path) -> io::Result<PathBuf> {
    if !path.is_absolute()
        || path
            .components()
            .any(|part| matches!(part, Component::ParentDir))
    {
        return Err(invalid(
            "research render output must be an absolute private path without ..",
        ));
    }
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| invalid("repository root unavailable"))?;
    let private = fs::canonicalize(repo.join("docs/private"))?;
    let parent = fs::canonicalize(
        path.parent()
            .ok_or_else(|| invalid("output parent required"))?,
    )?;
    if !parent.starts_with(private) {
        return Err(invalid("output must be under docs/private"));
    }
    let output = parent.join(
        path.file_name()
            .ok_or_else(|| invalid("output directory name required"))?,
    );
    fs::create_dir(&output)?;
    Ok(output)
}

fn write_json(path: &Path, value: &Value) -> io::Result<()> {
    let mut file = BufWriter::new(File::create_new(path)?);
    serde_json::to_writer_pretty(&mut file, value).map_err(io::Error::other)?;
    file.write_all(b"\n")?;
    file.flush()
}

/// Read-only provenance inspection. Keep the historical executable fields as
/// evidence; only open_source_state performs the existing in-memory adaptation.
fn original_metadata(path: &Path) -> io::Result<Value> {
    if fs::metadata(path)?.len() > 64 * 1024 * 1024 {
        return Err(invalid("original state exceeds container bound"));
    }
    let bytes = fs::read(path)?;
    let compressed = bytes
        .get(96..)
        .ok_or_else(|| invalid("truncated state header"))?;
    if bytes.get(..12) != Some(b"LYCOSTATE\0\r\n".as_slice())
        || u32::from_le_bytes(bytes[12..16].try_into().unwrap()) != 1
        || u64::from_le_bytes(bytes[16..24].try_into().unwrap()) != compressed.len() as u64
        || bytes.get(32..96) != Some(Sha256::digest_hex(compressed).as_bytes())
    {
        return Err(invalid(
            "original state container identity/checksum mismatch",
        ));
    }
    let expected = u64::from_le_bytes(bytes[24..32].try_into().unwrap());
    if expected > 256 * 1024 * 1024 {
        return Err(invalid("decoded state exceeds bound"));
    }
    let mut decoded = Vec::new();
    GzDecoder::new(compressed)
        .take(expected + 1)
        .read_to_end(&mut decoded)?;
    if decoded.len() as u64 != expected {
        return Err(invalid("original state decoded length mismatch"));
    }
    let value: Value = serde_json::from_slice(&decoded).map_err(io::Error::other)?;
    Ok(json!({
        "path": path, "sha256": Sha256::digest_hex(&bytes),
        "application_build": value.get("application_build"),
        "saved_tick": value.get("saved_tick"), "saved_digest": value.get("saved_digest"),
        "transcript_version": value.get("transcript").and_then(|v| v.get("version")),
        "source": value.get("source"),
    }))
}

fn font_request() -> io::Result<MessageFontRequest> {
    let setting =
        std::env::var("LYCORIS_RESEARCH_RENDER_FONT").unwrap_or_else(|_| "game-glyphs".into());
    let mode =
        MessageFont::parse(&setting).ok_or_else(|| invalid("unknown research render font"))?;
    let path = std::env::var_os("LYCORIS_RESEARCH_RENDER_FONT_PATH").map(PathBuf::from);
    if path.is_some() && mode != MessageFont::TektonPro {
        return Err(invalid("a research font path requires tekton-pro"));
    }
    Ok(MessageFontRequest {
        mode,
        path,
        ..Default::default()
    })
}

fn render_state(backend: &str) -> io::Result<RenderState> {
    let mut setup = WgpuSetupCreateNew::without_display_handle();
    setup.instance_descriptor.backends = match backend {
        "dx12" => wgpu::Backends::DX12,
        "vulkan" => wgpu::Backends::VULKAN,
        _ => return Err(invalid("research render backend must be dx12 or vulkan")),
    };
    let dynamic_dxc_path = if backend == "dx12" {
        crate::configured_dynamic_dxc_path().map_err(|error| invalid(error.to_string()))?
    } else {
        None
    };
    crate::apply_dynamic_dxc_override(&mut setup.instance_descriptor, dynamic_dxc_path.as_deref());
    setup.power_preference = wgpu::PowerPreference::HighPerformance;
    crate::geometry_view::gpu_timing::configure(&mut setup);
    crate::scene_pass::ordered_alpha_admission::configure(&mut setup);
    let compiler_policy = format!(
        "{:?}",
        setup
            .instance_descriptor
            .backend_options
            .dx12
            .shader_compiler
    );
    let config = WgpuConfiguration {
        wgpu_setup: setup.into(),
        ..Default::default()
    };
    let instance = pollster::block_on(config.wgpu_setup.new_instance());
    let render = pollster::block_on(RenderState::create(
        &config,
        &instance,
        None,
        RendererOptions {
            msaa_samples: 4,
            dithering: false,
            ..Default::default()
        },
    ))
    .map_err(|error| invalid(error.to_string()))?;
    // Use the same one-time device qualification as FrameSurface so source
    // captures also exercise the production ordered-Alpha path.
    crate::scene_pass::ordered_alpha_admission::install(&render, compiler_policy);
    Ok(render)
}

fn live_page(session: &PlaybackSession, epoch: u64) -> Option<LivePage> {
    let world = session.world();
    let snapshot = &world.talk.snapshot;
    snapshot.window_open().then(|| LivePage {
        epoch,
        tick: session.tick().0,
        page: world.talk.runtime.page().cloned(),
        name_character: snapshot
            .name_window
            .and_then(|window| window.speaker)
            .and_then(|index| world.talk.speakers.get(index))
            .map(|entry| u32::from(entry.character)),
        name_packet: world.talk.name_packet(),
        local_tiles: world.talk.local_name_tiles(),
    })
}

/// Warm the exact dependencies through the normal service before its ordinary
/// held-picture settle budget. Waiting here never runs or modifies the engine.
fn warm_snapshot(
    loading: &LoadingService,
    lease: &TickLease,
    world_clock: i32,
    deadline: Instant,
) -> io::Result<()> {
    let snapshot = lease.snapshot();
    let map = snapshot.map.displayed.map(|map| {
        let mut controls = PictureWorker::map_controls(world_clock);
        controls.day_frame = f64::from(snapshot.map.day_frame());
        controls.environment_phases = snapshot.map.environment_phases;
        loading.request_map(map, controls).0
    });
    for actor in &snapshot.actors {
        if let Some(disk) = actor.file {
            loading.request(actor.character, disk, actor.modelling_selector);
        }
    }
    let stop = (Instant::now() + LOAD_BUDGET).min(deadline);
    loop {
        if let Some(error) = loading.source_failure() {
            return Err(invalid(error));
        }
        let map_waits =
            map.is_some_and(|key| matches!(loading.map(key), None | Some(MapState::Pending)));
        let actor_waits = snapshot.actors.iter().any(|actor| {
            actor.file.is_some_and(|disk| {
                matches!(
                    loading.get(disk, actor.modelling_selector),
                    None | Some(PackageState::Pending)
                )
            })
        });
        if !map_waits && !actor_waits {
            return Ok(());
        }
        if Instant::now() >= stop {
            return Err(invalid("source scene dependency wait exceeded bound"));
        }
        std::thread::sleep(POLL);
    }
}

fn await_packet(
    slot: &PacketSlot,
    worker: &PictureWorker,
    deadline: Instant,
) -> io::Result<FramePacket> {
    let stop = (Instant::now() + LOAD_BUDGET).min(deadline);
    loop {
        if let Some(packet) = slot.take() {
            return Ok(packet);
        }
        if Instant::now() >= stop {
            return Err(invalid(format!(
                "picture wait exceeded bound: {:?}",
                notes(&worker.status().diagnostics)
            )));
        }
        std::thread::sleep(POLL);
    }
}

/// Use GeometryView's exact resolved target copy, with a finite queue/map wait.
/// Resolved RGB and target alpha are exported unchanged, without a history Copy.
fn source_pixels(
    view: &crate::geometry_view::GeometryView,
    render: &RenderState,
) -> io::Result<Vec<u8>> {
    let width = view.target.width;
    let height = view.target.height;
    let padded = (width * 4).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
        * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let texture = render.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("research source-scene readback copy"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    view.copy_resolved_to(&render.device, &render.queue, &texture);
    let buffer = render.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("research source-scene readback"),
        size: u64::from(padded) * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = render.device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded),
                rows_per_image: None,
            },
        },
        texture.size(),
    );
    render.queue.submit([encoder.finish()]);
    let (sender, receiver) = mpsc::sync_channel(1);
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.try_send(result);
        });
    crate::antialias_pass::drain(render).map_err(invalid)?;
    let map_deadline = Instant::now() + Duration::from_secs(10);
    loop {
        render
            .device
            .poll(wgpu::PollType::Poll)
            .map_err(|error| invalid(error.to_string()))?;
        match receiver.try_recv() {
            Ok(result) => {
                result.map_err(|error| invalid(error.to_string()))?;
                break;
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                return Err(invalid("readback mapping receipt disconnected"));
            }
            Err(mpsc::TryRecvError::Empty) if Instant::now() < map_deadline => {
                std::thread::sleep(POLL)
            }
            Err(_) => return Err(invalid("readback mapping exceeded ten seconds")),
        }
    }
    let mapped = buffer
        .slice(..)
        .get_mapped_range()
        .map_err(|error| invalid(error.to_string()))?;
    let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
    for row in mapped.chunks_exact(padded as usize) {
        pixels.extend_from_slice(&row[..width as usize * 4]);
    }
    drop(mapped);
    buffer.unmap();
    Ok(pixels)
}

fn write_source_png(
    view: &crate::geometry_view::GeometryView,
    pixels: &[u8],
    path: &Path,
) -> io::Result<Value> {
    let width = view.target.width;
    let height = view.target.height;
    let alpha_min = pixels.chunks_exact(4).map(|pixel| pixel[3]).min();
    let alpha_max = pixels.chunks_exact(4).map(|pixel| pixel[3]).max();
    let mut encoder = png::Encoder::new(BufWriter::new(File::create_new(path)?), width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(pixels)?;
    writer.finish()?;
    Ok(json!({"path": path, "width": width, "height": height,
        "sample_count": view.target.sample_count, "rgba_sha256": Sha256::digest_hex(pixels),
        "alpha_min": alpha_min, "alpha_max": alpha_max, "alpha_sealed_for_display": false}))
}

fn failed_note(note: &str) -> bool {
    (note.starts_with("overlay.")
        && (note.contains("-failed:")
            || note.contains("-unreadable:")
            || note.contains("-unavailable:")))
        || note.starts_with("picture geometry preparation failed:")
        || note.starts_with("preview fallback: omitted unsupported scene output")
}

fn notes(notes: &[String]) -> Vec<String> {
    notes
        .iter()
        .take(64)
        .map(|note| note.chars().take(2048).collect())
        .collect()
}

fn warmed_timings(values: &[f64]) -> Value {
    let mut values = values.iter().skip(1).copied().collect::<Vec<_>>();
    values.sort_by(f64::total_cmp);
    if values.is_empty() {
        return Value::Null;
    }
    let middle = values.len() / 2;
    let median = if values.len().is_multiple_of(2) {
        (values[middle - 1] + values[middle]) / 2.0
    } else {
        values[middle]
    };
    json!({"count": values.len(), "first_draw_excluded": true, "median_ms": median,
        "p95_ms": values[(values.len() * 95).div_ceil(100) - 1]})
}

#[test]
#[ignore = "requires original input state, USA source, new private output and a GPU"]
fn original_input_source_scene_captures() -> io::Result<()> {
    source_scene_captures(false)
}

#[test]
#[ignore = "requires USA source, fresh authored map/stand/seed, private output and a GPU"]
fn fresh_source_map_scene_captures() -> io::Result<()> {
    source_scene_captures(true)
}

fn source_scene_captures(fresh: bool) -> io::Result<()> {
    let started = Instant::now();
    let budget = total_budget();
    let deadline = started + budget;
    let source = required_path("LYCORIS_GAME_PATH")?;
    let input = (!fresh)
        .then(|| required_path("LYCORIS_RESEARCH_STATE"))
        .transpose()?;
    let original = input.as_deref().map(original_metadata).transpose()?;
    let ticks = capture_ticks(
        &std::env::var("LYCORIS_RESEARCH_CAPTURE_TICKS")
            .map_err(|_| invalid("LYCORIS_RESEARCH_CAPTURE_TICKS required"))?,
    )?;
    let backend =
        std::env::var("LYCORIS_RESEARCH_RENDER_BACKEND").unwrap_or_else(|_| "dx12".into());
    let repeats = std::env::var("LYCORIS_RESEARCH_RENDER_REPEATS")
        .unwrap_or_else(|_| "1".into())
        .parse::<usize>()
        .map_err(|_| invalid("invalid research render repeat count"))?;
    if !(1..=16).contains(&repeats) {
        return Err(invalid("research render repeats must be 1..16"));
    }
    let font = font_request()?;
    let fresh_entry = fresh
        .then(|| FreshMapEntry::read(*ticks.last().unwrap()))
        .transpose()?;
    let (mut session, request, target) = if let Some(entry) = &fresh_entry {
        let (session, request) = entry.session(&source)?;
        (session, request, *ticks.last().unwrap())
    } else {
        open_source_state(input.as_deref().unwrap(), &source)?
    };
    let fresh_seed_clock = if fresh {
        let clock = request
            .session_seed
            .as_ref()
            .and_then(|seed| seed.ready())
            .ok_or_else(|| invalid("fresh scene lacks its executed Ready seed"))?
            .state
            .config
            .world_clock();
        json!({"counters": clock.counters, "selected": clock.selected,
            "running": clock.running, "enabled": clock.enabled,
            "request_world_clock_start_ticks": request.world_clock_start_ticks})
    } else {
        Value::Null
    };
    // Research-only continuation past the saved tick: "tick:mask,..." pad
    // rows (held mask from that tick on), sticks centred.
    let extend: Option<Vec<(u64, u16)>> = std::env::var("LYCORIS_RESEARCH_EXTEND_PAD")
        .ok()
        .map(|value| {
            value
                .split(',')
                .map(|row| {
                    let (tick, mask) = row
                        .split_once(':')
                        .ok_or_else(|| invalid("extend pad row needs tick:mask"))?;
                    let mask = mask.trim();
                    let mask = match mask.strip_prefix("0x") {
                        Some(hex) => u16::from_str_radix(hex, 16),
                        None => mask.parse(),
                    }
                    .map_err(|_| invalid("invalid extend pad mask"))?;
                    Ok((
                        tick.trim()
                            .parse()
                            .map_err(|_| invalid("invalid extend pad tick"))?,
                        mask,
                    ))
                })
                .collect::<io::Result<_>>()
        })
        .transpose()?;
    if extend.is_none() && ticks.last().copied().unwrap() > target {
        return Err(invalid(format!(
            "requested capture exceeds the original saved input target {target}",
        )));
    }
    let output = create_output(&required_path("LYCORIS_RESEARCH_RENDER_OUT")?)?;
    let assets = Arc::new(OverlayAssets::load_with_font(&source, &font)?);
    let render = render_state(&backend)?;
    let expected_target = crate::geometry_view::CaptureTarget::default();
    let gpu_errors = Arc::new(Mutex::new(Vec::<String>::new()));
    let error_sink = Arc::clone(&gpu_errors);
    render.device.on_uncaptured_error(Arc::new(move |error| {
        if let Ok(mut errors) = error_sink.lock()
            && errors.len() < 64
        {
            errors.push(error.to_string().chars().take(2048).collect());
        }
    }));
    let channel = Arc::new(LiveOverlayChannel::new());
    let mut presenter = Presenter::with_script_camera();
    presenter.display = if request.widescreen {
        DisplayMode::SixteenNine
    } else {
        DisplayMode::FourThree
    };
    presenter.set_overlay(Some(Arc::clone(&assets)), Some(Arc::clone(&channel)));
    let loading = LoadingService::spawn(request.game_path.clone(), session.world().build);
    let mailbox = Arc::new(SnapshotMailbox::new(3));
    let sets = Arc::new(FrameBufferSets::new(3));
    let slot = Arc::new(PacketSlot::new(sets));
    let simulation = Arc::new(Mutex::new(SimulationStatus::default()));
    let audio: SharedTimeline = Arc::new(Mutex::new(Box::new(SilentTimeline)));
    let worker = PictureWorker::spawn(
        Arc::clone(&loading),
        request.world_clock_start_ticks,
        Arc::clone(&mailbox),
        Arc::clone(&slot),
        PictureSelector::default(),
        audio,
        Arc::clone(&simulation),
        true,
        AccuracyFaultSender::disconnected_for_test(),
    );
    let mut rows = BufWriter::new(File::create_new(output.join("frames.jsonl"))?);
    let qualification = if fresh {
        "fresh authored map/stand source entry and declared pad input; no historical transcript or mark-tick parity, native S/H accumulation or production cold-restore acceptance"
    } else {
        "original-input research source scene and ordinary overlays; no native S/H accumulation or production cold-restore acceptance"
    };
    write_json(
        &output.join("manifest.json"),
        &json!({
            "qualification": qualification, "original_state": original,
            "current_application_build": crate::lycostate::executable_identity()?,
            "source": source, "saved_input_target": target, "capture_ticks": ticks,
            "backend_requested": backend, "adapter": format!("{:?}", render.adapter.get_info()),
            "font_requested": format!("{:?}", font), "display": format!("{:?}", presenter.display),
            "render_target": {"mode": "normal", "width": expected_target.width,
                "height": expected_target.height, "sample_count": expected_target.sample_count},
            "asset_notes": assets.notes, "native_history_reconstructed": false,
            "historical_metadata_adapted_in_memory": !fresh, "new_input_injected": fresh,
            "historical_transcript_installed": !fresh,
            "fixture_kind": if fresh { "fresh-source-map" } else { "original-input-source-scene" },
            "fresh_map_entry": fresh_entry,
            "fresh_seed_clock": fresh_seed_clock,
            "max_captures": MAX_CAPTURES, "max_tick": MAX_TICK, "budget_seconds": budget.as_secs(),
            "same_packet_repeats": repeats,
            "per_triangle_feedback_baseline": std::env::var_os("LYCORIS_RESEARCH_FEEDBACK_BASELINE").is_some_and(|value| value == "1"),
            "dissolve_prerequisites": "ordinary outgoing capture-pending source scenes are also rendered once per native identity",
        }),
    )?;
    let mut captured = BTreeSet::new();
    let mut dissolve_captures = BTreeSet::new();
    let mut battle_captures = BTreeSet::new();
    let mut failures = Vec::new();
    let until = *ticks.last().unwrap();
    let mut steps = 0usize;
    let mut run_error = None;
    let mut pad = lycoris_engine::pad::Ps2PadState::default();
    while session.tick().0 < until {
        if Instant::now() >= deadline || steps >= MAX_TICK as usize * 4 {
            run_error = Some("source input reconstruction exceeded its time/step bound".to_owned());
            break;
        }
        steps += 1;
        let step = if let Some(entry) = &fresh_entry {
            let next = session.tick().0 + 1;
            let (_, mask, sticks) = entry
                .pads
                .iter()
                .rev()
                .find(|row| row.0 <= next)
                .copied()
                .unwrap_or((0, 0, [128; 4]));
            pad.sample(true, mask, sticks, [0; 12]);
            session.set_pad_state(pad);
            session.run().map(|_| ())
        } else if let Some(rows) = extend.as_ref().filter(|_| session.tick().0 >= target) {
            let next = session.tick().0 + 1;
            let mask = rows
                .iter()
                .rev()
                .find(|row| row.0 <= next)
                .map_or(0, |row| row.1);
            pad.sample(true, mask, [128; 4], [0; 12]);
            session.set_pad_state(pad);
            session.run().map(|_| ())
        } else {
            replay_source_step(&mut session, target)
        };
        if let Err(error) = step {
            run_error = Some(error.to_string());
            break;
        }
        let tick = session.tick().0;
        let requested = ticks.contains(&tick);
        let prerequisite = session
            .world()
            .dissolve_frame
            .filter(|frame| frame.capture_pending && !dissolve_captures.contains(&frame.id));
        // A battle-in fade holds battle entry until the presenter has captured
        // its outgoing picture, so that frame is drawn even when unrequested.
        let battle_prerequisite = session
            .world()
            .battle
            .presentation
            .battle_in_frame()
            .filter(|frame| frame.capture_pending && !battle_captures.contains(&frame.id));
        if (!requested || captured.contains(&tick))
            && prerequisite.is_none()
            && battle_prerequisite.is_none()
        {
            continue;
        }
        if dissolve_captures.len() >= MAX_CAPTURES && prerequisite.is_some() {
            run_error = Some("dissolve prerequisite count exceeded 64".to_owned());
            break;
        }
        let observation = observation(&session);
        if let Some(page) = live_page(&session, 0) {
            channel.publish(page);
        }
        let lease = session
            .latest()
            .ok_or_else(|| invalid("selected Run has no published snapshot"))?;
        let snapshot = lease.snapshot();
        let identity = json!({"tick": snapshot.tick.0, "epoch": 0, "generation": lease.generation().0,
            "digest": snapshot.digest(), "requested": requested, "source_observation": observation});
        loading.discover_maps(session.visual_map_dependencies());
        if let Err(error) =
            warm_snapshot(&loading, &lease, request.world_clock_start_ticks, deadline)
        {
            run_error = Some(error.to_string());
            serde_json::to_writer(
                &mut rows,
                &json!({"identity": identity, "errors": [error.to_string()]}),
            )?;
            rows.write_all(b"\n")?;
            break;
        }
        {
            let mut status = simulation
                .lock()
                .map_err(|_| invalid("simulation status poisoned"))?;
            status.tick = snapshot.tick;
            status.generation = lease.generation();
            status.capture_hold_pending = Some(snapshot.tick);
            status.visual_map_ids = session.visual_map_dependencies().to_vec();
        }
        mailbox
            .offer(lease.clone_lease(), 0)
            .map_err(|error| invalid(format!("snapshot offer: {error:?}")))?;
        let packet = match await_packet(&slot, &worker, deadline) {
            Ok(packet) => packet,
            Err(error) => {
                run_error = Some(error.to_string());
                break;
            }
        };
        let result = (|| -> io::Result<Value> {
            if packet.tick != snapshot.tick
                || packet.generation != lease.generation()
                || packet.epoch != 0
            {
                return Err(invalid("worker returned a different snapshot identity"));
            }
            let target_model_visibility = if requested {
                fresh_entry
                    .as_ref()
                    .map(|entry| entry.validate_packet(&packet, &session))
                    .transpose()?
                    .unwrap_or(Value::Null)
            } else {
                Value::Null
            };
            let overlay_deadline = (Instant::now() + LOAD_BUDGET).min(deadline);
            while !presenter.overlay_dependencies_ready(&packet) {
                if Instant::now() >= overlay_deadline {
                    return Err(invalid("overlay dependency wait exceeded bound"));
                }
                std::thread::sleep(POLL);
            }
            // Clear diagnostics only; retain ordinary scene/overlay resources,
            // uploaded content, layout and dissolve stores across source scenes.
            presenter.notes.clear();
            presenter.noted_codes.clear();
            presenter.last_overlay = None;
            let before = presenter.overlay_counters();
            presenter.observe(&packet);
            let validation = render
                .device
                .push_error_scope(wgpu::ErrorFilter::Validation);
            let mut errors = Vec::new();
            let mut repeat_rows = Vec::new();
            let mut draw_times = Vec::new();
            let mut pixels = None;
            for repeat in 0..if requested { repeats } else { 1 } {
                if Instant::now() >= deadline {
                    errors.push("render repeats exceeded total time bound".to_owned());
                    break;
                }
                let start = Instant::now();
                let submission = presenter.submit(&render, &packet);
                let submit_ms = start.elapsed().as_secs_f64() * 1000.0;
                let completion = crate::antialias_pass::drain(&render);
                let gpu_finished_ms = start.elapsed().as_secs_f64() * 1000.0;
                // Game::paint forwards the presenter's capture the same way.
                if let Some(id) = presenter.take_battle_capture_ready() {
                    session.set_battle_capture_ready(id);
                }
                if let Err(error) = &submission {
                    errors.push(error.clone());
                }
                if !matches!(&submission, Ok(Submission::Drawn)) {
                    errors.push(format!(
                        "repeat {repeat}: source scene was not drawn: {submission:?}"
                    ));
                }
                if let Err(error) = &completion {
                    errors.push(error.clone());
                }
                pixels = if matches!(&submission, Ok(Submission::Drawn)) && completion.is_ok() {
                    match presenter.view.as_ref() {
                        Some(view) if view.target != expected_target => {
                            errors.push(format!(
                                "source capture target {:?} differs from normal production target {:?}",
                                view.target, expected_target
                            ));
                            None
                        }
                        Some(view) => match source_pixels(view, &render) {
                            Ok(pixels) => Some(pixels),
                            Err(error) => {
                                errors.push(error.to_string());
                                None
                            }
                        },
                        None => {
                            errors.push("drawn packet has no GeometryView".to_owned());
                            None
                        }
                    }
                } else {
                    None
                };
                draw_times.push(gpu_finished_ms);
                repeat_rows.push(
                    json!({"repeat": repeat, "submission": format!("{submission:?}"),
                    "submit_ms": submit_ms, "gpu_finished_ms": gpu_finished_ms,
                    "gpu_wait_ms": gpu_finished_ms - submit_ms,
                    "rgba_sha256": pixels.as_ref().map(|pixels| Sha256::digest_hex(pixels))}),
                );
            }
            let image =
                if let (Some(view), Some(pixels)) = (presenter.view.as_ref(), pixels.as_ref()) {
                    match write_source_png(
                        view,
                        pixels,
                        &output.join(format!("source-scene-tick{tick:06}.png")),
                    ) {
                        Ok(image) => Some(image),
                        Err(error) => {
                            errors.push(error.to_string());
                            None
                        }
                    }
                } else {
                    None
                };
            if let Err(error) = crate::antialias_pass::drain(&render) {
                errors.push(error);
            }
            if let Some(error) = pollster::block_on(validation.pop()) {
                errors.push(error.to_string());
            }
            if let Ok(mut uncaptured) = gpu_errors.lock() {
                errors.append(&mut *uncaptured);
            }
            errors.extend(
                presenter
                    .notes
                    .iter()
                    .chain(packet.diagnostics.iter())
                    .filter(|note| failed_note(note))
                    .cloned(),
            );
            if packet.buffering != 0 {
                errors.push(format!(
                    "{} source dependencies remain buffering",
                    packet.buffering
                ));
            }
            for placement in packet
                .placements
                .iter()
                .filter(|placement| placement.visible && placement.package.is_none())
            {
                if let Some(reason) = placement.unresolved.as_ref() {
                    errors.push(reason.clone());
                }
            }
            errors = notes(&errors);
            let picture_status = worker.status();
            let row = json!({"qualification": qualification, "identity": identity,
                "kind": if requested { "requested" } else { "dissolve-prerequisite" },
                "repeats": repeat_rows, "warmed_gpu_finished": warmed_timings(&draw_times),
                "image": image, "errors": errors,
                "layout": packet.layout, "layout_reused": packet.layout_reused,
                "content": format!("{:016x}", packet.content),
                "prepared_identity": packet.prepared_identity, "global_visual": format!("{:?}", packet.global_visual),
                "target_model_visibility": target_model_visibility,
                "source_qualified_video": packet.global_visual.source_qualified_video(),
                "overlay_before": before, "overlay_after": presenter.overlay_counters(),
                "last_overlay": presenter.last_overlay(), "presenter_notes": notes(presenter.notes()),
                "packet_diagnostics": notes(&packet.diagnostics),
                "picture_status": {"prepared": picture_status.prepared,
                    "last_tick": picture_status.last_tick,
                    "actors_drawn": picture_status.actors_drawn,
                    "actors_published": picture_status.actors_published,
                    "map_items": picture_status.map_items,
                    "map_scene": picture_status.map_scene,
                    "diagnostics": notes(&picture_status.diagnostics)},
                "placements": packet.placements.iter().map(|placement| json!({
                    "actor": format!("{:?}", placement.actor), "character": placement.character,
                    "variant": placement.variant, "disk": placement.disk.map(|disk| disk.0),
                    "selector": placement.selector, "visible": placement.visible,
                    "loaded": placement.package.is_some(), "unresolved": placement.unresolved,
                    "pose_tracks": placement.pose_tracks, "pose_bound": placement.pose_bound,
                    "pose_unbound": placement.pose_unbound, "items": placement.items,
                    "triangles": placement.triangles, "position": placement.position,
                    "root": format!("{:?}", placement.root),
                })).collect::<Vec<_>>(),
                "elapsed_seconds": started.elapsed().as_secs_f64(),
            });
            if !errors.is_empty() {
                failures.push(json!({"tick": tick, "errors": errors}));
            }
            Ok(row)
        })();
        slot.sets().release(packet);
        let row = match result {
            Ok(row) => row,
            Err(error) => {
                failures.push(json!({"tick": tick, "errors": [error.to_string()]}));
                json!({"identity": identity, "errors": [error.to_string()]})
            }
        };
        serde_json::to_writer(&mut rows, &row).map_err(io::Error::other)?;
        rows.write_all(b"\n")?;
        rows.flush()?;
        eprintln!(
            "RESEARCH_SOURCE_SCENE tick={tick} requested={requested} errors={}",
            row["errors"]
        );
        if requested {
            captured.insert(tick);
        }
        if let Some(frame) = prerequisite {
            dissolve_captures.insert(frame.id);
        }
        if let Some(frame) = battle_prerequisite {
            battle_captures.insert(frame.id);
        }
    }
    rows.flush()?;
    drop(worker);
    let unchanged = match (&input, &original) {
        (Some(input), Some(original)) => {
            Some(original["sha256"] == original_metadata(input)?["sha256"])
        }
        (None, None) => None,
        _ => return Err(invalid("inconsistent source-capture provenance")),
    };
    let missing = ticks.difference(&captured).copied().collect::<Vec<_>>();
    write_json(
        &output.join("result.json"),
        &json!({
            "qualification": qualification, "original_state_unchanged": unchanged,
            "fresh_source_entry": fresh,
            "captured_ticks": captured, "missing_ticks": missing, "failed_frames": failures,
            "run_error": run_error, "dissolve_prerequisite_identities": dissolve_captures,
            "replay_steps": steps, "last_tick": session.tick().0,
            "elapsed_seconds": started.elapsed().as_secs_f64(),
        }),
    )?;
    if unchanged == Some(false)
        || !missing.is_empty()
        || !failures.is_empty()
        || run_error.is_some()
    {
        return Err(invalid(format!(
            "research source-scene capture failed; inspect {}",
            output.join("result.json").display()
        )));
    }
    Ok(())
}

#[test]
fn research_capture_selection_is_bounded_before_range_expansion() {
    let ticks = capture_ticks("658..670,785..797,884..890").unwrap();
    assert_eq!(ticks.len(), 33);
    assert_eq!(
        (ticks.first().copied(), ticks.last().copied()),
        (Some(658), Some(890))
    );
    assert_eq!(capture_ticks("1,1,2..3").unwrap().len(), 3);
    for input in ["", "0", "2..1", "1..100000", "100001", "1..64,65", "1..=2"] {
        assert!(
            capture_ticks(input).is_err(),
            "unbounded or invalid selection {input}"
        );
    }
}

#[test]
fn fresh_pad_schedule_preserves_edges_and_rejects_ambiguous_input() {
    let schedule = pad_schedule("1:32:255:128,3:0,5:65535:128:0", 5).unwrap();
    assert_eq!(
        schedule,
        vec![
            (1, 32, [255, 128, 128, 128]),
            (3, 0, [128; 4]),
            (5, u16::MAX, [128, 0, 128, 128])
        ]
    );
    let mut pad = lycoris_engine::pad::Ps2PadState::default();
    let mut edges = Vec::new();
    for tick in 1..=5 {
        let (_, mask, sticks) = schedule
            .iter()
            .rev()
            .find(|row| row.0 <= tick)
            .copied()
            .unwrap_or((0, 0, [128; 4]));
        pad.sample(true, mask, sticks, [0; 12]);
        edges.push((pad.pressed, pad.released));
    }
    assert_eq!(edges, vec![(32, 0), (0, 0), (0, 32), (0, 0), (u16::MAX, 0)]);
    assert!(pad_schedule("", 5).unwrap().is_empty());
    for invalid in [
        "0:0",
        "6:0",
        "1:1,1:0",
        "3:1,2:0",
        "1:65536",
        "1:0:256:128",
        "1:0:128",
        "1:0:128:128:128:128",
        "1:0,",
    ] {
        assert!(
            pad_schedule(invalid, 5).is_err(),
            "accepted ambiguous fresh pad schedule {invalid}"
        );
    }
}

#[test]
fn fresh_declared_clock_preserves_initializer_owners_and_native_boundary() {
    use lycoris_engine::world::clock::{DAY_TICKS, WRAP_TICKS, WorldClock};
    let ticks = fresh_clock("10364340").unwrap();
    assert_eq!(ticks, 2 * DAY_TICKS - 3660);
    let mut clock = WorldClock {
        counters: [42, 91],
        selected: 1,
        running: [true, false],
        enabled: false,
        saved: None,
    };
    set_fresh_clock(&mut clock, ticks);
    assert_eq!(clock.counters, [ticks, 91]);
    assert_eq!(clock.selected, 1);
    assert_eq!(clock.running, [true, false]);
    assert!(!clock.enabled);
    assert_eq!(fresh_clock("0").unwrap(), 0);
    assert_eq!(
        fresh_clock(&(WRAP_TICKS - 1).to_string()).unwrap(),
        (WRAP_TICKS - 1) as i32
    );
    for value in ["-1", "1892160000", "2147483648", "23:59", ""] {
        assert!(
            fresh_clock(value).is_err(),
            "invalid clock accepted: {value}"
        );
    }
}
