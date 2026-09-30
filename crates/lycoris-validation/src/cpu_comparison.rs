use serde::{Deserialize, Serialize};
use std::{io, path::Path};

/// Identifies the verdict shape for consumers; bump on any incompatible change.
pub const COMPARISON_SCHEMA: &str = "lycoris.cpu-comparison.v1";

/// Minimum improvement factor required by the comparison gate.
pub const EXIT_RATIO: f64 = 2.0;

/// The only event the frozen baseline covers.
pub const BASELINE_EVENT: &str = "757/2";

/// The baseline's measured window, inclusive: 2112 authoritative Runs.
pub const BASELINE_WINDOW: (i64, i64) = (40, 2151);

/// A mean and a p95 of the same distribution, in milliseconds.
///
/// Both, always: rule 2. `None` means the statistic was not measured, which is
/// carried through every ratio rather than defaulted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Statistic {
    pub mean_ms: Option<f64>,
    pub p95_ms: Option<f64>,
}

impl Statistic {
    pub fn new(mean_ms: Option<f64>, p95_ms: Option<f64>) -> Self {
        Self { mean_ms, p95_ms }
    }

    pub fn measured(&self) -> bool {
        self.mean_ms.is_some() || self.p95_ms.is_some()
    }
}

/// `legacy / rust`, the factor by which the Rust figure is smaller.
///
/// `None` when either side is missing, non-finite or non-positive: a zero
/// denominator would print as an infinite improvement, and an unmeasured stage
/// never passes (rule 5).
pub fn ratio(legacy: Option<f64>, rust: Option<f64>) -> Option<f64> {
    let (legacy, rust) = (legacy?, rust?);
    if !legacy.is_finite() || !rust.is_finite() || rust <= 0.0 || legacy < 0.0 {
        return None;
    }
    Some(legacy / rust)
}

// ---------------------------------------------------------------------------
// The frozen legacy side
// ---------------------------------------------------------------------------

/// Reference measurements loaded from a baseline JSON file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LegacyBaseline {
    pub schema: String,
    /// The log the live per-Run figures come from.
    pub source: String,
    pub producer: String,
    pub event: String,
    pub first_tick: i64,
    pub last_tick: i64,
    pub runs: u64,
    /// `control + world + cast`, per Run.
    pub update: Statistic,
    /// `capture`, per Run.
    pub publication: Statistic,
    /// The two halves together, as the log recorded them.
    pub wall_total: Statistic,
    /// Reported beside the claim, never inside it (§4).
    pub picture_preparation: Statistic,
    pub upload_and_submission: Statistic,

    pub simulation_thread_cpu: Statistic,
    pub machine: String,
    pub caveats: Vec<String>,
}

fn field<'a>(value: &'a serde_json::Value, path: &[&str]) -> io::Result<&'a serde_json::Value> {
    let mut cursor = value;
    for key in path {
        cursor = cursor.get(key).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("the legacy baseline has no `{}`", path.join(".")),
            )
        })?;
    }
    Ok(cursor)
}

fn statistic(value: &serde_json::Value, path: &[&str]) -> io::Result<Statistic> {
    let node = field(value, path)?;
    Ok(Statistic::new(
        node.get("mean_ms").and_then(serde_json::Value::as_f64),
        node.get("p95_ms").and_then(serde_json::Value::as_f64),
    ))
}

