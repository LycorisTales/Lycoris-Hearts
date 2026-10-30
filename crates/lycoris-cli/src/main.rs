use clap::{Parser, Subcommand};
use lycoris_core::{DiagnosticEvent, GameBuild, Severity};
use lycoris_formats::source::{DEFAULT_READ_LIMIT, open_source};
use std::{path::PathBuf, process::ExitCode};
mod adpcm_commands;
mod animation_commands;
mod capture_commands;
mod catalog_commands;
mod correspondence_commands;
mod event_commands;
mod event_entry_census;
mod fas_corpus;
mod font_commands;
mod glyph_commands;
mod kods_commands;
mod map_scene_commands;
mod modifier_commands;
mod mpeg2_commands;
mod paf_commands;
mod profile_commands;
mod rmf_commands;
mod sac_commands;
mod savestate_commands;
mod scene_commands;
mod se_commands;
mod seqw_commands;
mod session_commands;
mod texture_commands;

#[derive(Parser)]
#[command(
    name = "lycoris",
    version,
    about = "Lycoris Tales viewer and command-line tools"
)]
struct Args {
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    /// Decode SAC with the portable research profile to a new WAV (never overwrites output).
    SacDecode {
        input: PathBuf,
        output: PathBuf,
        #[arg(
            long,
            default_value_t = 32511,
            allow_hyphen_values = true,
            help = "settled initial gain; not a scene value"
        )]
        gain: i16,
    },
    /// Play SAC through a native 48 kHz device using the portable research profile.
    SacPlay {
        input: PathBuf,
        #[arg(
            long,
            default_value_t = 32511,
            allow_hyphen_values = true,
            help = "settled initial gain; not a scene value"
        )]
        gain: i16,
        #[arg(long, default_value_t = 0)]
        start_sample: u64,
        #[arg(long)]
        mute: bool,
        #[arg(long, default_value_t = 3600)]
        timeout_seconds: u64,
    },
    /// Header-level census of each retail movie's MPEG-2 video; decodes and writes nothing.
    Mpeg2Survey {
        /// Game ISO or directory containing its boot executable.
        #[arg(long)]
        game_path: PathBuf,
        /// Movie id 1-10; repeat for several. Default: every movie.
        #[arg(long = "movie")]
        movies: Vec<u16>,
    },
    /// Decode every retail movie with the built-in MPEG-2 decoder and check the output
    /// against the committed golden hashes.
    Mpeg2Verify {
        /// Game ISO or directory containing its boot executable.
        #[arg(long)]
        game_path: PathBuf,
        /// Movie id 1-10; repeat for several. Default: every movie.
        #[arg(long = "movie")]
        movies: Vec<u16>,
        /// Golden hash file.
        #[arg(long, default_value = "test-support/mpeg2/corpus-hashes.txt")]
        hashes: PathBuf,
        /// Record the hashes instead of checking them; never overwrites the file.
        #[arg(long)]
        write: bool,
    },
    /// Decode-only timing of the built-in MPEG-2 decoder over each retail movie.
    Mpeg2Bench {
        /// Game ISO or directory containing its boot executable.
        #[arg(long)]
        game_path: PathBuf,
        /// Movie id 1-10; repeat for several. Default: every movie.
        #[arg(long = "movie")]
        movies: Vec<u16>,
    },
    /// Probe bounded script steps with explicit zero flags; not event playback.
    EvdProbe {
        path: PathBuf,
        #[arg(long, default_value_t = 1000, value_parser = clap::value_parser!(u32).range(1..=100000))]
        command_budget: u32,
        #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..=1000))]
        steps: u32,
        /// Resolve pending map requests against this source; does not attach scenes.
        #[arg(long)]
        game_path: Option<PathBuf>,
    },
    /// Inspect a raw EVD file and one instruction without executing handlers.
    EvdInspect {
        path: PathBuf,
        #[arg(long, default_value_t = 12)]
        offset: usize,
    },

    EvdMarkerCheck {
        #[arg(long)]
        game_path: PathBuf,
        /// Write the JSON report here instead of stdout. Refuses to overwrite.
        #[arg(long)]
        output: Option<PathBuf>,

        #[arg(long, default_value_t = 100.0)]
        schedule_percent: f32,
        /// Emit a per-script row for every script carrying a marker table.
        #[arg(long)]
        list_scripts: bool,
    },
    /// Inspect FSS camera payloads and optional static world matrices.
    CameraInspect {
        #[arg(long)]
        game_path: PathBuf,
        address: String,
        /// Use identity root and forced scale inheritance; no runtime camera selection.
        #[arg(long)]
        evaluate_hierarchy: bool,

        #[arg(long, num_args = 2, requires = "evaluate_hierarchy")]
        basis_size: Option<Vec<i16>>,
        /// Inspect a background camera request as KIND NUMBER (per FSS tree).
        #[arg(long, num_args = 2)]
        request: Option<Vec<u32>>,
    },
    /// Inspect an on-disc RLF2 landscape through a read-only VFS address.
    LandscapeInspect {
        #[arg(long)]
        game_path: PathBuf,
        address: String,
        /// Query each group using authored origin/flags, without runtime attachments.
        #[arg(long, num_args = 3, allow_hyphen_values = true)]
        authored_probe: Option<Vec<f32>>,
        /// Bind a static FSS scene using an identity runtime root (inspection only).
        #[arg(long)]
        scene_address: Option<String>,
        /// Resolve this FSS object's top-parent local Y for the static query.
        #[arg(long, requires_all = ["scene_address", "authored_probe"])]
        query_node: Option<usize>,
        /// Explicitly inspect these nodes as volume shadows (loader class override).
        #[arg(long, requires = "scene_address", num_args = 1..)]
        volume_nodes: Vec<usize>,
    },
    /// Inspect authored lights and their FSS references in a scene package.
    LightInspect {
        #[arg(long)]
        game_path: PathBuf,
        address: String,
        /// Evaluate authored dependencies with identity root and forced scale inheritance.
        #[arg(long)]
        evaluate_hierarchy: bool,
        /// Inspect per-object light rows at X,Y,Z in game world coordinates.
        #[arg(long, num_args = 3, allow_hyphen_values = true, requires_all = ["evaluate_hierarchy", "object_mask"])]
        object_position: Option<Vec<f32>>,
        /// Current object light-group mask (decimal, including runtime bits).
        #[arg(long, requires = "object_position")]
        object_mask: Option<u32>,
        /// Reserve one of four rows for hemisphere lighting.
        #[arg(long, requires = "object_position")]
        hemisphere: bool,
        /// Shadow object's world Y, independent of the caster lighting position.
        #[arg(long, allow_hyphen_values = true, requires_all = ["object_position", "shadow_node_limit", "shadow_global_limit", "shadow_base_rate"])]
        shadow_y: Option<f32>,
        #[arg(long, requires = "shadow_y")]
        shadow_node_limit: Option<u8>,
        #[arg(long, requires = "shadow_y")]
        shadow_global_limit: Option<u8>,
        #[arg(long, allow_hyphen_values = true, requires = "shadow_y")]
        shadow_base_rate: Option<f32>,
    },
    /// Prepare one model package and report asset resolution with explicit state.
    ModelInspect {
        #[arg(long)]
        game_path: PathBuf,
        address: String,
        /// Use the inspected initial camera TEXA, not arbitrary runtime state.
        #[arg(long)]
        initial_camera_texa: bool,
        /// Evaluate standard nodes with identity runtime root and constructor scale mode.
        #[arg(long)]
        evaluate_hierarchy: bool,
    },
    /// Inspect final VIF register state of a bounded raw file span (decimal offsets).
    VifState {
        #[arg(long)]
        input: PathBuf,
        #[arg(long)]
        offset: u64,
        #[arg(long)]
        length: usize,
    },
    /// Decode every nonempty kind-0 entry's model-package slot. Ctrl+C cancels.
    ModelPackageCheck {
        #[arg(long)]
        game_path: PathBuf,
    },
    /// Decode every FAS/HFAS animation package on the source. Ctrl+C cancels.
    FasCorpusCheck {
        #[arg(long)]
        game_path: PathBuf,
    },
    /// Sample one FAS/HFAS animation package at one frame. Applies nothing.
    FasSample {
        #[arg(long)]
        game_path: PathBuf,
        /// VFS address of the package, e.g. `1209#1.1/2` or `212/4~0`.
        #[arg(long)]
        address: String,
        /// Track name or index; every track when omitted.
        #[arg(long)]
        track: Option<String>,
        #[arg(long, allow_hyphen_values = true)]
        frame: f32,
        /// Write the machine-readable report here instead of standard output.
        #[arg(long)]
        report: Option<PathBuf>,
    },
    /// Report the play length of every FAS/HFAS package on the source.
    FasLengthCheck {
        #[arg(long)]
        game_path: PathBuf,
        /// Write the machine-readable report here instead of standard output.
        #[arg(long)]
        output: Option<PathBuf>,
    },
    /// Decode every IDOM modifier record and FISP sprite pack in the model
    /// packages of a source. Applies nothing. Ctrl+C cancels.
    ModifierCorpusCheck {
        #[arg(long)]
        game_path: PathBuf,
        /// Write the machine-readable report here instead of standard output.
        #[arg(long)]
        output: Option<PathBuf>,
    },
    /// Classify every disk file of a source with the engine's own file-number
    /// formulas and confirm each entity package against its own bytes.
    CatalogCheck {
        #[arg(long)]
        game_path: PathBuf,
        /// Write the machine-readable report here instead of standard output.
        #[arg(long)]
        output: Option<PathBuf>,
    },
    /// Decode one RMF1 message container to JSON; never overwrites the output.
    RmfDecode {
        /// A file path, or a VFS address when --game-path is given.
        #[arg(long)]
        input: String,
        #[arg(long)]
        output: PathBuf,
        #[arg(long)]
        game_path: Option<PathBuf>,
        /// Start at the first RMF1 magic in the input.
        #[arg(long)]
        find_magic: bool,
        /// Read the packet offset table at 0x14: the Japanese release layout,
        /// which 57 USA map message files also use (see rmf-format.md).
        #[arg(long)]
        japanese_layout: bool,
        /// Add the heuristic glyph-run scan; inspection output, not semantics.
        #[arg(long)]
        inspect_text: bool,
        /// End the last packet at the payload end, as the legacy tool does,
        /// instead of at the file-local glyph block.
        #[arg(long)]
        payload_end: bool,
        /// Decode structure only; claim no character identity for any word.
        #[arg(long)]
        no_glyph_table: bool,
    },
    /// Decode every RMF1 container reachable through the event message files and
    /// the map archives. Ctrl+C cancels.
    RmfCorpusCheck {
        #[arg(long)]
        game_path: PathBuf,
    },

    FontInspect {
        #[arg(long)]
        game_path: PathBuf,
        #[arg(long)]
        output: PathBuf,
        /// Reserved for tile-sheet export. No in-house PNG
        /// writer, so the directory is reported as skipped and nothing is
        /// written to it.
        #[arg(long)]
        png: Option<PathBuf>,
    },

    FontCheck {
        #[arg(long)]
        game_path: PathBuf,
    },

    /// Export source font pixels and native character codes for local mapping review.
    FontGlyphExport {
        #[arg(long)]
        game_path: PathBuf,
        /// New JSON file; contains source font artwork and is intended for ignored docs.
        #[arg(long)]
        output: PathBuf,
    },

    PafInspect {
        #[arg(long)]
        game_path: PathBuf,

        #[arg(long)]
        index: usize,
        #[arg(long)]
        output: PathBuf,
    },
    /// Parse every PAF1 block reachable through the data centre's PAF index and
    /// report structure agreement and command-slot coverage.
    PafCorpusCheck {
        #[arg(long)]
        game_path: PathBuf,
        /// Write the JSON report to this path instead of standard output.
        #[arg(long)]
        report: Option<PathBuf>,
    },

    TextureCorpusCheck {
        #[arg(long)]
        game_path: PathBuf,
        /// Write the JSON report to this path instead of standard output.
        #[arg(long)]
        report: Option<PathBuf>,
    },
    /// Resolve a VFS address and inspect its package chain.
    VfsInspect {
        #[arg(long)]
        game_path: PathBuf,
        address: String,
        #[arg(long)]
        chain: bool,
        #[arg(long)]
        vif: bool,
    },
    /// Decode the DNAL and RTA records of every map archive. Ctrl+C cancels.
    MapRecordCheck {
        #[arg(long)]
        game_path: PathBuf,
    },
    /// Decode the person schedule corpus: files 184/185 through datacenter slot 7.
    ScheduleCheck {
        #[arg(long)]
        game_path: PathBuf,
    },
    /// Validate all available entity metadata; Ctrl+C cancels.
    DatacenterCheck {
        #[arg(long)]
        game_path: PathBuf,
    },
    /// Inspect an entity's datacenter regions and indexed entries.
    EntityList {
        #[arg(long)]
        game_path: PathBuf,
        #[arg(long)]
        entity: u32,
    },

    KodsSpanProbe {
        #[arg(long)]
        game_path: PathBuf,
        #[arg(long = "disk", required = true)]
        disks: Vec<u32>,
    },
    /// Identify a source build from boot and decoded save-namespace evidence.
    SourceBuild {
        #[arg(long)]
        game_path: PathBuf,
    },
    /// Decode a disk file's SLZ/SLE chain and compare its single block to a raw reference.
    SlzCompare {
        #[arg(long)]
        game_path: PathBuf,
        #[arg(long)]
        index: u32,
        #[arg(long)]
        reference_path: PathBuf,
    },
    /// List indexed files in a game ISO or extracted folder without modifying it.
    SourceList {
        #[arg(long)]
        game_path: PathBuf,
    },
    /// Compare every indexed byte in two sources. Progress on stderr; Ctrl+C cancels.
    SourceCompare {
        #[arg(long)]
        game_path: PathBuf,
        #[arg(long)]
        reference_path: PathBuf,
    },
    /// Report implemented foundation and outstanding milestones.
    Status,
    /// Decode PS2 ADPCM to a new 16-bit mono WAV (never overwrites output).
    AdpcmDecode {
        /// Raw ADPCM/SEQW file, or a VFS address when --game-path is given.
        #[arg(long)]
        input: String,
        #[arg(long)]
        output: PathBuf,
        /// Playback rate to label the WAV with; 24000 is the measured voice rate.
        #[arg(long, default_value_t = 24000)]
        rate: u32,
        /// Resolve --input as a read-only VFS address in this source.
        #[arg(long)]
        game_path: Option<PathBuf>,
        /// Out-of-range shift/filter policy; defaults to documented hardware.
        #[arg(long, value_enum, default_value_t = adpcm_commands::HeaderPolicy::Hardware)]
        mode: adpcm_commands::HeaderPolicy,
        /// Sample record to export when the input is a SEQW container.
        #[arg(long, default_value_t = 0)]
        sample: usize,
        /// Also decode the stored tail past the SPU end block; the SPU does not.
        #[arg(long)]
        stored_tail: bool,
    },
    /// Decode every reachable ADPCM body and report flag/decode statistics.
    AdpcmCorpusCheck {
        #[arg(long)]
        game_path: PathBuf,
        /// Write the machine-readable report here instead of standard output.
        #[arg(long)]
        report: Option<PathBuf>,
        /// Skip the per-map SE banks; the datacenter kinds are still walked.
        #[arg(long)]
        skip_maps: bool,
    },
    /// Write one SEQW container's full parsed model as JSON (never overwrites).
    SeqwInspect {
        #[arg(long)]
        game_path: PathBuf,
        /// Read-only VFS address of the container, e.g. `3` for the keep-SE bank.
        #[arg(long)]
        path: String,
        #[arg(long)]
        output: PathBuf,
    },
    /// Synthesise one SEQW sequence record to a new stereo 48 kHz WAV through
    /// the IOP sequencer and the SPU2 voice model (never overwrites).
    SeRender {
        #[arg(long)]
        game_path: PathBuf,
        /// `keep`, `map:<id>` or `kind:<k>/<file>`.
        #[arg(long)]
        bank: String,
        #[arg(long)]
        id: u32,
        #[arg(long)]
        output: PathBuf,

        #[arg(long)]
        packed: Option<String>,
        /// Engine ticks to render; the render stops early once nothing sounds.
        #[arg(long, default_value_t = 300)]
        ticks: u64,

        #[arg(long, default_value_t = 0x70)]
        p6: u8,
        /// `PlaySe` `p7`, the pan offset around 0x40.
        #[arg(long, default_value_t = 0x40)]
        p7: u8,
        /// `PlaySe` `p8`, a pitch offset in units of 12/128 semitone.
        #[arg(long, default_value_t = 0, allow_hyphen_values = true)]
        p8: i16,
        /// Write the JSON report here instead of standard output.
        #[arg(long)]
        report: Option<PathBuf>,
    },
    /// Render every SE request of an `event-trace` report over a tick window
    /// (never overwrites). BGM requests are reported, not rendered.
    SeTraceRender {
        #[arg(long)]
        game_path: PathBuf,
        /// An `event-trace` JSON report.
        #[arg(long)]
        trace: PathBuf,
        #[arg(long, default_value_t = 300)]
        ticks: u64,
        #[arg(long)]
        output: PathBuf,
        #[arg(long)]
        report: PathBuf,
    },
    /// Render an `event-trace` report's SE, BGM and dialogue voice onto one
    /// audio timeline (never overwrites).
    AudioTraceRender {
        #[arg(long)]
        game_path: PathBuf,
        /// An `event-trace` JSON report.
        #[arg(long)]
        trace: PathBuf,
        #[arg(long, default_value_t = 300)]
        ticks: u64,
        /// `TICK:PAGE`, repeatable. An operator-supplied page voice; the script
        /// itself requests voices through RMF pages, which this port does not
        /// run, and the report says so.
        #[arg(long)]
        voice: Vec<String>,
        /// Optional stereo 48 kHz WAV; the report is written either way.
        #[arg(long)]
        output: Option<PathBuf>,
        #[arg(long)]
        report: PathBuf,

        #[arg(long)]
        device: bool,
        #[arg(long, default_value_t = 60)]
        device_timeout_seconds: u64,
    },
    /// Drive the audio playback service from a recorded request stream at
    /// the engine's own rate into a muted device, and report queued/rendered/
    /// missing frames, the audio clock per tick, the four diagnostic groups,
    /// the session generations and any seek gap, or export a listening WAV
    /// without opening a device. Never plays audible output itself.
    AudioServiceRun {
        #[arg(long)]
        game_path: PathBuf,
        /// An `event-trace` or `session-run` JSON report.
        #[arg(long)]
        trace: PathBuf,
        #[arg(long, default_value_t = 600)]
        ticks: u64,
        /// Device rate to ask for. A refusal is reported, not a crash.
        #[arg(long)]
        rate: Option<u32>,
        /// Seek at this tick, under a new session generation.
        #[arg(long)]
        seek_at: Option<u64>,
        /// The tick the seek lands on. Must be before `--seek-at`.
        #[arg(long)]
        seek_to: Option<u64>,
        /// Export unmuted stereo 48 kHz PCM16 through the service without a
        /// device. Refuses an existing output; does not establish listening validation.
        #[arg(long, conflicts_with_all = ["rate", "seek_at", "seek_to"])]
        wav: Option<PathBuf>,
        /// A **second** voice asset source — the other release, as a folder or
        /// an ISO — for the dual-language recording mode. Only kind-3 dialogue
        /// voices are read from it; BGM and SE stay with `--game-path`, which
        /// is what makes the two lanes' music and effects sample-identical.
        #[arg(long)]
        voice_source_2: Option<PathBuf>,
        /// Export the second lane's complete mix here, beside `--wav`. Needs
        /// `--wav` and `--voice-source-2`; refuses an existing output.
        #[arg(long, requires_all = ["wav", "voice_source_2"])]
        wav_2: Option<PathBuf>,
        /// Write the JSON report here; never overwrites.
        #[arg(long)]
        report: PathBuf,
    },

    AudioDeviceProbe {
        /// Device rate to ask for. A refusal is reported, not a crash.
        #[arg(long)]
        rate: u32,
        #[arg(long, default_value_t = 5)]
        seconds: u64,
        /// Close and reopen the stream this many seconds in, exercising the
        /// recovery path with a simulated loss.
        #[arg(long)]
        simulate_loss_at: Option<u64>,
        /// Write the JSON report here instead of standard output; never
        /// overwrites.
        #[arg(long)]
        report: Option<PathBuf>,
    },
    /// Walk every SEQW bank a source holds and report structure statistics.
    SeqwCorpusCheck {
        #[arg(long)]
        game_path: PathBuf,
        /// Write the machine-readable report here instead of standard output.
        #[arg(long)]
        report: Option<PathBuf>,
        /// Skip the per-map SE banks; the datacenter kinds are still walked.
        #[arg(long)]
        skip_maps: bool,
    },
    /// Compare two exported captures under the plan's migration tolerances and
    /// write a gate report. Measures; does not decide. Output paths are never
    /// overwritten, so two runs cannot share a destination.
    CaptureCompare {
        #[arg(long)]
        expected: PathBuf,
        #[arg(long)]
        actual: PathBuf,
        /// Write the gate report JSON here; must not already exist.
        #[arg(long)]
        report: PathBuf,
        /// Also write an error heatmap PNG here; must not already exist.
        #[arg(long)]
        heatmap: Option<PathBuf>,

        #[arg(long)]
        mask: Option<PathBuf>,
        /// Scaling policy. `none` is the only one: a size mismatch is refused
        /// rather than resampled, so a comparison against a console reference
        /// runs at the console's own size.
        #[arg(long, value_parser = [capture_commands::SCALE_POLICY_NONE], default_value = capture_commands::SCALE_POLICY_NONE)]
        scale: String,
    },
    /// Enforce a written gate report. Exits non-zero when the verdict is a
    /// failure; expected output is never updated to match a differing result.
    CaptureGate {
        #[arg(long)]
        report: PathBuf,
    },
    /// Collect every console comparison under a directory into one summary.
    ///
    /// The comparisons are produced by `lycoris-viewer --console-compare`,
    /// which needs a GPU; this reads what it wrote and measures nothing itself.
    /// Needs no GPU.
    ConsoleCompareSummary {
        /// Directory containing console comparison reports.
        #[arg(long)]
        directory: PathBuf,
        /// Where the summary is written; must not already exist.
        #[arg(long)]
        out: PathBuf,
    },
    /// Export one model's landmark points — node pivots and authored
    /// bounding-sphere centres from the render crate's scene build — and,
    /// optionally, the inspection camera the capture path frames it with.
    CaptureLandmarks(correspondence_commands::LandmarkArgs),
    /// Measure projected displacement between two camera descriptions over a
    /// landmark set, and on the pixels of two captures when both are supplied.
    /// Measures; does not decide. Output paths are never overwritten.
    CaptureDisplacement(correspondence_commands::DisplacementArgs),
    /// Rebuild the structural draw list for every model in the frozen legacy
    /// `render_baseline.json` and compare it item by item. Reads the baseline;
    /// never rewrites it. Needs no GPU.
    RenderBaselineCheck {
        #[arg(long)]
        game_path: PathBuf,
        /// The frozen legacy baseline file, read only.
        #[arg(long)]
        baseline: PathBuf,
        /// Write the machine-readable report here instead of standard output;
        /// must not already exist.
        #[arg(long)]
        output: Option<PathBuf>,
        /// Pose each entry that names an animation at the baseline's own
        /// `anim` address and `frame`, applying sampled visibility, colour and
        /// alpha rates before the draw list is built.
        #[arg(long)]
        animate: bool,
    },
    /// Build every map archive's static scene (slot-3 chain, slot-5 terrain,
    /// authored lights, entry-script visibility, world-clock band) and report
    /// per-map counts and failures. Needs no GPU.
    MapSceneCheck {
        #[arg(long)]
        game_path: PathBuf,
        /// The explicit 0..120 day-clock frame the schedule band is chosen for.
        #[arg(long, default_value_t = 0.0)]
        day_frame: f64,
        /// Write the machine-readable report here instead of standard output;
        /// must not already exist.
        #[arg(long)]
        output: Option<PathBuf>,
    },

    SavestateFrame {
        /// A directory written by scripts/extract-savestate.py.
        #[arg(long)]
        extracted: PathBuf,
        /// PNG to write; must not already exist.
        #[arg(long)]
        output: PathBuf,
        /// Register report to write; must not already exist.
        #[arg(long)]
        report: PathBuf,
    },
    /// Decode every savestate's displayed frame into `<stem>.png`,
    /// `<stem>.gs.json` and `<stem>.screenshot-compare.json`. Needs no GPU.
    SavestateFrames {
        /// Directory of `.p2s` savestates; names the fixture set, never opened.
        #[arg(long)]
        references: PathBuf,
        /// Directory containing the extracted savestate members.
        #[arg(long)]
        extracted: PathBuf,
        /// Output directory; individual files must not already exist.
        #[arg(long)]
        out: PathBuf,

        #[arg(long)]
        full_frame: bool,
    },

    SavestateCamera {
        /// A directory written by scripts/extract-savestate.py.
        #[arg(long)]
        extracted: PathBuf,
        /// The build this dump is expected to be; verified, never assumed.
        #[arg(long, value_parser = ["usa", "debug"])]
        build: String,
        /// Report to write; must not already exist.
        #[arg(long)]
        report: PathBuf,
    },

    SavestateWorld {
        /// A directory written by scripts/extract-savestate.py.
        #[arg(long)]
        extracted: PathBuf,
        /// The build this dump is expected to be; verified, never assumed.
        #[arg(long, value_parser = ["usa", "debug"])]
        build: String,
        /// Report to write; must not already exist.
        #[arg(long)]
        report: PathBuf,
        /// A `savestate-camera` report for the same dump. When given, each
        /// character's world position is projected through its view and screen
        /// matrices and the report says whether it lands inside the viewport.
        #[arg(long)]
        camera: Option<PathBuf>,
        /// The console frame's size, WIDTHxHEIGHT, so the projection also
        /// reports the pixel the blit puts each character at.
        #[arg(long)]
        frame_size: Option<String>,
    },
    /// Run the script interpreter over one real event script for N ticks and
    /// report every executed command in order. Renders nothing and owns no
    /// world subsystem: actor/camera/audio/effect commands are decoded only.
    EventTrace {
        #[arg(long)]
        game_path: PathBuf,
        /// FILE/SCRIPT, e.g. 757/2. Set bit 15 of FILE for the disk-187 table.
        #[arg(long)]
        event: String,
        #[arg(long, default_value_t = 300, value_parser = clap::value_parser!(u32).range(1..=1000000))]
        ticks: u32,

        #[arg(long, default_value_t = 1)]
        mode: u8,

        #[arg(long, default_value_t = 0.0)]
        schedule_percent: f32,
        /// InitRandom seed. The console derives one from EE timer 0 at boot,
        /// so a reproducible run must pin it here.
        #[arg(long, default_value_t = 0)]
        seed: u32,

        #[arg(long, default_value = "off", value_parser = ["on", "off"])]
        debug_block: String,
        /// Write the JSON report here instead of stdout. Refuses to overwrite.
        #[arg(long)]
        report: Option<PathBuf>,
    },
    /// Run the interpreter over every event script a source holds and report
    /// opcode coverage (implemented / decoded-only / unknown) and diagnostics.
    EventSweep {
        #[arg(long)]
        game_path: PathBuf,
        #[arg(long, default_value_t = 60, value_parser = clap::value_parser!(u32).range(1..=1000000))]
        ticks: u32,
        #[arg(long, default_value_t = 1)]
        mode: u8,
        #[arg(long, default_value_t = 0)]
        seed: u32,
        /// Config event flag 8000, the debug block gate (`on`/`off`).
        #[arg(long, default_value = "off", value_parser = ["on", "off"])]
        debug_block: String,
        /// Write the JSON report here instead of stdout. Refuses to overwrite.
        #[arg(long)]
        report: Option<PathBuf>,
    },
    /// Run the authoritative playback session headless: every engine Run at the
    /// established rate, with world state, a bounded tick history, checkpoints
    /// and a per-tick digest. Renders nothing and opens no audio device.
    SessionRun {
        #[arg(long)]
        game_path: PathBuf,
        /// FILE/SCRIPT, e.g. 757/2. Set bit 15 of FILE for the disk-187 table.
        #[arg(long)]
        event: String,
        #[arg(long, default_value_t = 300, value_parser = clap::value_parser!(u32).range(1..=1000000))]
        ticks: u32,
        /// Write the JSON report here instead of stdout. Refuses to overwrite.
        #[arg(long)]
        report: Option<PathBuf>,
        /// Checkpoint interval in ticks. The plan's value is 120.
        #[arg(long, default_value_t = 120, value_parser = clap::value_parser!(u64).range(1..=1000000))]
        checkpoint_every: u64,
        /// After the run, restore the nearest checkpoint, replay to this tick
        /// and verify the digest matches uninterrupted execution.
        #[arg(long)]
        seek: Option<u64>,

        #[arg(long, default_value_t = 1)]
        mode: u8,
        /// InitRandom seed. The console derives one from EE timer 0 at boot,
        /// so a reproducible run must pin it here.
        #[arg(long, default_value_t = 0)]
        seed: u32,

        #[arg(long, default_value_t = 0.0)]
        schedule_percent: f32,
        /// Current/controlling character saved at `[cfg+0x830]`. Character 1
        /// is Jack, the reset default; scripts address it as `0x26AC`.
        #[arg(long, default_value_t = 1)]
        current_character: u16,

        #[arg(long, default_value_t = 0)]
        particle_fast_seed: u32,

        #[arg(long, default_value_t = 0, allow_negative_numbers = true)]
        window_auto_confirm: i64,

        #[arg(long, default_value_t = -1, allow_negative_numbers = true)]
        balloon_row: i64,

        #[arg(long, default_value = "profile", value_parser = ["on", "off", "profile"])]
        debug_block: String,
        /// `preview` continues past renderer-owned forms a headless run cannot
        /// qualify (CPersistence, AA history); `strict` stops on them.
        #[arg(long, default_value = "strict", value_parser = ["strict", "preview"])]
        accuracy: String,

        #[arg(long, default_value_t = -1, allow_negative_numbers = true)]
        debug_pad_press: i64,
        /// The menu row `--debug-pad-press` walks to before it commits with
        /// the button the script is polling for. Negative is row 0, the
        /// default.
        #[arg(long, default_value_t = -1, allow_negative_numbers = true)]
        debug_pad_row: i64,
        /// `TICK:KEY`, repeatable (and comma-separated): deliver one session
        /// button at an executed tick through the same queue the viewer's
        /// keyboard fills (`PlaybackSession::push_window_input`). KEY is up,
        /// down, confirm or cancel. It exercises a live chooser headlessly; it
        /// writes nothing a player could not press.
        #[arg(long)]
        window_input: Vec<String>,

        #[arg(long, default_value_t = false)]
        message_auto_advance: bool,

        #[arg(long, default_value = "on", value_parser = ["on", "off"])]
        preload_map: String,
        /// Override the automatically selected starting map for this preview.
        #[arg(long)]
        starting_map: Option<u32>,
        /// Drop the per-tick rows before this tick from the report, so the
        /// bounded row budget lands on a late window of a long run. Counters,
        /// digests and every other section are unaffected; only which Runs get
        /// a row changes.
        #[arg(long)]
        rows_from: Option<u64>,

        #[arg(long)]
        profile: Option<PathBuf>,

        #[arg(long, allow_hyphen_values = true)]
        world_clock_ticks: Option<i32>,
        /// A **second** voice asset source — the other release, as a folder or
        /// an ISO — for the dual-language recording mode. Kind-3 dialogue
        /// voices only; every other answer still comes from `--game-path`.
        #[arg(long)]
        voice_source_2: Option<PathBuf>,
        /// Hold every voiced page until **both** lanes' clips have ended
        /// (`PlaybackPolicy::dual_voice_wait`). Off by default and a stated
        /// departure from console timing; needs `--voice-source-2`.
        #[arg(long, requires = "voice_source_2")]
        dual_voice_wait: bool,
    },

    ProfileReport {
        #[arg(long)]
        game_path: PathBuf,
        /// A `lycoris-profile 1` file applied on top of the fresh state.
        #[arg(long)]
        profile: Option<PathBuf>,
        /// Personal ids to print in full. Repeatable.
        #[arg(long)]
        character: Vec<u32>,
        /// Also diff the executed initializer against the older static table.
        #[arg(long)]
        compare_static: bool,
        /// Write the resulting state out as a profile file. Refuses to
        /// overwrite.
        #[arg(long)]
        write_profile: Option<PathBuf>,

        #[arg(long)]
        trace_event: Vec<String>,
        /// Ticks for --trace-event.
        #[arg(long, default_value_t = 400, value_parser = clap::value_parser!(u32).range(1..=100000))]
        trace_ticks: u32,
        /// Write the JSON report here instead of stdout. Refuses to overwrite.
        #[arg(long)]
        report: Option<PathBuf>,
    },
    /// Dump one map's slot-3 particle package: every SSFPARTICLE field, the
    /// selected FISP element and every sprite record. Simulates nothing.
    ParticleSource {
        #[arg(long)]
        game_path: PathBuf,
        #[arg(
            long,
            required_unless_present = "actor_disk",
            conflicts_with = "actor_disk"
        )]
        map: Option<u32>,

        #[arg(long)]
        actor_disk: Option<u32>,
        /// The modelling selector that goes with `--actor-disk`; omitted means
        /// the package's own first non-empty kind-0 entry.
        #[arg(long, requires = "actor_disk")]
        actor_selector: Option<u8>,
        /// Write the JSON report here instead of stdout.
        #[arg(long)]
        report: Option<PathBuf>,
        /// Also write each node's decoded particle image as raw RGBA here.
        #[arg(long)]
        image_out: Option<PathBuf>,
        /// Additionally step the decoded tree this many ticks with both seeds
        /// zero and report every live element.
        #[arg(long)]
        simulate_ticks: Option<u32>,
    },
    /// Audit starting-map requirements from every source event payload.
    EventEntryCensus {
        #[arg(long)]
        game_path: PathBuf,
        #[arg(long)]
        report: Option<PathBuf>,
    },
    /// Inspect selected nested map scripts without executing them.
    MapScriptInspect {
        #[arg(long)]
        game_path: PathBuf,
        #[arg(long)]
        map: u32,
        #[arg(long, required = true)]
        script: Vec<u32>,
        #[arg(long)]
        report: PathBuf,
    },
    /// Inspect complete event script commands without executing them.
    EventScriptInspect {
        #[arg(long)]
        game_path: PathBuf,
        #[arg(long)]
        file: u32,
        #[arg(long, required = true)]
        script: Vec<u32>,
        #[arg(long)]
        report: PathBuf,
    },
}
fn run(args: Args) -> Result<(), Box<dyn std::error::Error>> {
    match args.command {
        Command::EventScriptInspect {
            game_path,
            file,
            script,
            report,
        } => {
            let value = event_entry_census::inspect_event_scripts(&game_path, file, &script)?;
            let output = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(report)?;
            serde_json::to_writer_pretty(output, &value)?;
        }
        Command::MapScriptInspect {
            game_path,
            map,
            script,
            report,
        } => {
            let value = event_entry_census::inspect_map_scripts(&game_path, map, &script)?;
            let output = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(report)?;
            serde_json::to_writer_pretty(output, &value)?;
        }
        Command::SessionRun {
            game_path,
            event,
            ticks,
            report,
            checkpoint_every,
            seek,
            mode,
            seed,
            schedule_percent,
            current_character,
            particle_fast_seed,
            window_auto_confirm,
            balloon_row,
            debug_block,
            debug_pad_press,
            debug_pad_row,
            preload_map,
            starting_map,
            rows_from,
            profile,
            world_clock_ticks,
            window_input,
            message_auto_advance,
            voice_source_2,
            dual_voice_wait,
            accuracy,
        } => session_commands::run(
            &game_path,
            &event,
            ticks,
            report.as_ref(),
            checkpoint_every,
            seek,
            mode,
            seed,
            schedule_percent,
            current_character,
            particle_fast_seed,
            u32::try_from(window_auto_confirm).ok(),
            u32::try_from(balloon_row).ok(),
            match debug_block.as_str() {
                "on" => Some(true),
                "off" => Some(false),
                _ => None,
            },
            u32::try_from(debug_pad_press).ok(),
            u32::try_from(debug_pad_row).ok(),
            preload_map == "on",
            starting_map,
            rows_from,
            profile.as_ref(),
            world_clock_ticks,
            &session_commands::parse_window_inputs(&window_input)?,
            message_auto_advance,
            voice_source_2.as_ref(),
            dual_voice_wait,
            accuracy == "preview",
        )?,
        Command::EventEntryCensus { game_path, report } => {
            let result = event_entry_census::run(&game_path)?;
            let text = serde_json::to_string_pretty(&result)?;
            if let Some(path) = report {
                use std::io::Write;
                let mut file = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(path)?;
                file.write_all(text.as_bytes())?;
            } else {
                println!("{text}");
            }
        }
        Command::ParticleSource {
            game_path,
            map,
            actor_disk,
            actor_selector,
            report,
            image_out,
            simulate_ticks,
        } => session_commands::particle_source(
            &game_path,
            map,
            actor_disk.map(|disk| (disk, actor_selector)),
            report.as_ref(),
            image_out.as_ref(),
            simulate_ticks,
        )?,
        Command::EventTrace {
            game_path,
            event,
            ticks,
            mode,
            schedule_percent,
            seed,
            debug_block,
            report,
        } => event_commands::trace(
            &game_path,
            &event,
            ticks,
            mode,
            schedule_percent,
            seed,
            debug_block == "on",
            report.as_ref(),
        )?,
        Command::EventSweep {
            game_path,
            ticks,
            mode,
            seed,
            debug_block,
            report,
        } => event_commands::sweep(
            &game_path,
            ticks,
            mode,
            seed,
            debug_block == "on",
            report.as_ref(),
        )?,
        Command::ProfileReport {
            game_path,
            profile,
            character,
            compare_static,
            write_profile,
            trace_event,
            trace_ticks,
            report,
        } => profile_commands::report(
            &game_path,
            profile.as_ref(),
            &character,
            compare_static,
            write_profile.as_ref(),
            &trace_event,
            trace_ticks,
            report.as_ref(),
        )?,
        Command::SacDecode {
            input,
            output,
            gain,
        } => sac_commands::decode(input, output, gain)?,
        Command::SacPlay {
            input,
            gain,
            start_sample,
            mute,
            timeout_seconds,
        } => sac_commands::play(input, gain, start_sample, mute, timeout_seconds)?,
        Command::Mpeg2Survey { game_path, movies } => {
            mpeg2_commands::survey(&game_path, &movies)?;
        }
        Command::Mpeg2Verify {
            game_path,
            movies,
            hashes,
            write,
        } => {
            mpeg2_commands::verify(&game_path, &movies, &hashes, write)?;
        }
        Command::Mpeg2Bench { game_path, movies } => {
            mpeg2_commands::bench(&game_path, &movies)?;
        }
        Command::EvdProbe {
            path,
            command_budget,
            steps,
            game_path,
        } => {
            use lycoris_engine::{
                flags::EventFlags,
                runtime::ScriptRuntime,
                script::{Cursor, StepEnd},
            };
            use std::io::Read;
            let limit = 16 * 1024 * 1024;
            let mut data = Vec::new();
            std::fs::File::open(&path)?
                .take(limit + 1)
                .read_to_end(&mut data)?;
            let script = lycoris_formats::evd::Script::parse(&data, limit as usize, 65535)?;
            let mut runtime =
                ScriptRuntime::new(script, EventFlags::from_words([0; 256]), Cursor(Some(12)));
            use lycoris_engine::background::{BackgroundSlot, BackgroundSlots, LoadStart};
            let source = game_path
                .as_ref()
                .map(|path| open_source(path, DEFAULT_READ_LIMIT))
                .transpose()?;
            let mut backgrounds =
                BackgroundSlots::from_slots(std::array::from_fn(|_| BackgroundSlot {
                    map: 0,
                    status: 0,
                    flags: 0,
                    resource: None::<lycoris_assets::map_scene::PreparedBackground>,
                }));
            let mut reports = Vec::new();
            let mut failure = None;
            for index in 0..steps {
                match runtime.step_with_background(command_budget as usize, 1., false, || false, |request| {
                    let source = source.as_ref().ok_or_else(|| std::io::Error::new(
                        std::io::ErrorKind::Unsupported, "background load requires --game-path"))?;
                    backgrounds.load_ordinary(request, |map| {
                        let source = source.as_ref();
                let prepared = lycoris_assets::map_archive::PreparedMapArchive::load(
                    source,
                    map,
                    DEFAULT_READ_LIMIT as usize,
                )?;
                let prepared = prepared.map(|archive| lycoris_assets::map_scene::PreparedBackground::prepare(
                    archive, DEFAULT_READ_LIMIT as usize, 65536,
                    lycoris_assets::transform::ScaleFlagMode::ForceInherit, |index| Ok((
                        lycoris_assets::terrain_scene::RuntimeRoot {
                            visibility: lycoris_assets::visibility::VisibilityNode::plain_hierarchy(),
                            matrices: lycoris_assets::transform::translated_root([0.; 3])?,
                            local_position: [0.; 3],
                        }, index as u64 + 1)))).transpose()?;
                        Ok(prepared)
                    }, |_, slot| {
                        // This probe never attaches a scene. Refuse attached owners
                        // until their subsystem teardown is implemented.
                        if slot.status & 0x2040 != 0 {
                            return Err(std::io::Error::new(std::io::ErrorKind::Unsupported,
                                "attached background teardown requires session owner"));
                        }
                        if slot.status != 0 {
                            slot.resource = None;
                            slot.map = 0;
                            slot.status = 0;
                            slot.flags = 0;
                        }
                        Ok(())
                    }, |prepared| Ok(LoadStart::Started(prepared)))
                }) {
                    Ok(report) => {
                        reports.push(
                            serde_json::json!({"step": index, "executed": report.executed,
                            "end": format!("{:?}", report.end), "cursor": runtime.cursor().0}),
                        );
                        if report.end != StepEnd::Yielded {
                            break;
                        }
                    }
                    Err(error) => {
                        failure = Some(error);
                        break;
                    }
                }
            }
            let resolved_background: Vec<_> = backgrounds.slots().iter().enumerate().map(|(index, slot)| {
                serde_json::json!({
                    "slot": index, "map": slot.map, "status": slot.status,
                    "file": slot.resource.as_ref().map(|background| background.archive.file),
                    "static_trees": slot.resource.as_ref().map(|background| background.trees.iter().map(|tree|
                        serde_json::json!({"authored_nodes": tree.authored_nodes,
                            "ordinary_renderers": tree.renderer_sources.len()})).collect::<Vec<_>>()),
                    "scene_attached": false
                })
            }).collect();
            let equipment_parameters = if let (Some(source), Some(request)) =
                (source.as_ref(), runtime.pending_equipment())
            {
                let prepared = lycoris_assets::item_parameters::PreparedItemParameters::load(
                    source.as_ref(),
                    DEFAULT_READ_LIMIT as usize,
                    DEFAULT_READ_LIMIT as usize,
                    65536,
                )?;
                let table = prepared.table()?;
                let item = table.record(u32::from(request.item))?;
                Some(
                    serde_json::json!({"disk":23,"decoded_bytes":prepared.bytes().len(),
                    "records":prepared.bytes().len()/28,"item":request.item,"kind":item.kind(),
                    "equippable":item.equippable(),"modeling_value":item.modeling_value(),
                    "special_effect":item.special_effect(),"effect_parameter":item.effect_parameter(),
                    "revision_checked":true,"equipment_applied":false}),
                )
            } else {
                None
            };
            let set_flags: Vec<u32> = (0..8192)
                .filter(|&index| runtime.flags().get(index))
                .collect();
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "path": path, "profile": "isolated raw script; zero flags; steps are not ticks",
                    "build": "unidentified raw input; debug overlay semantics",
                    "executed": runtime.executed(), "cursor": runtime.cursor().0, "set_flags": set_flags,
                "pending_fade": runtime.pending_fade().map(|request| format!("{request:?}")),
                "pending_background": runtime.pending_background().map(|request| format!("{request:?}")),
                "pending_equipment": runtime.pending_equipment().map(|request| format!("{request:?}")),
                "equipment_parameters": equipment_parameters,
                "resolved_background": resolved_background,
                "background_profile": "synchronous preparation; retained slots; no readiness polling or attachment; identity roots and forced inheritance",
                    "fade_profile": "empty manager; command-triggered delta1/full alpha; no inter-step fade runs, tint or GPU",
                    "fade_colors": runtime.fade_colors(), "steps": reports, "halted": runtime.failed(),
                    "error": failure.as_ref().map(ToString::to_string)
                }))?
            );
            if let Some(error) = failure {
                return Err(error.into());
            }
        }
        Command::EvdInspect { path, offset } => {
            use std::io::Read;
            let limit = 16 * 1024 * 1024;
            let mut data = Vec::new();
            std::fs::File::open(&path)?
                .take(limit + 1)
                .read_to_end(&mut data)?;
            let script = lycoris_formats::evd::Script::parse(&data, limit as usize, 65535)?;
            let command = script.instruction(offset)?;
            let markers = (0..script.marker_count())
                .map(|index| script.marker(index))
                .collect::<Result<Vec<_>, _>>()?;
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "path": path, "bytes": data.len(), "flags": script.flags,
                    "markers": markers, "execution": "not implemented",
                    "instruction": { "offset": offset, "header": command.header,
                        "opcode": command.opcode(), "argument": command.argument(),
                        "keep_going": command.keep_going(), "operand_bytes": command.operands.len(),
                        "ordinary_next_offset": command.next_offset() }
                }))?
            );
        }
        Command::EvdMarkerCheck {
            game_path,
            output,
            schedule_percent,
            list_scripts,
        } => {
            use lycoris_formats::evd;
            if let Some(path) = &output
                && path.exists()
            {
                return Err(format!("refusing to overwrite {}", path.display()).into());
            }
            let source = open_source(&game_path, DEFAULT_READ_LIMIT)?;
            let revision = source.revision()?;
            let identity = lycoris_formats::build::identify(source.as_ref())?;
            let limits = evd::ScanLimits::default();
            let (mut files, mut files_with_scripts, mut scripts, mut with_markers) = (0, 0, 0, 0);
            let (mut marker_entries, mut kind2, mut walked_to_marker) = (0u64, 0u64, 0u64);
            let mut kinds = [0u64; 8];
            let mut opcodes = std::collections::BTreeMap::<u8, u64>::new();
            let (mut f0_words, mut kind2_words, mut scripts_with_kind2_words) = (0u64, 0u64, 0u64);
            let mut out_of_payload = Vec::new();
            let mut past_table = Vec::new();
            let mut rejected = Vec::new();
            let mut container_skips = Vec::new();
            let mut rows = Vec::new();
            // disk -> [scripts, scripts with markers, marker entries, kind-2, out of payload]
            let mut per_disk = std::collections::BTreeMap::<u32, [u64; 5]>::new();
            for index in source.indices() {
                let size = source.size(index)?;
                files += 1;
                if size == 0 || size > DEFAULT_READ_LIMIT {
                    continue;
                }
                let bytes = source.read_range(index, 0, size)?;
                let mut found: Vec<(String, Vec<u8>)> = Vec::new();
                for skip in evd::scan_containers(&bytes, &limits, &mut |path, payload| {
                    found.push((path.to_owned(), payload.to_vec()));
                }) {
                    container_skips.push(serde_json::json!({
                        "disk": index.0, "path": skip.path, "reason": skip.reason}));
                }
                if !found.is_empty() {
                    files_with_scripts += 1;
                }
                for (path, payload) in found {
                    scripts += 1;
                    let disk = per_disk.entry(index.0).or_default();
                    disk[0] += 1;
                    let survey = match evd::survey_markers(&payload, 65535) {
                        Ok(survey) => survey,
                        Err(error) => {
                            rejected.push(serde_json::json!({"disk": index.0, "path": path,
                                "bytes": payload.len(), "stage": "survey",
                                "error": error.to_string()}));
                            continue;
                        }
                    };
                    if !survey.entries.is_empty() {
                        with_markers += 1;
                        disk[1] += 1;
                    }
                    marker_entries += survey.entries.len() as u64;
                    disk[2] += survey.entries.len() as u64;
                    let mut script_kind2 = 0u64;
                    let mut script_outside = 0u64;
                    // The command region ends where the marker table begins
                    // (evd_format.md section 2), so the table start is a far
                    // tighter bound on a marker target than the container
                    // extent, whose last member runs to the container end.
                    let table_start = survey.table_word_offset as usize * 4;
                    let mut script_past_table = 0u64;
                    // Word-aligned census of the command region, not a decode:
                    // it separates "no kind-2 marker" from "no kind-2 F0
                    // command at all". Bounded by the table start because the
                    // last Kods member of a container runs to the container
                    // end, so a payload's tail is often unrelated bytes.
                    let region = if table_start == 0 {
                        payload.as_slice()
                    } else {
                        payload
                            .get(..table_start.min(payload.len()))
                            .unwrap_or(&payload)
                    };
                    let mut kind2_here = 0u64;
                    for word in
                        region.as_chunks::<4>().0.iter().map(|chunk| {
                            u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]])
                        })
                    {
                        if word as u8 == 0xf0 {
                            f0_words += 1;
                            if (word >> 28) & 7 == 2 {
                                kind2_here += 1;
                            }
                        }
                    }
                    kind2_words += kind2_here;
                    if kind2_here != 0 {
                        scripts_with_kind2_words += 1;
                    }
                    for entry in &survey.entries {
                        if table_start != 0 && entry.offset + 4 > table_start {
                            script_past_table += 1;
                            past_table.push(serde_json::json!({
                                "disk": index.0, "path": path, "build": identity.build,
                                "payload_bytes": survey.payload_bytes,
                                "marker_table_byte_offset": table_start,
                                "marker_index": entry.index, "marker_word": entry.word,
                                "byte_offset": entry.offset}));
                        }
                        match entry.kind() {
                            Some(kind) => {
                                if let Some(slot) = kinds.get_mut(kind as usize) {
                                    *slot += 1;
                                }
                                if let Some(word) = entry.command {
                                    *opcodes.entry(word as u8).or_default() += 1;
                                }
                                if kind == 2 {
                                    script_kind2 += 1;
                                }
                            }
                            None => {
                                script_outside += 1;
                                out_of_payload.push(serde_json::json!({
                                    "disk": index.0, "path": path, "build": identity.build,
                                    "payload_bytes": survey.payload_bytes,
                                    "marker_index": entry.index, "marker_word": entry.word,
                                    "byte_offset": entry.offset}));
                            }
                        }
                    }
                    kind2 += script_kind2;
                    disk[3] += script_kind2;
                    disk[4] += script_outside;
                    let walk = match evd::Script::parse(&payload, payload.len(), 65535) {
                        Ok(script) => {
                            let entry = lycoris_engine::script::entry(&script, schedule_percent)?;
                            if entry.walk.matched.is_some() {
                                walked_to_marker += 1;
                            }
                            Some(entry)
                        }
                        Err(error) => {
                            rejected.push(serde_json::json!({"disk": index.0, "path": path,
                                "bytes": payload.len(), "stage": "parse",
                                "error": error.to_string()}));
                            None
                        }
                    };
                    if list_scripts {
                        // Compact rows keep a 40,000-script census readable and
                        // small: see "script_row_fields" for the column names.
                        rows.push(serde_json::json!([
                            index.0,
                            path,
                            survey.payload_bytes,
                            survey.entries.len(),
                            script_kind2,
                            script_outside,
                            script_past_table,
                            kind2_here,
                            walk.map(|walk| walk.walk.entry),
                            walk.and_then(|walk| walk.walk.matched)
                                .map(|marker| marker.index),
                            survey
                                .entries
                                .iter()
                                .filter(|e| e.kind() == Some(2))
                                .map(|e| e.command.map_or(0, |word| (word >> 8) & 0xf_ffff))
                                .collect::<Vec<_>>()
                        ]));
                    }
                }
            }
            source.validate_revision(&revision)?;
            let report = serde_json::json!({
                "game_path": game_path, "build": identity.build,
                "product_code": identity.product_code,
                "profile": "container walk (Kods members, SLZ/SLE chains) over every indexed disk file; marker rule get marker address 002E57D0 / jpn 002C77D0; entry walk set script number 002E4220-002E42EC / jpn 002C6418-002C64E4",
                "schedule_percent": schedule_percent,
                "totals": {"files": files, "files_with_scripts": files_with_scripts,
                    "scripts": scripts, "scripts_with_markers": with_markers,
                    "marker_entries": marker_entries, "kind2_entries": kind2,
                    "kind_counts": kinds, "target_opcodes": opcodes,
                    "f0_words_in_payloads": f0_words, "kind2_words_in_payloads": kind2_words,
                    "scripts_with_kind2_words": scripts_with_kind2_words,
                    "out_of_payload_markers": out_of_payload.len(),
                    "markers_at_or_past_marker_table": past_table.len(),
                    "rejected_scripts": rejected.len(),
                    "containers_skipped": container_skips.len(),
                    "scripts_entered_at_marker": walked_to_marker},
                "out_of_payload": out_of_payload, "at_or_past_marker_table": past_table,
                "rejected": rejected,
                "containers_skipped": container_skips,
                "per_disk_fields": ["disk", "scripts", "scripts_with_markers",
                    "marker_entries", "kind2_entries", "out_of_payload_markers"],
                "per_disk": per_disk.iter().map(|(disk, counts)| serde_json::json!(
                    [disk, counts[0], counts[1], counts[2], counts[3], counts[4]]))
                    .collect::<Vec<_>>(),
                "script_row_fields": ["disk", "container_path", "payload_bytes", "markers",
                    "kind2_markers", "out_of_payload_markers", "markers_at_or_past_table",
                    "kind2_f0_words", "entry_offset", "matched_marker_index",
                    "kind2_percent_hundredths"],
                "scripts": if list_scripts { serde_json::json!(rows) } else {
                    serde_json::json!("not listed; pass --list-scripts") },
            });
            let text = serde_json::to_string(&report)?;
            match output {
                Some(path) => std::fs::write(&path, text)?,
                None => println!("{text}"),
            }
        }
        Command::LandscapeInspect {
            game_path,
            address,
            authored_probe,
            scene_address,
            query_node,
            volume_nodes,
        } => {
            let source = open_source(&game_path, DEFAULT_READ_LIMIT)?;
            let revision = source.revision()?;
            let data = lycoris_formats::vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize)
                .read(&address.parse()?)?;
            let landscape = lycoris_formats::rlf::parse(&data, 255, 1_000_000)?;
            let mut scene_reports = Vec::new();
            if let Some(scene_address) = &scene_address {
                use lycoris_assets::landscape::{
                    BackgroundQuery, SceneObjectName, TerrainInstance,
                };
                let scene_data =
                    lycoris_formats::vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize)
                        .read(&scene_address.parse()?)?;
                let segments = lycoris_formats::chain::segments(&scene_data, 65536)?;
                for (segment_index, segment) in segments
                    .iter()
                    .enumerate()
                    .filter(|(_, s)| s.magic == *b"FSS\0")
                {
                    let tree = lycoris_formats::ssf::parse(segment, 65536, 65536)?;
                    let identity = [
                        [1., 0., 0., 0.],
                        [0., 1., 0., 0.],
                        [0., 0., 1., 0.],
                        [0., 0., 0., 1.],
                    ];
                    // Keep unsupported named objects in matching order: attaching
                    // one must fail explicitly, never fall through to a duplicate.
                    let names: Vec<_> = tree
                        .nodes
                        .iter()
                        .map(|node| SceneObjectName {
                            present: true,
                            name: node.name,
                        })
                        .collect();
                    let mut required = Vec::new();
                    for group in &landscape.groups {
                        if let lycoris_assets::landscape::AttachmentUpdate::Attach {
                            object_index,
                            ..
                        } = lycoris_assets::landscape::attachment_update(
                            group.flags,
                            group.id,
                            Some(&names),
                            65536,
                        )? {
                            required.push(object_index);
                        }
                    }
                    let bound_nodes = required.clone();
                    if let Some(index) = query_node {
                        required.push(index);
                    }
                    let mut scene =
                        lycoris_assets::terrain_scene::StaticTerrainScene::from_tree_with_volumes(
                            &tree,
                            lycoris_assets::terrain_scene::RuntimeRoot {
                                visibility:
                                    lycoris_assets::visibility::VisibilityNode::plain_hierarchy(),
                                local_position: [0.; 3],
                                matrices: lycoris_assets::transform::NodeMatrices {
                                    base: identity,
                                    world: identity,
                                },
                            },
                            lycoris_assets::transform::ScaleFlagMode::ForceInherit,
                            segment_index as u64,
                            65536,
                            &required,
                            &volume_nodes,
                        )?;
                    let loaded_volumes = volume_nodes.iter().map(|&index| {
                        let loaded = scene.volume(scene.object_id(index)?)?;
                        let center = lycoris_assets::terrain_shadow::authored_bounding_center(&tree.nodes[index], &segments)?;
                        Ok::<_, std::io::Error>(serde_json::json!({"node":index,
                            "caster_node":loaded.projection.parameters.caster_node,
                            "plane":loaded.projection.plane,"colour_rate":loaded.projection.colour_rate,
                            "projection_mode":loaded.projection.parameters.projection_mode,
                            "authored_bounding_center":center,
                            "static_world_bounding_center":scene.bounding_center(scene.object_id(index)?, center)?,
                            "authored_probe_y_offset":lycoris_assets::terrain_shadow::authored_probe_y_offset(&tree.nodes[index], &segments)?}))
                    }).collect::<Result<Vec<_>, _>>()?;
                    let mut terrain = TerrainInstance::new(&landscape)?;
                    terrain.bind(Some(&names), 65536, &mut scene)?;
                    let query = if let Some(probe) = &authored_probe {
                        let object = query_node.map(|index| scene.object_id(index)).transpose()?;
                        let result = terrain.query_for_object(
                            BackgroundQuery {
                                point: probe.as_slice().try_into()?,
                                top_parent_y: None,
                                enabled: true,
                                max_triangles_per_group: 1_000_000,
                            },
                            object,
                            &mut scene,
                        )?;
                        Some(
                            serde_json::json!({"height":result.height,"height_bits":result.height.to_bits(),"hit_flags":result.cache_update.as_ref().map(|c| c.hit_flags)}),
                        )
                    } else {
                        None
                    };
                    let groups: Vec<_> = terrain
                        .group_states()
                        .iter()
                        .map(|s| serde_json::json!({"flags":s.flags,"origin":s.origin}))
                        .collect();
                    scene_reports.push(
                        serde_json::json!({"segment":segment_index,"volume_class_override":loaded_volumes,"bound_nodes":bound_nodes,"query_node":query_node,"groups":groups,"query":query}),
                    );
                }
            }
            let mut hits = Vec::new();
            let mut background = None;
            if let Some(probe) = &authored_probe {
                let point: [f32; 3] = probe.as_slice().try_into()?;
                if !point.into_iter().all(f32::is_finite) {
                    return Err("nonfinite terrain probe".into());
                }
                for (index, group) in landscape.groups.iter().enumerate() {
                    if let Some(hit) = lycoris_assets::landscape::query_group(
                        group,
                        landscape.vertices,
                        lycoris_assets::landscape::GroupState::from_authored(group)?,
                        point,
                        1_000_000,
                    )? {
                        hits.push(serde_json::json!({"group":index,"id":group.id,"kind":hit.kind,
                            "triangle":hit.triangle,"height":hit.height,"height_bits":hit.height.to_bits(),
                            "payload":hit.payload,"auxiliary_vertex":hit.auxiliary_vertex}));
                    }
                }
                let mut states = landscape
                    .groups
                    .iter()
                    .map(lycoris_assets::landscape::GroupState::from_authored)
                    .collect::<Result<Vec<_>, _>>()?;
                let result = lycoris_assets::landscape::query_background(
                    Some(&landscape),
                    &mut states,
                    lycoris_assets::landscape::BackgroundQuery {
                        point,
                        top_parent_y: None,
                        enabled: true,
                        max_triangles_per_group: 1_000_000,
                    },
                    |_, _| Ok(()),
                )?;
                if let Some(cache) = result.cache_update {
                    background = Some(
                        serde_json::json!({"height":result.height,"height_bits":result.height.to_bits(),
                        "normal_payload":cache.normal_payload,"event_payload":cache.event_payload,
                        "camera_payload":cache.camera_payload,"hit_flags":cache.hit_flags}),
                    );
                }
            }
            let groups: Vec<_> = landscape
                .groups
                .iter()
                .enumerate()
                .map(|(index, group)| {
                    serde_json::json!({"index":index,"offset":group.offset,"id":group.id,
                    "flags":group.flags,"kind":group.flags & 7,"disabled":group.flags & 0x8000 != 0,
                    "triangles":group.triangles.len()/12,"edges":group.edges.len()/4})
                })
                .collect();
            source.validate_revision(&revision)?;
            println!(
                "{}",
                serde_json::json!({"address":address,"bytes":data.len(),
                "vertices":landscape.vertices.len()/16,"groups":groups,
                "stand_table_bytes":landscape.stand_table.map(|table| table.len()),
                "authored_probe":authored_probe,"group_hits":hits,
                "background_selection":background,
                "scene_address":scene_address,"static_scene_reports":scene_reports,
                "static_scene_profile":"plain_and_ordinary_spf_hierarchy_identity_root_forced_scale_inheritance_no_animation_optional_query_object",
                "query_profile":"authored_origins_and_flags_without_attachment_refresh_or_object_parent_override",
                "evidence_class":"authored_RLF2_structure","runtime_verified":false})
            );
        }
        Command::CameraInspect {
            game_path,
            address,
            evaluate_hierarchy,
            basis_size,
            request,
        } => {
            let source = open_source(&game_path, DEFAULT_READ_LIMIT)?;
            let revision = source.revision()?;
            let data = lycoris_formats::vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize)
                .read(&address.parse()?)?;
            let segments = lycoris_formats::chain::segments(&data, 65536)?;
            let mut cameras = Vec::new();
            let mut requests = Vec::new();
            let basis = basis_size.as_ref().map(|size| {
                lycoris_assets::camera::CameraProjectionState::background_defaults(size[0], size[1])
            });
            for (tree_segment, segment) in segments
                .iter()
                .enumerate()
                .filter(|(_, s)| s.magic == *b"FSS\0")
            {
                let tree = lycoris_formats::ssf::parse(segment, 65536, 65536)?;
                let bound = lycoris_assets::camera::bind(&tree, &segments, 65536)?;
                if let Some(request) = &request {
                    let name =
                        lycoris_assets::camera::requested_camera_name(request[0], request[1]);
                    let mut handlers = vec![None; tree.nodes.len()];
                    for camera in &bound {
                        handlers[camera.node_index] = Some(camera.node_index);
                    }
                    let selected = if let Some(name) = name {
                        lycoris_assets::camera::search_camera(&tree, &handlers, Some(&name))?
                    } else {
                        None
                    };
                    requests.push(serde_json::json!({"tree_segment":tree_segment,
                        "requested_name":name.map(|n| String::from_utf8_lossy(&n).into_owned()),
                        "selected_node":selected,"uses_system_fallback":selected.is_none(),
                        "handler_profile":"all_bound_cameras_present_static_inspection"}));
                }
                let matrices = if evaluate_hierarchy {
                    let identity = [
                        [1., 0., 0., 0.],
                        [0., 1., 0., 0.],
                        [0., 0., 1., 0.],
                        [0., 0., 0., 1.],
                    ];
                    Some(lycoris_assets::lights::evaluate_tree(
                        &tree,
                        &segments,
                        lycoris_assets::transform::NodeMatrices {
                            base: identity,
                            world: identity,
                        },
                        lycoris_assets::transform::ScaleFlagMode::ForceInherit,
                        65536,
                    )?)
                } else {
                    None
                };
                for camera in bound {
                    let world = matrices
                        .as_ref()
                        .and_then(|m| m[camera.node_index])
                        .map(|m| m.world);
                    let record = camera.record;
                    let projection = match (basis.as_ref(), world.as_ref()) {
                        (Some(basis), Some(world)) => {
                            let loaded =
                                lycoris_assets::camera::CameraProjectionState::from_loaded_basis(
                                    basis, &record,
                                );
                            let prepared = loaded.shadow_camera(world)?;
                            Some(serde_json::json!({"scale_278":prepared.scale_278,
                                "culling_transform":prepared.culling_transform,
                                "viewport_290":loaded.viewport_290,"viewport_2a0":loaded.viewport_2a0}))
                        }
                        _ => None,
                    };
                    cameras.push(serde_json::json!({
                        "tree_segment":tree_segment,"node":camera.node_index,"segment":camera.segment_index,
                        "segment_magic":segments[camera.segment_index].magic,
                        "target_node":camera.target_node,"target_roll":camera.target_roll,
                        "name":tree.nodes[camera.node_index].name.map(|n| String::from_utf8_lossy(n).trim_end_matches('\0').to_owned()),
                        "angle":record.angle_260,"angle_bits":record.angle_260.to_bits(),
                        "offsets":[record.offset_298,record.offset_2a8],"use_offsets":record.use_offsets,
                        "field_274":record.field_274,"world":world,
                        "projection":projection,
                        "inverse_view":world.map(|w| lycoris_assets::skin::inverse_rotate_matrix(&w))
                    }));
                }
            }
            source.validate_revision(&revision)?;
            println!(
                "{}",
                serde_json::json!({"address":address,"cameras":cameras,
                "static_identity_root_force_inherit":evaluate_hierarchy,"runtime_verified":false,
                "basis_size":basis_size,"request":request,"requests":requests,
                "projection_basis":if basis.is_some() { "background_defaults_for_supplied_dimensions" } else { "not_supplied" },
                "evidence_class":"authored_camera_binding_and_static_hierarchy"})
            );
        }
        Command::LightInspect {
            game_path,
            address,
            evaluate_hierarchy,
            object_position,
            object_mask,
            hemisphere,
            shadow_y,
            shadow_node_limit,
            shadow_global_limit,
            shadow_base_rate,
        } => {
            let source = open_source(&game_path, DEFAULT_READ_LIMIT)?;
            let revision = source.revision()?;
            let mut vfs =
                lycoris_formats::vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
            let data = vfs.read(&address.parse()?)?;
            let segments = lycoris_formats::chain::segments(&data, 65536)?;
            let mut records = Vec::new();
            for (index, segment) in segments
                .iter()
                .enumerate()
                .filter(|(_, s)| s.magic == *b"TGIL")
            {
                let light = lycoris_formats::tgil::parse(segment.payload())?;
                records.push(serde_json::json!({"segment":index,"offset":segment.offset,"kind":light.kind,"target_node":light.target_node,
                    "colour_bits":light.colour.map(f32::to_bits),"intensity":light.intensity,"intensity_bits":light.intensity.to_bits(),
                    "group_mask":light.group_mask,"casts_shadow":light.casts_shadow,"require_above":light.require_above,
                    "additional_only":light.additional_only,"additional_enabled":light.additional_enabled,
                    "attenuation_cull":light.attenuation_cull,"attenuation_kind":light.attenuation_kind,
                    "shadow_weight_scale":light.shadow_weight_scale,"shadow_weight_scale_bits":light.shadow_weight_scale.to_bits()}));
            }
            let mut bindings = Vec::new();
            let mut object_rows = Vec::new();
            let mut shadow_trees = Vec::new();
            for (tree_segment, segment) in segments
                .iter()
                .enumerate()
                .filter(|(_, s)| s.magic == *b"FSS\0")
            {
                let tree = lycoris_formats::ssf::parse(segment, 65536, 65536)?;
                let matrices = if evaluate_hierarchy {
                    let identity = [
                        [1., 0., 0., 0.],
                        [0., 1., 0., 0.],
                        [0., 0., 1., 0.],
                        [0., 0., 0., 1.],
                    ];
                    Some(lycoris_assets::lights::evaluate_tree(
                        &tree,
                        &segments,
                        lycoris_assets::transform::NodeMatrices {
                            base: identity,
                            world: identity,
                        },
                        lycoris_assets::transform::ScaleFlagMode::ForceInherit,
                        65536,
                    )?)
                } else {
                    None
                };
                let bound = lycoris_assets::lights::bind(&tree, &segments, 65536)?;
                let mut prepared = Vec::new();
                for light in &bound {
                    let cache = matrices
                        .as_ref()
                        .and_then(|m| m[light.node_index])
                        .map(|m| lycoris_assets::lights::BaseParameters::from_world(&m.world))
                        .transpose()?;
                    if object_position.is_some() {
                        let cache = cache.ok_or("missing evaluated light cache")?;
                        prepared.push(lycoris_assets::lights::PreparedLight::from_loaded_record(
                            &light.record,
                            cache,
                        )?);
                    }
                    bindings.push(serde_json::json!({"tree_segment":tree_segment,"node":light.node_index,"segment":light.segment_index,"target_node":light.record.target_node,
                        "target_roll_bits":light.target_roll.map(f32::to_bits),
                        "static_position":cache.map(|c| c.position),"static_direction":cache.map(|c| c.direction),
                        "name":light.name.map(|name| String::from_utf8_lossy(name).trim_end_matches('\0').to_owned())}));
                }
                if let Some(position) = &object_position {
                    let position: [f32; 3] = position.as_slice().try_into()?;
                    if !position.into_iter().all(f32::is_finite) {
                        return Err("nonfinite object position".into());
                    }
                    let rows = lycoris_assets::lights::prepare_object(
                        &prepared,
                        object_mask.ok_or("missing object mask")?,
                        position,
                        hemisphere,
                        65536,
                    )?;
                    if let Some(y) = shadow_y {
                        let shadows = lycoris_assets::lights::prepare_shadow_rows(
                            &prepared,
                            &rows,
                            y,
                            shadow_node_limit.ok_or("missing shadow node limit")?,
                            shadow_global_limit.ok_or("missing global shadow limit")?,
                            shadow_base_rate.ok_or("missing shadow base rate")?,
                        )?;
                        let mut selected = Vec::new();
                        for light in shadows.lights {
                            let (kind, vector) = match light.projection {
                                lycoris_assets::shadow::Light::Directional(v) => {
                                    ("directional", vec![v[0], v[1], v[2]])
                                }
                                lycoris_assets::shadow::Light::Omni(v) => {
                                    ("positional", v.to_vec())
                                }
                            };
                            selected.push(serde_json::json!({"node":bound[light.index].node_index,
                                "weight":light.weight,"projection_kind":kind,"projection_vector":vector}));
                        }
                        shadow_trees.push(serde_json::json!({"tree_segment":tree_segment,
                            "shared_rate":shadows.shared_rate,"selected":selected}));
                    }
                    for row in rows {
                        let light = &bound[row.index];
                        object_rows.push(serde_json::json!({"tree_segment":tree_segment,"node":light.node_index,
                            "rate":row.rate,"shadow_weight":row.shadow_weight,"casts_shadow":light.record.casts_shadow,
                            "require_above":light.record.require_above}));
                    }
                }
            }
            source.validate_revision(&revision)?;
            println!(
                "{}",
                serde_json::json!({"address":address,"evidence_class":"authored_light_structure_and_references","runtime_verified":false,"static_identity_root_force_inherit":evaluate_hierarchy,"records":records,"bindings":bindings,
                    "object_position":object_position,"object_mask":object_mask,"hemisphere":hemisphere,
                    "shadow_y":shadow_y,"shadow_node_limit":shadow_node_limit,"shadow_global_limit":shadow_global_limit,
                    "shadow_base_rate":shadow_base_rate,"shadow_trees":shadow_trees,
                    "object_preparation_profile":"loaded_state_per_tree_FSS_order_without_manager_cache_reuse","object_rows":object_rows})
            );
        }
        Command::ModelInspect {
            game_path,
            address,
            initial_camera_texa,
            evaluate_hierarchy,
        } => {
            let source = open_source(&game_path, DEFAULT_READ_LIMIT)?;
            let revision = source.revision()?;
            let data = lycoris_formats::vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize)
                .read(&address.parse()?)?;
            let texa = initial_camera_texa.then(lycoris_formats::gs::Texa::initial_camera_profile);
            let inventory =
                lycoris_formats::package::Inventory::read_with_texa(&data, 65536, texa)?;
            let segments = lycoris_formats::chain::segments(&data, 65536)?;
            let mut nodes = Vec::new();
            for segment in segments.iter().filter(|segment| segment.magic == *b"FSS\0") {
                let tree = lycoris_formats::ssf::parse(segment, 65536, 65536)?;
                let hierarchy = tree.hierarchy()?;
                let matrices = if evaluate_hierarchy {
                    let identity = [
                        [1., 0., 0., 0.],
                        [0., 1., 0., 0.],
                        [0., 0., 1., 0.],
                        [0., 0., 0., 1.],
                    ];
                    Some(lycoris_assets::transform::evaluate_tree(
                        &tree,
                        lycoris_assets::transform::NodeMatrices {
                            base: identity,
                            world: identity,
                        },
                        lycoris_assets::transform::ScaleFlagMode::ForceInherit,
                        65536,
                    )?)
                } else {
                    None
                };
                let node_worlds = matrices.as_ref().map(|values| {
                    values
                        .iter()
                        .map(|value| value.map(|matrix| matrix.world))
                        .collect::<Vec<_>>()
                });
                for (index, node) in tree.nodes.iter().enumerate() {
                    let local = node.local_transform()?;
                    let pivot = node.pivot_transform()?;
                    let target = node.referenced_segment(&segments)?;
                    let physique = if node.node_type() == 0x40 {
                        let segment = target.ok_or("physique node has no matching segment")?;
                        let header = lycoris_formats::physique::parse_header(
                            &segments[segment],
                            65536,
                            65536,
                        )?;
                        if header
                            .bone_nodes
                            .iter()
                            .any(|&index| index as usize >= tree.nodes.len())
                        {
                            return Err("physique bone references missing FSS node".into());
                        }
                        let blocks = header.influence_blocks(4 * 1024 * 1024, 16 * 1024 * 1024)?;
                        for block in &blocks {
                            block.bone_slots(header.bone_nodes.len())?;
                        }
                        let block_vertices: Vec<_> =
                            blocks.iter().map(|block| block.vertices.len()).collect();
                        let mut mesh_vertices = None;
                        let mut prepared_palette_bones = None;
                        let mut deformed_vertices = None;
                        if let Some(parent) = hierarchy.parents[index]
                            && tree.nodes[parent].node_type() == 1
                            && let Some(mesh) = tree.nodes[parent].referenced_segment(&segments)?
                            && segments[mesh].magic == *b"FPS\0"
                        {
                            if let Some(worlds) = &node_worlds {
                                let mesh_world =
                                    worlds[parent].as_ref().ok_or("missing mesh world matrix")?;
                                let palette = lycoris_assets::skin::build_palette(
                                    &header, mesh_world, worlds, 65536,
                                )?;
                                prepared_palette_bones = Some(palette.len());
                                let prepared = lycoris_formats::model::prepare(
                                    &segments[mesh],
                                    lycoris_formats::fps::POSITION_DIVISOR,
                                    lycoris_formats::fps::Record::polygon_vif_profile(),
                                    lycoris_formats::model::Limits {
                                        records: 65536,
                                        vertices: 4 * 1024 * 1024,
                                        triangles: 4 * 1024 * 1024,
                                    },
                                )?;
                                let deformed = lycoris_assets::skin::deform_meshes(
                                    &header,
                                    &palette,
                                    &prepared.meshes,
                                    4 * 1024 * 1024,
                                    16 * 1024 * 1024,
                                )?;
                                if deformed
                                    .iter()
                                    .flat_map(|mesh| &mesh.positions)
                                    .flatten()
                                    .any(|value| !value.is_finite())
                                {
                                    return Err("nonfinite deformed model positions".into());
                                }
                                deformed_vertices = Some(
                                    deformed
                                        .iter()
                                        .map(|mesh| mesh.positions.len())
                                        .sum::<usize>(),
                                );
                            }
                            let mut counts = Vec::new();
                            for record in lycoris_formats::fps::records(&segments[mesh], 65536)? {
                                let at = record.packets[0]
                                    .ok_or("missing physique mesh position packet")?;
                                counts.push(
                                    lycoris_formats::vif::unpack(segments[mesh].data, at)?
                                        .ok_or("missing position UNPACK")?
                                        .count,
                                );
                            }
                            mesh_vertices = Some(counts);
                        }
                        Some(
                            serde_json::json!({"blocks": header.block_count, "bone_nodes": header.bone_nodes, "inverse_bind_matrices": header.inverse_bind.len(), "double_buffered": header.double_buffered, "vertices": block_vertices.iter().sum::<usize>(), "influences": blocks.iter().map(|b| b.bone_references.len()).sum::<usize>(), "mesh_vertex_counts_match": mesh_vertices.as_ref().map(|counts| counts == &block_vertices), "prepared_palette_bones": prepared_palette_bones, "deformed_vertices": deformed_vertices}),
                        )
                    } else {
                        None
                    };
                    nodes.push(serde_json::json!({
                        "tree_offset": segment.offset, "index": index, "parent": hierarchy.parents[index],
                        "category": node.category(), "type": node.node_type(),
                        "shadow_flags": node.shadow_flags()?, "attributes": node.attributes()?,
                        "segment_offset": node.segment_offset()?, "segment_index": target,
                        "segment_tag": target.map(|i| segments[i].magic),
                        "suppresses_spf_attach": node.suppresses_spf_attach()?,
                        "physique": physique,
                        "world_bits": matrices.as_ref().and_then(|values| values[index]).map(|matrix| matrix.world.map(|row| row.map(f32::to_bits))),
                        "local_bits": {"rotation": local.rotation.map(f32::to_bits), "position": local.position.map(f32::to_bits), "scale": local.scale.map(f32::to_bits)},
                        "pivot_bits": {"rotation": pivot.rotation.map(f32::to_bits), "position": pivot.position.map(f32::to_bits), "scale": pivot.scale.map(f32::to_bits)},
                    }));
                }
            }
            source.validate_revision(&revision)?;
            println!(
                "{}",
                serde_json::json!({
                    "address": address,
                    "hierarchy_profile": if evaluate_hierarchy { "identity_root_constructor_force_inherit" } else { "not_evaluated" },
                    "texa_profile": if initial_camera_texa { "inspected_initial_camera" } else { "unknown" },
                    "meshes": inventory.geometry_records,
                    "nodes": nodes,
                    "decoded_texture_assets": inventory.decoded_texture_assets,
                    "unresolved_texture_assets": inventory.unresolved_texture_assets,
                    "renderer_verified": false,
                })
            );
        }
        Command::VifState {
            input,
            offset,
            length,
        } => {
            use std::io::{Read, Seek, SeekFrom};
            if length > 16 * 1024 * 1024 {
                return Err("VIF inspection exceeds 16 MiB limit".into());
            }
            let mut file = std::fs::File::open(&input)?;
            let end = offset
                .checked_add(length as u64)
                .ok_or("VIF span overflow")?;
            if end > file.metadata()?.len() {
                return Err("VIF span exceeds input length".into());
            }
            let mut data = Vec::new();
            data.try_reserve_exact(length)?;
            data.resize(length, 0);
            file.seek(SeekFrom::Start(offset))?;
            file.read_exact(&mut data)?;
            let state = lycoris_formats::vif::registers_before(&data, 0, data.len(), 65536)?;
            println!(
                "{}",
                serde_json::json!({"input":input,"offset":offset,"length":length,
                "state":state,"evidence_class":"static_vif_register_scan"})
            );
        }
        Command::ModelPackageCheck { game_path } => {
            let source = open_source(&game_path, DEFAULT_READ_LIMIT)?;
            let revision = source.revision()?;
            let build = lycoris_formats::build::identify(source.as_ref())?;
            let mut center = lycoris_formats::datacenter::DataCenter::load(
                source.as_ref(),
                DEFAULT_READ_LIMIT as usize,
            )?;
            let mut vfs =
                lycoris_formats::vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
            let mut rows = Vec::new();
            let mut failures = 0;
            for entity in lycoris_formats::datacenter::entity_ids() {
                let location =
                    lycoris_formats::datacenter::entity_lookup(entity).ok_or("invalid entity")?;
                let size = match source.size(location.disk) {
                    Ok(size) => size,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(e) => return Err(e.into()),
                };
                for region in center
                    .regions(entity, size)?
                    .into_iter()
                    .filter(|r| r.kind == 0)
                {
                    for entry in region.entries.into_iter().filter(|e| e.bytes != 0) {
                        let path = format!("{}#0.{}/1~0", location.disk.0, entry.slot);
                        let result = (|| -> Result<_, Box<dyn std::error::Error>> {
                            let data = vfs.read(&path.parse()?)?;
                            let inventory =
                                lycoris_formats::package::Inventory::read(&data, 65536)?;
                            let fps = inventory.count(b"FPS\0");
                            let tags: Vec<_> = inventory
                                .tags
                                .iter()
                                .map(|(tag, count)| serde_json::json!({"tag":tag,"count":count}))
                                .collect();
                            Ok(
                                serde_json::json!({"address":path,"decoded_bytes":inventory.bytes,"segments":inventory.segments,"fps":fps,"tags":tags,"fss_nodes":inventory.fss_nodes,"geometry_records":inventory.geometry_records,"vif_commands":inventory.vif_commands,"colour_states":inventory.colour_states.iter().map(|(state,count)| serde_json::json!({"state":state,"count":count})).collect::<Vec<_>>(),"outgoing_states":inventory.outgoing_states.iter().map(|(state,count)| serde_json::json!({"state":state,"count":count})).collect::<Vec<_>>(),"draw_states":inventory.draw_states.iter().map(|(state,count)| serde_json::json!({"state":state,"count":count})).collect::<Vec<_>>(),"texture_kinds":inventory.texture_kinds,"decoded_texture_assets":inventory.decoded_texture_assets,"unresolved_texture_assets":inventory.unresolved_texture_assets,"status":"parsed","renderer_verified":false}),
                            )
                        })();
                        match result {
                            Ok(row) => rows.push(row),
                            // No `Kods` table in the entry: `GetKodsAddress`
                            // (USA 0x304DD0) finds no package slot there.
                            Err(e)
                                if e.downcast_ref::<std::io::Error>()
                                    .is_some_and(lycoris_formats::vfs::is_absent) =>
                            {
                                rows.push(serde_json::json!({"address":path,"status":"absent"}));
                            }
                            Err(e) => {
                                failures += 1;
                                rows.push(serde_json::json!({"address":path,"status":"error","error":e.to_string()}));
                            }
                        }
                        if rows.len() % 100 == 0 {
                            eprintln!("Checked {} model packages; Ctrl+C cancels", rows.len());
                        }
                    }
                }
            }
            source.validate_revision(&revision)?;
            println!(
                "{}",
                serde_json::json!({"build":build,"failures":failures,"evidence_class":"model_package_structure_validation","attribute_profile":"debug_usa_japan_vu1_upload; stored record state carried; intervening runtime DMA unverified","packages":rows})
            );
            if failures != 0 {
                return Err("model package corpus contains failures; see JSON report".into());
            }
        }
        Command::FasCorpusCheck { game_path } => fas_corpus::run(&game_path)?,
        Command::FasSample {
            game_path,
            address,
            track,
            frame,
            report,
        } => animation_commands::sample(animation_commands::SampleArgs {
            game_path: &game_path,
            address: &address,
            track: track.as_deref(),
            frame,
            report: report.as_deref(),
        })?,
        Command::FasLengthCheck { game_path, output } => {
            animation_commands::length_check(&game_path, output.as_deref())?
        }
        Command::ModifierCorpusCheck { game_path, output } => {
            modifier_commands::corpus_check(&game_path, output.as_deref())?
        }
        Command::CatalogCheck { game_path, output } => {
            catalog_commands::check(&game_path, output.as_deref())?
        }
        Command::RmfDecode {
            input,
            output,
            game_path,
            find_magic,
            japanese_layout,
            inspect_text,
            payload_end,
            no_glyph_table,
        } => rmf_commands::decode(rmf_commands::DecodeArgs {
            input: &input,
            output: &output,
            game_path: game_path.as_ref(),
            find_magic,
            japanese_layout,
            inspect_text,
            payload_end,
            no_glyph_table,
        })?,
        Command::RmfCorpusCheck { game_path } => rmf_commands::corpus_check(&game_path)?,
        Command::FontInspect {
            game_path,
            output,
            png,
        } => font_commands::inspect(&game_path, &output, png.as_deref())?,
        Command::FontCheck { game_path } => font_commands::check(&game_path)?,
        Command::FontGlyphExport { game_path, output } => {
            glyph_commands::export(&game_path, &output)?;
        }
        Command::PafInspect {
            game_path,
            index,
            output,
        } => paf_commands::inspect(&game_path, index, &output)?,
        Command::PafCorpusCheck { game_path, report } => {
            paf_commands::corpus_check(&game_path, report.as_deref())?
        }
        Command::TextureCorpusCheck { game_path, report } => {
            texture_commands::run(&game_path, report.as_deref())?
        }
        Command::VfsInspect {
            game_path,
            address,
            chain,
            vif,
        } => {
            let source = open_source(&game_path, DEFAULT_READ_LIMIT)?;
            let revision = source.revision()?;
            let data = lycoris_formats::vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize)
                .read(&address.parse()?)?;
            let segments = if chain || vif {
                lycoris_formats::chain::segments(&data, 65536)?
            } else {
                Vec::new()
            };
            let rows: Vec<_> = segments.iter().map(|s| serde_json::json!({"magic":s.magic,"offset":s.offset,"payload_bytes":s.payload().len(),"previous_size":s.previous_size,"next_delta":s.next_delta})).collect();
            let mut packets = Vec::new();
            if vif {
                for segment in segments.iter().filter(|s| &s.magic == b"FPS\0") {
                    for record in lycoris_formats::fps::records(segment, 65536)? {
                        for (slot, address) in record.packets.iter().enumerate() {
                            if let Some(address) = address
                                && let Some(packet) =
                                    lycoris_formats::vif::unpack(segment.data, *address)?
                            {
                                let state = lycoris_formats::vif::registers_before(
                                    segment.data,
                                    record.offset,
                                    *address,
                                    65536,
                                );
                                let prefix =
                                    segment.data.get(record.offset..*address).unwrap_or(&[]);
                                packets.push(serde_json::json!({"segment":segment.offset,"record":record.offset,"slot":slot,"address":address,"command":packet.command,"immediate":packet.immediate,"count":packet.count,"state":state.as_ref().ok(),"scan_error":state.as_ref().err().map(|e|e.to_string()),"prefix_words":prefix.as_chunks::<4>().0.iter().take(64).map(|b|u32::from_le_bytes(*b)).collect::<Vec<_>>()}));
                            }
                        }
                    }
                }
            }
            source.validate_revision(&revision)?;
            println!(
                "{}",
                serde_json::json!({"address":address,"bytes":data.len(),"sha256":lycoris_core::sha256::Sha256::digest_hex(&data),"segments":rows,"vif":packets})
            );
        }
        Command::MapRecordCheck { game_path } => map_record_check(&game_path)?,
        Command::ScheduleCheck { game_path } => schedule_check(&game_path)?,
        Command::DatacenterCheck { game_path } => {
            let source = open_source(&game_path, DEFAULT_READ_LIMIT)?;
            let revision = source.revision()?;
            let build = lycoris_formats::build::identify(source.as_ref())?;
            let mut center = lycoris_formats::datacenter::DataCenter::load(
                source.as_ref(),
                DEFAULT_READ_LIMIT as usize,
            )?;
            let mut rows = Vec::new();
            let mut failures = 0;
            for entity in lycoris_formats::datacenter::entity_ids() {
                let location = lycoris_formats::datacenter::entity_lookup(entity)
                    .ok_or("invalid enumerated entity")?;
                let size = match source.size(location.disk) {
                    Ok(size) => size,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        rows.push(serde_json::json!({"entity":entity,"disk":location.disk.0,"status":"missing_disk"}));
                        continue;
                    }
                    Err(e) => return Err(e.into()),
                };
                match center.regions(entity, size) {
                    Ok(regions) => rows.push(serde_json::json!({"entity":entity,"disk":location.disk.0,"status":"parsed","file_bytes":size,"regions":regions})),
                    Err(e) => {
                        failures += 1;
                        rows.push(serde_json::json!({"entity":entity,"disk":location.disk.0,"status":"error","error":e.to_string()}));
                    }
                }
                if rows.len() % 100 == 0 {
                    eprintln!("Checked {} entity IDs; Ctrl+C cancels", rows.len());
                }
            }
            source.validate_revision(&revision)?;
            println!(
                "{}",
                serde_json::json!({"build":build,"failures":failures,"evidence_class":"corpus_structure_validation","entities":rows})
            );
            if failures != 0 {
                return Err("datacenter corpus contains failures; see JSON report".into());
            }
        }
        Command::EntityList { game_path, entity } => {
            let source = open_source(&game_path, DEFAULT_READ_LIMIT)?;
            let revision = source.revision()?;
            let location = lycoris_formats::datacenter::entity_lookup(entity)
                .ok_or("entity outside engine ranges")?;
            let mut center = lycoris_formats::datacenter::DataCenter::load(
                source.as_ref(),
                DEFAULT_READ_LIMIT as usize,
            )?;
            let regions = center.regions(entity, source.size(location.disk)?)?;
            source.validate_revision(&revision)?;
            println!(
                "{}",
                serde_json::json!({"entity": entity, "location": location, "regions": regions})
            );
        }
        Command::KodsSpanProbe { game_path, disks } => {
            kods_commands::span_probe(&game_path, &disks)?;
        }
        Command::SourceBuild { game_path } => {
            let source = open_source(&game_path, DEFAULT_READ_LIMIT)?;
            let revision = source.revision()?;
            let identity = lycoris_formats::build::identify(source.as_ref())?;
            source.validate_revision(&revision)?;
            println!("{}", serde_json::to_string(&identity)?);
        }
        Command::SlzCompare {
            game_path,
            index,
            reference_path,
        } => {
            let source = open_source(&game_path, DEFAULT_READ_LIMIT)?;
            let revision = source.revision()?;
            let reference_revision =
                lycoris_formats::revision::FileRevision::capture(&reference_path)?;
            let index = lycoris_core::DiskIndex(index);
            let encoded = source.read_range(index, 0, source.size(index)?)?;
            let blocks =
                lycoris_formats::slz::decode_chain(&encoded, DEFAULT_READ_LIMIT as usize, 1024)?;
            let [decoded] = blocks.as_slice() else {
                return Err("SLZ comparison requires exactly one decoded block".into());
            };
            let mut file = std::fs::File::open(&reference_path)?;
            if file.metadata()?.len() != decoded.len() as u64 {
                return Err("decoded SLZ length differs from reference".into());
            }
            let mut reference = Vec::new();
            reference.try_reserve_exact(decoded.len())?;
            reference.resize(decoded.len(), 0);
            std::io::Read::read_exact(&mut file, &mut reference)?;
            let mut extra = [0u8];
            if std::io::Read::read(&mut file, &mut extra)? != 0 {
                return Err("reference size changed while reading".into());
            }
            if decoded != &reference {
                return Err("decoded SLZ bytes differ from reference".into());
            }
            source.validate_revision(&revision)?;
            reference_revision.validate()?;
            println!(
                "{}",
                serde_json::json!({"equal":true,"index":index.0,"decoded_bytes":decoded.len(),"evidence_class":"overlay_byte_equivalence"})
            );
        }
        Command::Status => println!(
            "{}",
            serde_json::json!({"project":"Lycoris Tales", "version":env!("CARGO_PKG_VERSION"), "complete":false, "playback_available":true})
        ),
        Command::SourceList { game_path } => {
            let source = open_source(&game_path, DEFAULT_READ_LIMIT)?;
            let revision = source.revision()?;
            let mut rows = Vec::new();
            for index in source.indices() {
                rows.push(serde_json::json!({"index":index.0,"bytes":source.size(index)?}));
            }
            source.validate_revision(&revision)?;
            println!("{}", serde_json::to_string(&rows)?);
        }
        Command::SourceCompare {
            game_path,
            reference_path,
        } => {
            let actual = open_source(&game_path, DEFAULT_READ_LIMIT)?;
            let expected = open_source(&reference_path, DEFAULT_READ_LIMIT)?;
            let actual_revision = actual.revision()?;
            let expected_revision = expected.revision()?;
            let mut last_report = std::time::Instant::now();
            let mut last_files = 0;
            let result = lycoris_formats::compare::compare_sources(
                actual.as_ref(),
                expected.as_ref(),
                |state| {
                    if state.files_complete == state.files_total
                        || state.files_complete >= last_files + 100
                        || last_report.elapsed().as_secs() >= 2
                    {
                        eprintln!(
                            "Compared {}/{} files, {} bytes; Ctrl+C cancels",
                            state.files_complete, state.files_total, state.bytes_complete
                        );
                        last_files = state.files_complete;
                        last_report = std::time::Instant::now();
                    }
                    true
                },
            )?;
            actual.validate_revision(&actual_revision)?;
            expected.validate_revision(&expected_revision)?;
            println!(
                "{}",
                serde_json::json!({"equal":true,"files":result.files_complete,"bytes":result.bytes_complete,"evidence_class":"source_equivalence"})
            );
        }
        Command::AdpcmDecode {
            input,
            output,
            rate,
            game_path,
            mode,
            sample,
            stored_tail,
        } => adpcm_commands::decode(input, output, rate, mode, game_path, sample, stored_tail)?,
        Command::AdpcmCorpusCheck {
            game_path,
            report,
            skip_maps,
        } => adpcm_commands::corpus_check(game_path, report, skip_maps)?,
        Command::SeqwInspect {
            game_path,
            path,
            output,
        } => seqw_commands::inspect(game_path, path, output)?,
        Command::SeqwCorpusCheck {
            game_path,
            report,
            skip_maps,
        } => seqw_commands::corpus_check(game_path, report, skip_maps)?,
        Command::SeRender {
            game_path,
            bank,
            id,
            output,
            packed,
            ticks,
            p6,
            p7,
            p8,
            report,
        } => se_commands::render(
            game_path, bank, id, output, packed, ticks, p6, p7, p8, report,
        )?,
        Command::SeTraceRender {
            game_path,
            trace,
            ticks,
            output,
            report,
        } => se_commands::trace_render(game_path, trace, ticks, output, report)?,
        Command::AudioTraceRender {
            game_path,
            trace,
            ticks,
            voice,
            output,
            report,
            device,
            device_timeout_seconds,
        } => se_commands::trace_render_audio(
            game_path,
            trace,
            ticks,
            voice,
            output,
            report,
            device,
            device_timeout_seconds,
        )?,
        Command::AudioDeviceProbe {
            rate,
            seconds,
            simulate_loss_at,
            report,
        } => se_commands::device_probe(rate, seconds, simulate_loss_at, report)?,
        Command::AudioServiceRun {
            game_path,
            trace,
            ticks,
            rate,
            seek_at,
            seek_to,
            wav,
            voice_source_2,
            wav_2,
            report,
        } => se_commands::service_run(
            game_path,
            trace,
            ticks,
            rate,
            seek_at,
            seek_to,
            wav,
            voice_source_2,
            wav_2,
            report,
        )?,
        Command::CaptureCompare {
            expected,
            actual,
            report,
            heatmap,
            mask,
            scale,
        } => capture_commands::compare(
            &expected,
            &actual,
            &report,
            heatmap.as_deref(),
            mask.as_deref(),
            &scale,
        )?,
        Command::CaptureGate { report } => capture_commands::enforce(&report)?,
        Command::ConsoleCompareSummary { directory, out } => {
            capture_commands::console_summary(&directory, &out)?;
        }
        Command::CaptureLandmarks(args) => correspondence_commands::export_landmarks(&args)?,
        Command::CaptureDisplacement(args) => correspondence_commands::displacement(&args)?,
        Command::RenderBaselineCheck {
            game_path,
            baseline,
            output,
            animate,
        } => scene_commands::baseline_check(&game_path, &baseline, output.as_deref(), animate)?,
        Command::MapSceneCheck {
            game_path,
            day_frame,
            output,
        } => map_scene_commands::map_scene_check(&game_path, day_frame, output.as_deref())?,
        Command::SavestateFrame {
            extracted,
            output,
            report,
        } => savestate_commands::frame(&extracted, &output, &report)?,
        Command::SavestateFrames {
            references,
            extracted,
            out,
            full_frame,
        } => savestate_commands::frames(&references, &extracted, &out, full_frame)?,
        Command::SavestateCamera {
            extracted,
            build,
            report,
        } => savestate_commands::camera(&extracted, &build, &report)?,
        Command::SavestateWorld {
            extracted,
            build,
            report,
            camera,
            frame_size,
        } => savestate_commands::world(
            &extracted,
            &build,
            &report,
            camera.as_deref(),
            parse_frame_size(frame_size.as_deref())?,
        )?,
    }
    Ok(())
}
/// `WIDTHxHEIGHT`, refused rather than guessed when it is anything else.
fn parse_frame_size(text: Option<&str>) -> Result<Option<(u32, u32)>, Box<dyn std::error::Error>> {
    let Some(text) = text else {
        return Ok(None);
    };
    let (width, height) = text
        .split_once(['x', 'X'])
        .ok_or_else(|| format!("--frame-size {text} is not WIDTHxHEIGHT"))?;
    Ok(Some((width.trim().parse()?, height.trim().parse()?)))
}