impl LegacyBaseline {
    /// Read a baseline JSON file without executing its producer.
    pub fn load(path: &Path) -> io::Result<Self> {
        let bytes = std::fs::read(path).map_err(|error| {
            io::Error::new(error.kind(), format!("{}: {error}", path.display()))
        })?;
        let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(|error| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{}: not valid JSON: {error}", path.display()),
            )
        })?;
        Self::from_json(&value)
    }

    pub fn from_json(value: &serde_json::Value) -> io::Result<Self> {
        let live = field(value, &["live_per_run_baseline"])?;
        let range = field(live, &["measured_tick_range"])?
            .as_array()
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "the baseline's measured_tick_range is not a pair",
                )
            })?;
        let tick = |index: usize| -> io::Result<i64> {
            range
                .get(index)
                .and_then(serde_json::Value::as_i64)
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        "the baseline's measured_tick_range is not a pair of integers",
                    )
                })
        };
        Ok(Self {
            schema: field(value, &["schema"])?
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            source: field(live, &["source"])?
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            producer: field(live, &["producer"])?
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            // The profile identifies the event measured by the baseline.
            event: field(value, &["profile", "event"])?
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            first_tick: tick(0)?,
            last_tick: tick(1)?,
            runs: field(live, &["runs"])?.as_u64().unwrap_or_default(),
            update: statistic(live, &["update_control_and_world"])?,
            publication: statistic(live, &["publication_capture"])?,
            wall_total: statistic(live, &["wall_total"])?,
            picture_preparation: statistic(
                live,
                &["picture_preparation_reported_separately", "total"],
            )?,
            upload_and_submission: statistic(
                live,
                &["upload_and_submission_reported_separately", "total"],
            )?,
            simulation_thread_cpu: statistic(live, &["simulation_thread_cpu"])?,
            machine: [
                value.get("machine"),
                value.pointer("/profile/machine"),
                value.pointer("/profile/context"),
            ]
            .into_iter()
            .flatten()
            .find(|metadata| !metadata.is_null())
            .map(|metadata| {
                metadata
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| metadata.to_string())
            })
            .unwrap_or_else(|| "unspecified".to_owned()),
            caveats: field(live, &["caveats"])?
                .as_array()
                .map(|caveats| {
                    caveats
                        .iter()
                        .filter_map(|caveat| caveat.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default(),
        })
    }
}

// ---------------------------------------------------------------------------
// The Rust side
// ---------------------------------------------------------------------------

/// One measured Rust window, as the playback report writes it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RustMeasurement {
    pub event: String,
    pub backend: String,
    /// The named window inside the run report: `full_run` or `legacy_window`.
    pub window_name: String,
    pub first_tick: i64,
    pub last_tick: i64,
    pub runs: u64,
    pub script_world: Statistic,
    pub animation_dynamics: Statistic,
    pub publication: Statistic,
    /// `script_world + animation_dynamics` per Run, summed **before** the
    /// percentile — the legacy `update` half's boundary (rule 3).
    pub update_half: Statistic,
    /// The whole Run, including the epilogue that belongs to no plan stage.
    pub run_total: Statistic,
    /// Reported separately (§4). Optional: a headless run prepares pictures,
    /// a run that presented none does not.
    pub picture_preparation: Option<Statistic>,
    pub upload_submit: Option<Statistic>,
    pub cpu_proxy: String,
    pub calibrated: bool,
    /// Free text naming the machine the Rust figures were taken on.
    pub machine: String,
}

impl RustMeasurement {
    /// Read one named window out of a `lycoris.playback-run.v1` report.
    ///
    /// The per-stage rows come from `run_stages.<window>`; the two picture
    /// stages come from the report's own `stages` block, and only when that row
    /// is marked `exclusive` — a row carrying a `measurement_note` is not an
    /// exclusive measurement and must not become a term anywhere.
    pub fn from_report_json(
        report: &serde_json::Value,
        window_name: &str,
        machine: &str,
    ) -> io::Result<Self> {
        let window = field(report, &["run_stages", window_name])?;
        let stage = |name: &str| -> io::Result<Statistic> {
            let node = field(window, &["stages", name])?;
            Ok(Statistic::new(
                node.get("mean_ms").and_then(serde_json::Value::as_f64),
                node.get("p95_ms").and_then(serde_json::Value::as_f64),
            ))
        };
        let exclusive_picture_stage = |name: &str| -> Option<Statistic> {
            let node = report.get("stages")?.get(name)?;
            if node.get("exclusive").and_then(serde_json::Value::as_bool) != Some(true) {
                return None;
            }
            let statistic = Statistic::new(
                node.get("mean_ms").and_then(serde_json::Value::as_f64),
                node.get("p95_ms").and_then(serde_json::Value::as_f64),
            );
            statistic.measured().then_some(statistic)
        };
        Ok(Self {
            event: field(report, &["event"])?
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            backend: report
                .get("backend")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("unknown")
                .to_owned(),
            window_name: window_name.to_owned(),
            first_tick: field(window, &["first_tick"])?.as_i64().unwrap_or_default(),
            last_tick: field(window, &["last_tick"])?.as_i64().unwrap_or_default(),
            runs: field(window, &["runs"])?.as_u64().unwrap_or_default(),
            script_world: stage("script_world")?,
            animation_dynamics: stage("animation_dynamics")?,
            publication: stage("publication")?,
            update_half: stage("update_half")?,
            run_total: stage("run_total")?,
            picture_preparation: exclusive_picture_stage("picture_preparation"),
            upload_submit: exclusive_picture_stage("upload_submit"),
            cpu_proxy: field(window, &["cpu_proxy"])?
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            calibrated: field(window, &["calibrated"])?
                .as_bool()
                .unwrap_or_default(),
            machine: machine.to_owned(),
        })
    }
}

// ---------------------------------------------------------------------------
// Refusals
// ---------------------------------------------------------------------------

/// Why a comparison was not made at all.
///
/// Comparisons require matching measurement windows; a shorter run cannot
/// establish an improvement over the reference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComparisonRefusal {
    /// The measured event is not the baseline's.
    EventMismatch { legacy: String, rust: String },
    /// The measured tick window is not the baseline's.
    WindowMismatch {
        legacy: (i64, i64),
        rust: (i64, i64),
    },
    /// The window selected no Run. An empty window is not a report of zeros.
    NoRuns { window: String },
}

impl ComparisonRefusal {
    pub fn code(&self) -> &'static str {
        match self {
            Self::EventMismatch { .. } => "event_mismatch",
            Self::WindowMismatch { .. } => "window_mismatch",
            Self::NoRuns { .. } => "no_runs",
        }
    }
}

impl std::fmt::Display for ComparisonRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EventMismatch { legacy, rust } => write!(
                f,
                "the frozen baseline measured event {legacy} and this run measured {rust}; \
                 legacy-cpu-baseline.md section 3 rule 1 requires the same event"
            ),
            Self::WindowMismatch { legacy, rust } => write!(
                f,
                "the frozen baseline measured ticks {}..{} and this window is {}..{}; \
                 legacy-cpu-baseline.md section 3 rule 1 requires the same window, and a shorter \
                 run is not a comparison",
                legacy.0, legacy.1, rust.0, rust.1
            ),
            Self::NoRuns { window } => write!(
                f,
                "window `{window}` selected no Run, so there is nothing to compare; an empty \
                 window is not a report of zeros"
            ),
        }
    }
}

impl std::error::Error for ComparisonRefusal {}

/// A refusal, saved as an artifact of its own.
///
/// A refused comparison is a *result*: it records that a measured window could
/// not be compared and why, so the absence of a verdict is evidence rather than
/// a gap. It is deliberately not shaped like a [`ComparisonVerdict`] and
/// carries no ratio at all, so nothing in it can be mistaken for one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RefusalRecord {
    pub schema: String,
    pub refused: bool,
    pub code: String,
    pub statement: String,
    pub window_name: String,
    pub rust_event: String,
    pub rust_window: [i64; 2],
    pub rust_runs: u64,
    pub legacy_event: String,
    pub legacy_window: [i64; 2],
    pub legacy_runs: u64,
    /// The measured figures are still recorded — they are honest numbers over
    /// an honest window — with the statement above saying why no ratio exists.
    pub rust_script_world: Statistic,
    pub rust_animation_dynamics: Statistic,
    pub rust_publication: Statistic,
    pub rust_update_half: Statistic,
    pub rust_run_total: Statistic,
    pub rust_picture_preparation: Option<Statistic>,
    pub cpu_proxy: String,
    pub calibrated: bool,
    pub rust_machine: String,
    pub rust_backend: String,
    pub rules: Vec<String>,
}