fn map_record_check(game_path: &std::path::Path) -> Result<(), Box<dyn std::error::Error>> {
    use lycoris_formats::{chain, dnal, rta};
    let source = open_source(game_path, DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let build = lycoris_formats::build::identify(source.as_ref())?;
    let limit = DEFAULT_READ_LIMIT as usize;
    let (mut archives, mut failures) = (0usize, 0usize);
    let (mut grids, mut samples, mut derived_shape) = (0usize, 0usize, 0usize);
    let (mut trees, mut nodes, mut names, mut volumes) = (0usize, 0usize, 0usize, 0usize);
    let mut distinct_names = std::collections::BTreeSet::new();
    let mut rows = Vec::new();
    for map in 0..1000u32 {
        let Some(file) = lycoris_formats::datacenter::map_file(source.as_ref(), map)? else {
            continue;
        };
        archives += 1;
        let archive =
            lycoris_assets::map_archive::PreparedMapArchive::load(source.as_ref(), map, limit)
                .and_then(|archive| {
                    archive.ok_or_else(|| {
                        std::io::Error::other("map archive vanished after enumeration")
                    })
                });
        let archive = match archive {
            Ok(archive) => archive,
            Err(error) => {
                failures += 1;
                rows.push(serde_json::json!({"map":map,"disk":file.disk.0,"slot":null,
                    "status":"error","stage":"archive","error":error.to_string()}));
                continue;
            }
        };
        let mut row = serde_json::Map::new();
        row.insert("map".into(), map.into());
        row.insert("disk".into(), file.disk.0.into());
        row.insert("bytes".into(), file.bytes.into());
        // Only the scene and collision slots are decoded. The other seven are
        // other families' evidence and would cost the whole archive.
        for slot in [3usize, 8] {
            let decoded = (|| -> std::io::Result<serde_json::Value> {
                let Some(bytes) = archive.decode_attachment(slot, limit)? else {
                    return Ok(serde_json::Value::Null);
                };
                let bytes = bytes.as_slice();
                if slot == 8 {
                    let tree = rta::from_collision_chain(bytes, 1024, 65536, 65536)?;
                    for index in 0..tree.nodes.len() {
                        tree.children(index)?;
                        distinct_names.insert(tree.name_of(index)?.text().to_vec());
                    }
                    trees += 1;
                    nodes += tree.nodes.len();
                    names += tree.names.len();
                    volumes += tree.volumes.len();
                    return Ok(serde_json::json!({"decoded_bytes":bytes.len(),
                        "version":tree.version,"flags":tree.flags,
                        "nodes":tree.nodes.len(),"names":tree.names.len(),
                        "volumes":tree.volumes.len(),"trailing_bytes":tree.trailing.len()}));
                }
                let segments = chain::segments(bytes, 65536)?;
                let mut found = Vec::new();
                for segment in segments.iter().filter(|s| s.magic == dnal::MAGIC) {
                    let grid = dnal::from_segment(segment, 4_000_000)?;
                    // Census invariant, not an engine rule: the sample columns
                    // sit on cell corners, one past the last whole cell.
                    let derived = |low: i32, high: i32, cell: i32| -> Option<i64> {
                        (cell > 0 && high >= low).then(|| {
                            let (span, cell) = (i64::from(high) - i64::from(low), i64::from(cell));
                            (span + cell - 1) / cell + 1
                        })
                    };
                    let shape = derived(grid.min_x, grid.max_x, grid.cell_x)
                        == Some(i64::from(grid.stride))
                        && derived(grid.min_z, grid.max_z, grid.cell_z)
                            == Some(i64::from(grid.rows));
                    grids += 1;
                    samples += grid.sample_count();
                    derived_shape += usize::from(shape);
                    found.push(serde_json::json!({"offset":segment.offset,
                        "cell":[grid.cell_x,grid.cell_z],"stride":grid.stride,"rows":grid.rows,
                        "min":[grid.min_x,grid.min_z],"max":[grid.max_x,grid.max_z],
                        "samples":grid.sample_count(),"trailing_bytes":grid.trailing.len(),
                        "shape_follows_extents":shape}));
                }
                Ok(serde_json::json!({"decoded_bytes":bytes.len(),
                    "segments":segments.len(),"grids":found}))
            })();
            match decoded {
                Ok(value) => {
                    row.insert(format!("slot{slot}"), value);
                }
                Err(error) => {
                    failures += 1;
                    row.insert(
                        format!("slot{slot}"),
                        serde_json::json!({"status":"error","error":error.to_string()}),
                    );
                }
            }
        }
        row.insert("status".into(), "parsed".into());
        rows.push(serde_json::Value::Object(row));
        if archives % 100 == 0 {
            eprintln!("Checked {archives} map archives; Ctrl+C cancels");
        }
    }
    source.validate_revision(&revision)?;
    println!(
        "{}",
        serde_json::json!({"build":build,"evidence_class":"corpus_structure_validation",
            "profile":"slot3/slot8 block0 only; no scene attachment or collision query",
            "failures":failures,
            "totals":{"archives":archives,"dnal_grids":grids,"dnal_samples":samples,
                "dnal_shape_follows_extents":derived_shape,"rta_trees":trees,"rta_nodes":nodes,
                "rta_name_records":names,"rta_distinct_names":distinct_names.len(),
                "rta_volumes":volumes},
            "maps":rows})
    );
    if failures != 0 {
        return Err("map record corpus contains failures; see JSON report".into());
    }
    Ok(())
}

/// Decode the person schedule corpus of one source and report its totals.
fn schedule_check(game_path: &std::path::Path) -> Result<(), Box<dyn std::error::Error>> {
    use lycoris_formats::schedule;
    let source = open_source(game_path, DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let build = lycoris_formats::build::identify(source.as_ref())?;
    let data = schedule::ScheduleData::load(source.as_ref(), DEFAULT_READ_LIMIT as usize)?;
    let selects = data.select_scripts()?;
    let (mut with_lists, mut numbers, mut payloads, mut aliases) = (0usize, 0usize, 0usize, 0);
    let (mut markers, mut schedule_markers, mut failures) = (0usize, 0usize, 0usize);
    let mut alias_persons = std::collections::BTreeSet::new();
    let mut rows = Vec::new();
    for entry in data.entries() {
        let block = match data.person_block(entry.person) {
            Ok(block) => block,
            Err(error) => {
                failures += 1;
                rows.push(
                    serde_json::json!({"person":entry.person,"offset":entry.offset,
                    "bytes":entry.bytes,"status":"error","error":error.to_string()}),
                );
                continue;
            }
        };
        let Some(block) = block else {
            rows.push(
                serde_json::json!({"person":entry.person,"offset":entry.offset,
                "bytes":entry.bytes,"status":"empty"}),
            );
            continue;
        };
        if block.numbers.is_empty() {
            rows.push(
                serde_json::json!({"person":entry.person,"offset":entry.offset,
                "bytes":entry.bytes,"status":"no_lists"}),
            );
            continue;
        }
        with_lists += 1;
        numbers += block.numbers.len();
        payloads += block.payloads().len();
        aliases += block.aliases().count();
        if block.aliases().count() != 0 {
            alias_persons.insert(entry.person);
        }
        let mut per_list = Vec::new();
        for list in block.payloads() {
            match schedule::markers(list, 1 << 16) {
                Ok(found) => {
                    markers += found.len();
                    let steps = found
                        .iter()
                        .filter(|marker| marker.mode == schedule::SCHEDULE_MARKER_MODE)
                        .count();
                    schedule_markers += steps;
                    per_list.push(serde_json::json!({"bytes":list.len(),
                        "markers":found.len(),"time_markers":steps}));
                }
                Err(error) => {
                    failures += 1;
                    per_list
                        .push(serde_json::json!({"bytes":list.len(),"error":error.to_string()}));
                }
            }
        }
        rows.push(
            serde_json::json!({"person":entry.person,"offset":entry.offset,
            "bytes":entry.bytes,"status":"parsed","numbers":block.numbers,
            "payloads":block.payloads().len(),"lists":per_list}),
        );
    }
    source.validate_revision(&revision)?;
    println!(
        "{}",
        serde_json::json!({"build":build,"evidence_class":"corpus_structure_validation",
            "profile":"disc data only; no savestate, person state or action-data lookup",
            "failures":failures,
            "totals":{"select_scripts":selects.len(),
                "select_aliases":selects.iter().filter(|s| s.number != s.canonical).count(),
                "index_entries":data.entries().len(),"blocks":data.blocks().count(),
                "blocks_with_lists":with_lists,"list_numbers":numbers,
                "list_payloads":payloads,"aliased_numbers":aliases,
                "alias_persons":alias_persons.len(),"f0_markers":markers,
                "time_markers":schedule_markers},
            "alias_person_ids":alias_persons,"persons":rows})
    );
    if failures != 0 {
        return Err("schedule corpus contains failures; see JSON report".into());
    }
    Ok(())
}

const CLI_STACK_BYTES: usize = 16 * 1024 * 1024;

fn main() -> ExitCode {
    match std::thread::Builder::new()
        .name("lycoris-cli".to_owned())
        .stack_size(CLI_STACK_BYTES)
        .spawn(cli_main)
    {
        Ok(handle) => handle.join().unwrap_or(ExitCode::FAILURE),
        Err(error) => {
            eprintln!("cli_thread_unavailable: {error}");
            ExitCode::FAILURE
        }
    }
}

fn cli_main() -> ExitCode {
    match run(Args::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let diagnostic = DiagnosticEvent {
                severity: Severity::Error,
                code: "command_failed".into(),
                message: error.to_string(),
                build: GameBuild::Unknown,
                source: None,
                event: None,
                script: None,
                opcode: None,
                tick: None,
            };
            match serde_json::to_string(&diagnostic) {
                Ok(json) => eprintln!("{json}"),
                Err(_) => eprintln!("command_failed: {error}"),
            }
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/main/tests.rs"]
mod tests;