impl RefusalRecord {
    pub fn new(
        refusal: &ComparisonRefusal,
        baseline: &LegacyBaseline,
        measurement: &RustMeasurement,
    ) -> Self {
        Self {
            schema: COMPARISON_SCHEMA.to_owned(),
            refused: true,
            code: refusal.code().to_owned(),
            statement: refusal.to_string(),
            window_name: measurement.window_name.clone(),
            rust_event: measurement.event.clone(),
            rust_window: [measurement.first_tick, measurement.last_tick],
            rust_runs: measurement.runs,
            legacy_event: baseline.event.clone(),
            legacy_window: [baseline.first_tick, baseline.last_tick],
            legacy_runs: baseline.runs,
            rust_script_world: measurement.script_world,
            rust_animation_dynamics: measurement.animation_dynamics,
            rust_publication: measurement.publication,
            rust_update_half: measurement.update_half,
            rust_run_total: measurement.run_total,
            rust_picture_preparation: measurement.picture_preparation,
            cpu_proxy: measurement.cpu_proxy.clone(),
            calibrated: measurement.calibrated,
            rust_machine: measurement.machine.clone(),
            rust_backend: measurement.backend.clone(),
            rules: COMPARISON_RULES
                .iter()
                .map(|rule| (*rule).to_owned())
                .collect(),
        }
    }

    /// Write the refusal beside the verdicts. Never overwrites.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_vec_pretty(self).map_err(io::Error::other)?;
        let file = std::fs::File::create_new(path).map_err(|error| {
            io::Error::new(error.kind(), format!("{}: {error}", path.display()))
        })?;
        let mut writer = io::BufWriter::new(file);
        io::Write::write_all(&mut writer, &json)?;
        io::Write::write_all(
            &mut writer,
            b"
",
        )?;
        io::Write::flush(&mut writer)
    }
}

// ---------------------------------------------------------------------------
// The verdict
// ---------------------------------------------------------------------------

/// One matched half, both statistics on both sides, and the two ratios.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HalfRatio {
    pub half: String,
    pub legacy_stage: String,
    pub rust_stage: String,
    pub legacy: Statistic,
    pub rust: Statistic,
    /// `legacy_mean / rust_mean`.
    pub mean_ratio: Option<f64>,
    /// `legacy_p95 / rust_p95`.
    pub p95_ratio: Option<f64>,
    /// Whether both ratios reach [`EXIT_RATIO`]. `None` where either is
    /// unmeasured — an unmeasured half never passes.
    pub meets_exit: Option<bool>,
    pub statement: String,
}

fn describe(value: Option<f64>) -> String {
    value.map_or_else(|| "unmeasured".to_owned(), |value| format!("{value:.3}"))
}

fn describe_ratio(value: Option<f64>) -> String {
    value.map_or_else(|| "unmeasured".to_owned(), |value| format!("{value:.2}x"))
}

impl HalfRatio {
    fn build(
        half: &str,
        legacy_stage: &str,
        rust_stage: &str,
        legacy: Statistic,
        rust: Statistic,
    ) -> Self {
        let mean_ratio = ratio(legacy.mean_ms, rust.mean_ms);
        let p95_ratio = ratio(legacy.p95_ms, rust.p95_ms);
        let meets_exit = match (mean_ratio, p95_ratio) {
            (Some(mean), Some(p95)) => Some(mean >= EXIT_RATIO && p95 >= EXIT_RATIO),
            _ => None,
        };
        let statement = format!(
            "{half}: legacy {legacy_stage} mean {} / p95 {} ms against Rust {rust_stage} mean {} \
             / p95 {} ms — mean {}, p95 {} (target {EXIT_RATIO:.0}x)",
            describe(legacy.mean_ms),
            describe(legacy.p95_ms),
            describe(rust.mean_ms),
            describe(rust.p95_ms),
            describe_ratio(mean_ratio),
            describe_ratio(p95_ratio),
        );
        Self {
            half: half.to_owned(),
            legacy_stage: legacy_stage.to_owned(),
            rust_stage: rust_stage.to_owned(),
            legacy,
            rust,
            mean_ratio,
            p95_ratio,
            meets_exit,
            statement,
        }
    }
}

/// The complete comparison.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ComparisonVerdict {
    pub schema: String,
    pub event: String,
    pub window: [i64; 2],
    pub window_name: String,
    pub legacy_runs: u64,
    pub rust_runs: u64,
    pub legacy_source: String,
    pub legacy_machine: String,
    pub rust_machine: String,
    pub rust_backend: String,
    /// `update`, `publication` and `combined`, in that order.
    pub halves: Vec<HalfRatio>,
    /// `combined` again, hoisted so a reader does not have to index.
    pub overall: HalfRatio,
    pub target_ratio: f64,
    /// The improvement criterion on this basis: both combined ratios at or above
    /// [`EXIT_RATIO`], on a calibrated window, over the baseline's own event
    /// and tick range.
    pub meets_exit: bool,
    pub calibrated: bool,
    pub cpu_proxy: String,
    /// Picture preparation, reported and never a term in the ratio.
    pub picture_preparation_rust: Option<Statistic>,
    pub picture_preparation_legacy_context: Statistic,
    pub upload_submit_rust: Option<Statistic>,
    pub upload_submit_legacy_context: Statistic,
    /// Why the exit criterion is or is not met, and what the numbers do not
    /// say. Never empty.
    pub reasons: Vec<String>,
    /// Comparison rules included in the report to explain its verdict.
    pub rules: Vec<String>,
    pub legacy_caveats: Vec<String>,
}

impl ComparisonVerdict {
    /// One line for a log.
    pub fn statement(&self) -> String {
        format!(
            "CPU COMPARISON {} ticks {}..{} — combined update+publication mean {} / p95 {} against \
             the frozen legacy baseline (mean {} / p95 {} ms per Run, {} on {}); {} the {:.0}x improvement \
             exit on this basis. Rust figures are {}; picture preparation is reported separately \
             and is not a term.",
            self.event,
            self.window[0],
            self.window[1],
            describe_ratio(self.overall.mean_ratio),
            describe_ratio(self.overall.p95_ratio),
            describe(self.overall.legacy.mean_ms),
            describe(self.overall.legacy.p95_ms),
            self.legacy_source,
            self.legacy_machine,
            if self.meets_exit {
                "MEETS"
            } else {
                "does NOT meet"
            },
            self.target_ratio,
            self.cpu_proxy,
        )
    }

    /// Write the verdict as pretty JSON. Never overwrites an existing file, for
    /// the reason `gate::GateReport::save` does not either: a frozen artifact
    /// is replaced deliberately, not by a re-run.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_vec_pretty(self).map_err(io::Error::other)?;
        let file = std::fs::File::create_new(path).map_err(|error| {
            io::Error::new(error.kind(), format!("{}: {error}", path.display()))
        })?;
        let mut writer = io::BufWriter::new(file);
        io::Write::write_all(&mut writer, &json)?;
        io::Write::write_all(&mut writer, b"\n")?;
        io::Write::flush(&mut writer)
    }

    pub fn load(path: &Path) -> io::Result<Self> {
        let bytes = std::fs::read(path).map_err(|error| {
            io::Error::new(error.kind(), format!("{}: {error}", path.display()))
        })?;
        serde_json::from_slice(&bytes).map_err(|error| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{}: verdict is not valid: {error}", path.display()),
            )
        })
    }
}

/// The §3 rules, carried into every verdict.
pub const COMPARISON_RULES: [&str; 6] = [
    "Same event and same tick window as the frozen baseline; a shorter run is not a comparison.",
    "Both statistics are published on both sides: the legacy halves are per-Run means, with p95 for the two composite stages only.",
    "The halves are matched, not the budget rows: legacy update is Rust script_world + animation_dynamics, legacy publication is Rust publication.",
    "One percentile definition on both sides: numpy's linear interpolation between order statistics.",
    "The legacy machine is stated, because other hardware compares nothing; a stage with no samples is unmeasured and never passes.",
    "Picture preparation has no frozen legacy baseline (legacy-cpu-baseline.md section 4: unrecoverable, not merely unrecorded) and is reported separately, never folded into the ratio.",
];

/// Compare one measured Rust window against the frozen legacy baseline.
///
/// Refuses — rather than qualifying — a different event, a different tick
/// window or an empty window.
pub fn compare(
    baseline: &LegacyBaseline,
    measurement: &RustMeasurement,
) -> Result<ComparisonVerdict, ComparisonRefusal> {
    if baseline.event != measurement.event {
        return Err(ComparisonRefusal::EventMismatch {
            legacy: baseline.event.clone(),
            rust: measurement.event.clone(),
        });
    }
    if (baseline.first_tick, baseline.last_tick) != (measurement.first_tick, measurement.last_tick)
    {
        return Err(ComparisonRefusal::WindowMismatch {
            legacy: (baseline.first_tick, baseline.last_tick),
            rust: (measurement.first_tick, measurement.last_tick),
        });
    }
    if measurement.runs == 0 {
        return Err(ComparisonRefusal::NoRuns {
            window: measurement.window_name.clone(),
        });
    }
    let update = HalfRatio::build(
        "update",
        "control+world+cast",
        "script_world + animation_dynamics",
        baseline.update,
        measurement.update_half,
    );
    let publication = HalfRatio::build(
        "publication",
        "capture",
        "publication",
        baseline.publication,
        measurement.publication,
    );
    // The combined half is the Rust *Run total*, not the two halves added: the
    // Run total already includes the epilogue, and a claim that dropped it
    // would be flattering by exactly the work it dropped.
    let combined = HalfRatio::build(
        "combined update+publication",
        "wall total",
        "run_total (script_world + animation_dynamics + publication + epilogue)",
        baseline.wall_total,
        measurement.run_total,
    );
    let mut reasons = Vec::new();
    let meets_exit = combined.meets_exit == Some(true) && measurement.calibrated;
    match combined.meets_exit {
        Some(true) => reasons.push(format!(
            "Both combined ratios reach the {EXIT_RATIO:.0}x target: mean {}, p95 {}.",
            describe_ratio(combined.mean_ratio),
            describe_ratio(combined.p95_ratio),
        )),
        Some(false) => reasons.push(format!(
            "The combined ratios do not both reach the {EXIT_RATIO:.0}x target: mean {}, p95 {}.",
            describe_ratio(combined.mean_ratio),
            describe_ratio(combined.p95_ratio),
        )),
        None => reasons.push(
            "The combined half is unmeasured on at least one side, so no ratio exists and the \
             criterion cannot be met."
                .to_owned(),
        ),
    }
    if !measurement.calibrated {
        reasons.push(
            "The measured window is NOT calibrated: the simulation thread's own accounting could \
             not assert that it did nothing else inside the measured windows, so the exit \
             criterion is not met however favourable the ratio looks."
                .to_owned(),
        );
    }
    reasons.push(format!(
        "The Rust figures are {}. The legacy figures are uninstrumented wall milliseconds per Run \
         from {} on {} — a different machine — so the ratio compares two wall-time measurements, \
         not two thread-CPU measurements.",
        measurement.cpu_proxy, baseline.producer, baseline.machine,
    ));
    reasons.push(format!(
        "Picture preparation is reported separately and is never a term: the legacy figure ({} ms \
         mean / {} ms p95 per picture) is the acceptance log's prepare/worker table, a different \
         tool on a different boundary that includes draw and metadata work the geometry profiler \
         excludes, and the geometry profiler's own log is unrecoverable.",
        describe(baseline.picture_preparation.mean_ms),
        describe(baseline.picture_preparation.p95_ms),
    ));
    reasons.push(format!(
        "Run counts: the frozen baseline is {} Runs, this window is {}.",
        baseline.runs, measurement.runs,
    ));
    Ok(ComparisonVerdict {
        schema: COMPARISON_SCHEMA.to_owned(),
        event: measurement.event.clone(),
        window: [measurement.first_tick, measurement.last_tick],
        window_name: measurement.window_name.clone(),
        legacy_runs: baseline.runs,
        rust_runs: measurement.runs,
        legacy_source: baseline.source.clone(),
        legacy_machine: baseline.machine.clone(),
        rust_machine: measurement.machine.clone(),
        rust_backend: measurement.backend.clone(),
        halves: vec![update, publication, combined.clone()],
        overall: combined,
        target_ratio: EXIT_RATIO,
        meets_exit,
        calibrated: measurement.calibrated,
        cpu_proxy: measurement.cpu_proxy.clone(),
        picture_preparation_rust: measurement.picture_preparation,
        picture_preparation_legacy_context: baseline.picture_preparation,
        upload_submit_rust: measurement.upload_submit,
        upload_submit_legacy_context: baseline.upload_and_submission,
        reasons,
        rules: COMPARISON_RULES
            .iter()
            .map(|rule| (*rule).to_owned())
            .collect(),
        legacy_caveats: baseline.caveats.clone(),
    })
}

#[cfg(test)]
#[path = "../tests/unit/cpu_comparison/tests.rs"]
mod tests;
