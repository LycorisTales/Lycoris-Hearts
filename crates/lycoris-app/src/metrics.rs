//! Playback telemetry: stage timings, presentation counters and run reports.
//!
//! Measurements never change simulation or audio state. Reports join samples
//! by tick before computing linearly interpolated percentiles and reject
//! incomplete windows. Simulation plus picture preparation has an 8 ms budget.
//! Redraws, duplicate presentations, skipped ticks and backwards ticks have
//! separate counters so GUI activity cannot inflate simulation measurements.
use std::collections::BTreeMap;

// ---------------------------------------------------------------------------
// Percentiles
// ---------------------------------------------------------------------------

/// `numpy.percentile`'s default: linear interpolation between order statistics.
///
/// For example, the p95 of `[10, 20]` is 19.5. Values are ordered with
/// `f64::total_cmp` so non-finite samples have a deterministic ordering.
pub fn percentile(values: &[f64], fraction: f64) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let mut sorted: Vec<f64> = values.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let last = sorted.len() - 1;
    let position = fraction.clamp(0.0, 1.0) * last as f64;
    let low = position.floor() as usize;
    let high = position.ceil() as usize;
    let (Some(&lower), Some(&upper)) = (sorted.get(low), sorted.get(high)) else {
        return None;
    };
    if low == high {
        return Some(lower);
    }
    Some(lower + (upper - lower) * (position - low as f64))
}

fn mean(values: &[f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    Some(values.iter().sum::<f64>() / values.len() as f64)
}

// ---------------------------------------------------------------------------
// Exclusive stage timings
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Stage {
    /// Script, control flow and world integration. Budget 2.0 ms/Run.
    ScriptWorld,
    /// Animation, hierarchy, dynamics and particles. Budget 2.0 ms/Run.
    AnimationDynamics,
    /// Tick publication. Budget 0.5 ms/Run.
    Publication,
    /// Selected-picture preparation. Budget 1.5 ms/picture.
    PicturePreparation,
    /// Upload, overlay and GPU submission. Budget 2.0 ms/picture.
    UploadSubmit,
}

impl Stage {
    pub const ALL: [Self; 5] = [
        Self::ScriptWorld,
        Self::AnimationDynamics,
        Self::Publication,
        Self::PicturePreparation,
        Self::UploadSubmit,
    ];

    pub fn code(self) -> &'static str {
        match self {
            Self::ScriptWorld => "script_world",
            Self::AnimationDynamics => "animation_dynamics",
            Self::Publication => "publication",
            Self::PicturePreparation => "picture_preparation",
            Self::UploadSubmit => "upload_submit",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::ScriptWorld => "Script/control/world integration",
            Self::AnimationDynamics => "Animation, hierarchy, dynamics and particles",
            Self::Publication => "Tick publication",
            Self::PicturePreparation => "Selected-picture preparation",
            Self::UploadSubmit => "Upload, overlay and GPU submission",
        }
    }

    /// The stage's exclusive p95 budget in milliseconds.
    pub fn budget_ms(self) -> f64 {
        match self {
            Self::ScriptWorld | Self::AnimationDynamics | Self::UploadSubmit => 2.0,
            Self::Publication => 0.5,
            Self::PicturePreparation => 1.5,
        }
    }

    /// Whether this stage is charged to a Run or to a picture.
    pub fn per_run(self) -> bool {
        matches!(
            self,
            Self::ScriptWorld | Self::AnimationDynamics | Self::Publication
        )
    }
}

/// A bounded reservoir of millisecond samples for one stage.
///
/// Samples past the cap are counted without allocating more storage. The
/// running mean and maximum stay exact; percentiles describe the retained
/// window, as stated in the report.
#[derive(Debug, Clone)]
pub struct StageSamples {
    samples: Vec<f64>,
    cap: usize,
    count: u64,
    dropped: u64,
    total: f64,
    maximum: f64,
}

impl StageSamples {
    pub fn new(cap: usize) -> Self {
        Self {
            samples: Vec::new(),
            cap: cap.max(1),
            count: 0,
            dropped: 0,
            total: 0.0,
            maximum: 0.0,
        }
    }

    pub fn record(&mut self, milliseconds: f64) {
        self.count = self.count.saturating_add(1);
        if milliseconds.is_finite() {
            self.total += milliseconds;
            if milliseconds > self.maximum {
                self.maximum = milliseconds;
            }
        }
        if self.samples.len() < self.cap {
            self.samples.push(milliseconds);
        } else {
            self.dropped = self.dropped.saturating_add(1);
        }
    }

    pub fn count(&self) -> u64 {
        self.count
    }
    pub fn dropped(&self) -> u64 {
        self.dropped
    }
    pub fn retained(&self) -> usize {
        self.samples.len()
    }
    pub fn max_ms(&self) -> f64 {
        self.maximum
    }
    pub fn mean_ms(&self) -> Option<f64> {
        (self.count > 0).then(|| self.total / self.count as f64)
    }
    pub fn p95_ms(&self) -> Option<f64> {
        percentile(&self.samples, 0.95)
    }
    pub fn p99_ms(&self) -> Option<f64> {
        percentile(&self.samples, 0.99)
    }
    pub fn samples(&self) -> &[f64] {
        &self.samples
    }
}

impl Default for StageSamples {
    fn default() -> Self {
        Self::new(DEFAULT_SAMPLE_CAP)
    }
}

/// Retained samples per stage. 32,768 covers nine minutes of 60 Hz playback,
/// which is longer than 757/2, at roughly 256 KiB per stage.
pub const DEFAULT_SAMPLE_CAP: usize = 32_768;

/// Every stage's samples, plus the presentation interval and simulation debt.
#[derive(Debug, Clone, Default)]
pub struct StageTimings {
    cpu_proxy: Option<&'static str>,
    /// Whether the thread the per-Run stages were measured on did nothing else
    /// inside the measured windows. The worker's own accounting answers this;
    /// see [`SimulationCalibration`]. An uncalibrated stage row is reported
    /// with its numbers and can never be quoted as a pass.
    calibrated: Option<bool>,
    stages: BTreeMap<Stage, StageSamples>,
    /// What each stage's samples actually contain, when that is not simply the
    /// stage's own exclusive time. A row with a note is **not** an exclusive
    /// measurement and must not be read as one; the note travels with the
    /// number into the JSON so a budget comparison cannot be quoted without it.
    notes: BTreeMap<Stage, String>,
    /// Wall milliseconds between consecutive tick-tagged presentations.
    /// The timing thresholds are p95 ≤17.5 ms and p99 ≤20 ms.
    pub presentation_interval: StageSamples,
    /// Simulation debt in ticks, sampled once per Run. The steady-state
    /// threshold is one tick with no accumulation.
    pub debt_ticks: StageSamples,
}

impl StageTimings {
    pub fn record(&mut self, stage: Stage, milliseconds: f64) {
        self.stages.entry(stage).or_default().record(milliseconds);
    }

    pub fn stage(&self, stage: Stage) -> Option<&StageSamples> {
        self.stages.get(&stage)
    }

    /// Record what a stage's samples contain. Anything with a note is reported
    /// as `exclusive: false`.
    pub fn note(&mut self, stage: Stage, note: impl Into<String>) {
        self.notes.insert(stage, note.into());
    }

    pub fn note_of(&self, stage: Stage) -> Option<&str> {
        self.notes.get(&stage).map(String::as_str)
    }

    /// Remove a stage's note, because the measurement it warned about is now
    /// exclusive. Used when the engine's per-phase hooks replace the whole-Run
    /// upper bound `simulation_worker::RUN_STAGE_NOTE` describes.
    pub fn clear_note(&mut self, stage: Stage) {
        self.notes.remove(&stage);
    }

    /// State what the per-Run stage numbers are and whether the thread they
    /// were taken on was exclusive.
    pub fn set_cpu_proxy(&mut self, proxy: &'static str, calibrated: bool) {
        self.cpu_proxy = Some(proxy);
        self.calibrated = Some(calibrated);
    }

    pub fn cpu_proxy(&self) -> Option<&'static str> {
        self.cpu_proxy
    }

    /// `None` until something measured the per-Run stages. Never defaults to
    /// `true`: an unasserted calibration is not a calibration.
    pub fn calibrated(&self) -> Option<bool> {
        self.calibrated
    }

    /// Whether every stage's exclusive p95 is inside its budget. `None` where a
    /// stage produced no sample: an unmeasured stage is not a passing one.
    pub fn within_budget(&self, stage: Stage) -> Option<bool> {
        self.stage(stage)?
            .p95_ms()
            .map(|p95| p95 <= stage.budget_ms())
    }
}

// ---------------------------------------------------------------------------
// Per-Run stage rows
// ---------------------------------------------------------------------------

/// The measurement basis of every per-Run stage figure, restated here so a
/// reader of `metrics.rs` never has to follow the engine import to learn what
/// the numbers are.
pub const CPU_PROXY: &str = lycoris_engine::timing::CPU_PROXY;

/// The sum of the three per-Run budgets: 2.0 + 2.0 + 0.5 ms. Reports check
/// each stage separately and compare simulation plus picture preparation
/// against the combined 8 ms budget.
pub const RUN_STAGE_BUDGET_MS: f64 = 4.5;

/// One Run's per-stage exclusive milliseconds, tick-tagged.
///
/// Retaining tick-tagged rows lets callers calculate statistics for either
/// the full run or a selected tick window from the same samples.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RunStageRow {
    pub tick: i64,
    pub script_world_ms: f64,
    pub animation_dynamics_ms: f64,
    pub publication_ms: f64,
    /// Post-phase work inside the Run that belongs to no named stage.
    pub epilogue_ms: f64,
    /// The whole Run. Equal to the four above, by the engine timer's
    /// construction.
    pub total_ms: f64,
}

impl RunStageRow {
    /// Whether the parts still account for the whole, within one microsecond of
    /// float rounding. The engine guarantees the `Duration` arithmetic is
    /// exact; this checks that the conversion into milliseconds did not lose
    /// the property on the way into a report.
    pub fn accounts_for_total(&self) -> bool {
        let sum = self.script_world_ms
            + self.animation_dynamics_ms
            + self.publication_ms
            + self.epilogue_ms;
        (sum - self.total_ms).abs() <= 1e-3
    }
}

/// The simulation thread's own accounting, which decides `calibrated`.
///
/// `calibrated` is not a claim that the *machine* was quiet — nothing in
/// process can assert that, and the run protocol ("never run competing heavy
/// jobs during a timing run") carries it instead. It is the narrower claim the
/// proxy actually depends on: **that thread executed nothing but the Run inside
/// each measured window**. The worker increments
/// [`Self::interrupted_runs`] from every one of its own non-Run entry points
/// whenever a measurement window is open, so the assertion is live code that
/// would fire if a later change moved work inside the window, not a comment.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SimulationCalibration {
    /// Runs whose stage timings were retained.
    pub runs_measured: u64,
    /// Runs during whose measurement window the worker did something else.
    /// Zero by construction; counted so the construction is checkable.
    pub interrupted_runs: u64,
    /// Seeks performed on this thread. A seek replays Runs silently and
    /// consumes the thread between measured Runs, so a measured window that
    /// contains one is not an uninterrupted window.
    pub seeks: u64,
    /// Runs executed silently during a seek replay. Never measured, never a
    /// sample; counted so the difference from `runs_measured` is visible.
    pub silent_replays: u64,
}

impl SimulationCalibration {
    /// True only when a measurement happened and nothing else ran on the
    /// thread inside it.
    pub fn calibrated(&self) -> bool {
        self.runs_measured > 0 && self.interrupted_runs == 0 && self.seeks == 0
    }

    pub fn statement(&self) -> String {
        if self.calibrated() {
            format!(
                "calibrated: {} Runs measured on the dedicated simulation thread, 0 windows \
                 entered by other worker work, 0 seeks ({} silent replay Runs, none measured)",
                self.runs_measured, self.silent_replays
            )
        } else {
            format!(
                "NOT calibrated: {} Runs measured, {} windows entered by other worker work, {} \
                 seeks, {} silent replay Runs; an uncalibrated stage row is reported but never \
                 quoted as a pass",
                self.runs_measured, self.interrupted_runs, self.seeks, self.silent_replays
            )
        }
    }
}

/// One stage's statistics over a window. `count == 0` is `unmeasured`, and an
/// unmeasured row never passes.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct StageStatistics {
    pub count: usize,
    pub mean_ms: Option<f64>,
    pub p95_ms: Option<f64>,
    pub p99_ms: Option<f64>,
    pub max_ms: Option<f64>,
    pub budget_ms: f64,
    /// `None` where the stage produced no sample.
    pub within_budget: Option<bool>,
}

impl StageStatistics {
    fn of(values: &[f64], budget_ms: f64) -> Self {
        let p95 = percentile(values, 0.95);
        Self {
            count: values.len(),
            mean_ms: mean(values),
            p95_ms: p95,
            p99_ms: percentile(values, 0.99),
            max_ms: values
                .iter()
                .copied()
                .filter(|value| value.is_finite())
                .fold(None, |best: Option<f64>, value| {
                    Some(best.map_or(value, |best| best.max(value)))
                }),
            budget_ms,
            within_budget: p95.map(|p95| p95 <= budget_ms),
        }
    }
}

/// Exclusive per-stage percentiles for one tick window of one measured run.
#[derive(Debug, Clone, PartialEq)]
pub struct RunStageReport {
    /// The requested inclusive tick window, when one was supplied.
    pub window: Option<(i64, i64)>,
    pub first_tick: i64,
    pub last_tick: i64,
    pub runs: usize,
    pub script_world: StageStatistics,
    pub animation_dynamics: StageStatistics,
    pub publication: StageStatistics,
    pub epilogue: StageStatistics,
    /// The whole Run: the three stages plus the epilogue, per Run, before any
    /// percentile. Summing three independent p95s would overstate the paired
    /// distribution for the same reason `correlated_cpu_report` joins before it
    /// percentiles.
    pub total: StageStatistics,
    /// Combined script/world and animation/dynamics time for each Run.
    pub update_half: StageStatistics,
    pub cpu_proxy: &'static str,
    pub calibrated: bool,
    pub calibration_statement: String,
    /// Rows whose parts no longer summed to their whole. Zero in every honest
    /// report; a non-zero value invalidates the arithmetic rather than being
    /// rounded away.
    pub inconsistent_rows: usize,
}

impl RunStageReport {
    /// Whether all three budgeted per-Run rows are measured and inside budget.
    /// `None` where any of them is unmeasured — an unmeasured stage never
    /// passes, so it cannot be folded into a `false` that reads as "measured
    /// and over".
    pub fn within_run_budgets(&self) -> Option<bool> {
        let rows = [
            self.script_world.within_budget,
            self.animation_dynamics.within_budget,
            self.publication.within_budget,
        ];
        rows.iter()
            .copied()
            .collect::<Option<Vec<bool>>>()
            .map(|rows| rows.into_iter().all(|within| within))
    }
}

/// Exclusive per-stage percentiles over `rows`, optionally restricted to an
/// inclusive tick window.
///
/// Returns `None` when the window selects no Run: an empty window is not a
/// report of zeros. Percentiles are [`percentile`], numpy's linear
/// interpolation, so reports use the same percentile definition.
pub fn run_stage_report(
    rows: &[RunStageRow],
    window: Option<(i64, i64)>,
    calibration: SimulationCalibration,
) -> Option<RunStageReport> {
    let selected: Vec<&RunStageRow> = rows
        .iter()
        .filter(|row| match window {
            Some((first, last)) => row.tick >= first && row.tick <= last,
            None => true,
        })
        .collect();
    if selected.is_empty() {
        return None;
    }
    let lane = |pick: fn(&RunStageRow) -> f64| -> Vec<f64> {
        selected.iter().map(|row| pick(row)).collect()
    };
    let script_world = lane(|row| row.script_world_ms);
    let animation = lane(|row| row.animation_dynamics_ms);
    let publication = lane(|row| row.publication_ms);
    let epilogue = lane(|row| row.epilogue_ms);
    let total = lane(|row| row.total_ms);
    let update: Vec<f64> = selected
        .iter()
        .map(|row| row.script_world_ms + row.animation_dynamics_ms)
        .collect();
    Some(RunStageReport {
        window,
        first_tick: selected
            .iter()
            .map(|row| row.tick)
            .min()
            .unwrap_or_default(),
        last_tick: selected
            .iter()
            .map(|row| row.tick)
            .max()
            .unwrap_or_default(),
        runs: selected.len(),
        script_world: StageStatistics::of(&script_world, Stage::ScriptWorld.budget_ms()),
        animation_dynamics: StageStatistics::of(&animation, Stage::AnimationDynamics.budget_ms()),
        publication: StageStatistics::of(&publication, Stage::Publication.budget_ms()),
        // The epilogue has no separate budget; the Run's own sum is quoted so the
        // row is readable, and `within_budget` on it means nothing else.
        epilogue: StageStatistics::of(&epilogue, RUN_STAGE_BUDGET_MS),
        total: StageStatistics::of(&total, RUN_STAGE_BUDGET_MS),
        update_half: StageStatistics::of(&update, RUN_STAGE_BUDGET_MS),
        cpu_proxy: CPU_PROXY,
        calibrated: calibration.calibrated(),
        calibration_statement: calibration.statement(),
        inconsistent_rows: selected
            .iter()
            .filter(|row| !row.accounts_for_total())
            .count(),
    })
}

/// Render a [`RunStageReport`] as JSON, for the run report and the comparison.
pub fn run_stage_report_json(report: &RunStageReport) -> serde_json::Value {
    let statistics = |name: &str, statistics: &StageStatistics| {
        (
            name.to_owned(),
            serde_json::json!({
                "count": statistics.count,
                "mean_ms": optional(statistics.mean_ms),
                "p95_ms": optional(statistics.p95_ms),
                "p99_ms": optional(statistics.p99_ms),
                "max_ms": optional(statistics.max_ms),
                "budget_ms": number(statistics.budget_ms),
                "within_budget": statistics.within_budget,
            }),
        )
    };
    let stages: serde_json::Map<String, serde_json::Value> = [
        statistics("script_world", &report.script_world),
        statistics("animation_dynamics", &report.animation_dynamics),
        statistics("publication", &report.publication),
        statistics("epilogue", &report.epilogue),
        statistics("run_total", &report.total),
        statistics("update_half", &report.update_half),
    ]
    .into_iter()
    .collect();
    serde_json::json!({
        // The window *asked for*, which is not the window *obtained* when the
        // run is shorter than the request — the distinction the comparison
        // refuses on, so the two are never one field.
        "requested_window": report.window.map(|(first, last)| serde_json::json!([first, last])),
        "first_tick": report.first_tick,
        "last_tick": report.last_tick,
        "runs": report.runs,
        "cpu_proxy": report.cpu_proxy,
        "calibrated": report.calibrated,
        "calibration": report.calibration_statement,
        "inconsistent_rows": report.inconsistent_rows,
        "percentile_definition": "numpy linear interpolation between order statistics",
        "stages": stages,
        "within_run_budgets": report.within_run_budgets(),
    })
}

// ---------------------------------------------------------------------------
// Presentation counters
// ---------------------------------------------------------------------------

/// Tick-tagged presentation accounting.
///
/// Negative ticks are ignored; backwards steps count as regressions without
/// being rejected. [`Self::redraw`] counts buffer swaps with no tick-tagged
/// picture separately from duplicate picture presentations.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PictureCounters {
    pub swaps: u64,
    pub duplicates: u64,
    pub skipped: u64,
    pub regressions: u64,
    /// Swaps that carried no tick-tagged picture at all.
    pub redraws: u64,
    last_tick: Option<i64>,
}

impl PictureCounters {
    /// Record one tick-tagged presentation.
    pub fn swapped(&mut self, tick: i64) {
        if tick < 0 {
            return;
        }
        self.swaps = self.swaps.saturating_add(1);
        if let Some(last) = self.last_tick {
            let delta = tick - last;
            if delta == 0 {
                self.duplicates = self.duplicates.saturating_add(1);
            }
            if delta > 1 {
                self.skipped = self.skipped.saturating_add((delta - 1) as u64);
            }
            if delta < 0 {
                self.regressions = self.regressions.saturating_add(1);
            }
        }
        self.last_tick = Some(tick);
    }

    /// Record one buffer swap that presented no new picture.
    pub fn redraw(&mut self) {
        self.redraws = self.redraws.saturating_add(1);
    }

    pub fn last_tick(&self) -> Option<i64> {
        self.last_tick
    }

    /// Format the presentation counters for a benchmark log.
    pub fn bench_line(&self) -> String {
        format!(
            "tick-tagged swaps {}; duplicate {}; skipped {}; regressed {}; redraw-only {}",
            self.swaps, self.duplicates, self.skipped, self.regressions, self.redraws
        )
    }
}

/// One accepted tick-joined row: tick, Run ms, picture ms, GUI ms, total.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CpuRow {
    pub tick: i64,
    pub run_ms: f64,
    pub picture_ms: f64,
    pub gui_ms: f64,
    pub total_ms: f64,
}

/// Why a candidate interval was refused. Invalid or missing samples are
/// reported explicitly instead of silently reducing the measured population.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rejection {
    NonconsecutivePicture,
    DuplicateRun,
    MissingRun,
    MissingPresenter,
    InvalidCpuSample,
}

impl Rejection {
    pub fn code(self) -> &'static str {
        match self {
            Self::NonconsecutivePicture => "nonconsecutive_picture",
            Self::DuplicateRun => "duplicate_run",
            Self::MissingRun => "missing_run",
            Self::MissingPresenter => "missing_presenter",
            Self::InvalidCpuSample => "invalid_cpu_sample",
        }
    }
}

/// Combined p95 budget for one simulation Run plus picture preparation.
pub const COMBINED_BUDGET_MS: f64 = 8.0;

/// The result of joining Runs and pictures by tick tag.
#[derive(Debug, Clone, Default)]
pub struct CpuReport {
    pub expected: usize,
    pub matched: usize,
    pub rejected: BTreeMap<Rejection, u64>,
    pub calibrated: bool,
    pub complete: bool,
    pub budget_ms: f64,
    pub mean_ms: Option<f64>,
    pub p95_ms: Option<f64>,
    pub p99_ms: Option<f64>,
    pub passed: bool,
    pub rows: Vec<CpuRow>,
}

pub fn correlated_cpu_report(
    ticks: &[i64],
    gui_seconds: &[f64],
    picture_ms: &[Option<f64>],
    simulation_ms: &[(i64, Option<f64>)],
    warmup: usize,
    calibrated: bool,
    budget_ms: f64,
) -> Result<CpuReport, String> {
    if !(ticks.len() == gui_seconds.len() && ticks.len() == picture_ms.len()) {
        return Err("picture CPU samples must align with tick tags".to_owned());
    }
    if !budget_ms.is_finite() || budget_ms <= 0.0 {
        return Err("CPU budget must be positive and finite".to_owned());
    }
    let mut runs: BTreeMap<i64, Option<f64>> = BTreeMap::new();
    let mut duplicate_runs: std::collections::BTreeSet<i64> = std::collections::BTreeSet::new();
    for (tick, value) in simulation_ms {
        if runs.contains_key(tick) {
            duplicate_runs.insert(*tick);
        }
        runs.insert(*tick, *value);
    }
    let mut rows: Vec<CpuRow> = Vec::new();
    let mut rejected: BTreeMap<Rejection, u64> = BTreeMap::new();
    let reject = |reason: Rejection, rejected: &mut BTreeMap<Rejection, u64>| {
        *rejected.entry(reason).or_insert(0) += 1;
    };
    for index in warmup.saturating_add(1)..ticks.len() {
        let (Some(&tick), Some(&previous)) = (ticks.get(index), ticks.get(index - 1)) else {
            continue;
        };
        if tick != previous.saturating_add(1) {
            reject(Rejection::NonconsecutivePicture, &mut rejected);
            continue;
        }
        if duplicate_runs.contains(&tick) {
            reject(Rejection::DuplicateRun, &mut rejected);
            continue;
        }
        let Some(run) = runs.get(&tick).copied() else {
            reject(Rejection::MissingRun, &mut rejected);
            continue;
        };
        let Some(Some(picture)) = picture_ms.get(index).copied() else {
            reject(Rejection::MissingPresenter, &mut rejected);
            continue;
        };
        let (Some(&now), Some(&before)) = (gui_seconds.get(index), gui_seconds.get(index - 1))
        else {
            reject(Rejection::InvalidCpuSample, &mut rejected);
            continue;
        };
        let gui = (now - before) * 1000.0;
        let values = [run, Some(picture), Some(gui)];
        if values
            .iter()
            .any(|value| value.is_none_or(|v| !v.is_finite() || v < 0.0))
        {
            reject(Rejection::InvalidCpuSample, &mut rejected);
            continue;
        }
        let run = run.unwrap_or_default();
        rows.push(CpuRow {
            tick,
            run_ms: run,
            picture_ms: picture,
            gui_ms: gui,
            total_ms: run + picture + gui,
        });
    }
    let expected = ticks.len().saturating_sub(warmup).saturating_sub(1);
    let complete = expected != 0 && rows.len() == expected && rejected.is_empty();
    let totals: Vec<f64> = rows.iter().map(|row| row.total_ms).collect();
    let p95 = percentile(&totals, 0.95);
    let passed = complete && calibrated && p95.is_some_and(|value| value <= budget_ms);
    Ok(CpuReport {
        expected,
        matched: rows.len(),
        rejected,
        calibrated,
        complete,
        budget_ms,
        mean_ms: mean(&totals),
        p95_ms: p95,
        p99_ms: percentile(&totals, 0.99),
        passed,
        rows,
    })
}

/// Join the two exclusive picture-work lanes before joining their Run. Missing
/// upload measurements (including headless packets) remain missing; invalid
/// component samples remain invalid rather than cancelling another component.
pub fn picture_work_cpu_samples(
    preparation_ms: &[Option<f64>],
    submission_ms: &[Option<f64>],
) -> Result<Vec<Option<f64>>, String> {
    if preparation_ms.len() != submission_ms.len() {
        return Err("picture preparation and submission samples must align".to_owned());
    }
    Ok(preparation_ms
        .iter()
        .zip(submission_ms)
        .map(
            |(preparation, submission)| match (preparation, submission) {
                (Some(preparation), Some(submission)) => Some(
                    if preparation.is_finite()
                        && *preparation >= 0.0
                        && submission.is_finite()
                        && *submission >= 0.0
                    {
                        preparation + submission
                    } else {
                        f64::NAN
                    },
                ),
                _ => None,
            },
        )
        .collect())
}

pub fn combined_run_picture_report(
    ticks: &[i64],
    picture_ms: &[Option<f64>],
    simulation_ms: &[(i64, Option<f64>)],
    warmup: usize,
    calibrated: bool,
    budget_ms: f64,
) -> Result<CpuReport, String> {
    let no_gui = vec![0.0f64; ticks.len()];
    correlated_cpu_report(
        ticks,
        &no_gui,
        picture_ms,
        simulation_ms,
        warmup,
        calibrated,
        budget_ms,
    )
}

/// One attribution window of [`cpu_tail_report`].
#[derive(Debug, Clone, PartialEq)]
pub struct TailWindow {
    pub first_tick: i64,
    pub last_tick: i64,
    pub count: usize,
    pub tail_count: usize,
    /// Mean of `[run, picture, gui, total]` over the window.
    pub mean_ms: [f64; 4],
    pub p95_ms: f64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct TailReport {
    pub tail_count: usize,
    /// Mean of `[run, picture, gui, total]` over the rows at or above the
    /// global 95th percentile of the total.
    pub tail_mean_ms: Option<[f64; 4]>,
    pub windows: Vec<TailWindow>,
}

/// A port of `cpu_tail_report`, including its window key `(tick - 1) /
/// window_ticks` and its ordering by `(-tail_count, -p95)`.
///
/// Window counts expose partial or missing coverage instead of treating every
/// interval as a complete sample; the tail uses the **same** tick-matched rows
/// the gate accepted, so attribution can never be computed over a wider set
/// than the gate was.
pub fn cpu_tail_report(report: &CpuReport, window_ticks: u64) -> Result<TailReport, String> {
    if window_ticks < 1 {
        return Err("CPU attribution window must be a positive tick count".to_owned());
    }
    let mut result = TailReport::default();
    if report.rows.is_empty() {
        return Ok(result);
    }
    let totals: Vec<f64> = report.rows.iter().map(|row| row.total_ms).collect();
    let Some(cutoff) = percentile(&totals, 0.95) else {
        return Ok(result);
    };
    let lanes = |rows: &[&CpuRow]| -> [f64; 4] {
        let count = rows.len().max(1) as f64;
        [
            rows.iter().map(|row| row.run_ms).sum::<f64>() / count,
            rows.iter().map(|row| row.picture_ms).sum::<f64>() / count,
            rows.iter().map(|row| row.gui_ms).sum::<f64>() / count,
            rows.iter().map(|row| row.total_ms).sum::<f64>() / count,
        ]
    };
    let tail: Vec<&CpuRow> = report
        .rows
        .iter()
        .filter(|row| row.total_ms >= cutoff)
        .collect();
    result.tail_count = tail.len();
    if !tail.is_empty() {
        result.tail_mean_ms = Some(lanes(&tail));
    }
    let mut groups: BTreeMap<i64, Vec<&CpuRow>> = BTreeMap::new();
    for row in &report.rows {
        // Python's floor division on a possibly negative tick; the accepted
        // rows are positive in practice, but the key must not differ if one is
        // not.
        let key = (row.tick - 1).div_euclid(window_ticks as i64);
        groups.entry(key).or_default().push(row);
    }
    for group in groups.values() {
        let window_totals: Vec<f64> = group.iter().map(|row| row.total_ms).collect();
        result.windows.push(TailWindow {
            first_tick: group.iter().map(|row| row.tick).min().unwrap_or_default(),
            last_tick: group.iter().map(|row| row.tick).max().unwrap_or_default(),
            count: group.len(),
            tail_count: group.iter().filter(|row| row.total_ms >= cutoff).count(),
            mean_ms: lanes(group),
            p95_ms: percentile(&window_totals, 0.95).unwrap_or_default(),
        });
    }
    result.windows.sort_by(|a, b| {
        b.tail_count
            .cmp(&a.tail_count)
            .then_with(|| b.p95_ms.total_cmp(&a.p95_ms))
            .then_with(|| a.first_tick.cmp(&b.first_tick))
    });
    Ok(result)
}

#[derive(Debug, Clone)]
pub struct StartupTrace {
    started: f64,
    last: f64,
    stage_name: String,
    stages: Vec<(String, f64)>,
    repeat: bool,
    source: String,
    budget_seconds: f64,
    finished: Option<f64>,
    first_tick: Option<u64>,
    audio_synchronized: bool,
    cancelled: bool,
}

impl StartupTrace {
    pub fn new(now: f64, repeat: bool, source: &str) -> Self {
        Self {
            started: now,
            last: now,
            stage_name: "selection_and_control".to_owned(),
            stages: Vec::new(),
            repeat,
            source: source.to_owned(),
            budget_seconds: if repeat { 2.0 } else { 5.0 },
            finished: None,
            first_tick: None,
            audio_synchronized: false,
            cancelled: false,
        }
    }

    /// Close the current stage at `now` and open `name`.
    pub fn stage(&mut self, name: &str, now: f64) -> Result<(), String> {
        if self.finished.is_some() {
            return Ok(());
        }
        if now < self.last {
            return Err("startup clock moved backwards".to_owned());
        }
        let elapsed = now - self.last;
        match self
            .stages
            .iter_mut()
            .find(|(key, _)| *key == self.stage_name)
        {
            Some((_, total)) => *total += elapsed,
            None => self.stages.push((self.stage_name.clone(), elapsed)),
        }
        self.last = now;
        self.stage_name = name.to_owned();
        Ok(())
    }

    /// Record the first advancing picture. Tick 0 represents the pre-roll
    /// state and cannot end startup.
    pub fn picture(&mut self, tick: u64, synchronized: bool, now: f64) -> bool {
        if tick == 0 || self.finished.is_some() {
            return false;
        }
        let _ = self.stage("finished", now);
        self.finished = Some(now);
        self.first_tick = Some(tick);
        self.audio_synchronized = synchronized;
        true
    }

    pub fn cancel(&mut self, now: f64) {
        if self.finished.is_none() {
            let _ = self.stage("cancelled", now);
            self.finished = Some(now);
            self.cancelled = true;
        }
    }

    pub fn report(&self, now: f64) -> StartupReport {
        let now = self.finished.unwrap_or(now);
        let elapsed = now - self.started;
        let mut stages = self.stages.clone();
        if self.finished.is_none() {
            let elapsed = now - self.last;
            match stages.iter_mut().find(|(key, _)| *key == self.stage_name) {
                Some((_, total)) => *total += elapsed,
                None => stages.push((self.stage_name.clone(), elapsed)),
            }
        }
        StartupReport {
            seconds: elapsed,
            stages,
            first_tick: self.first_tick,
            audio_synchronized: self.audio_synchronized,
            cancelled: self.cancelled,
            repeat: self.repeat,
            source: self.source.clone(),
            budget_seconds: self.budget_seconds,
            over_budget: elapsed > self.budget_seconds,
            passed: self.first_tick.is_some()
                && self.audio_synchronized
                && elapsed <= self.budget_seconds,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct StartupReport {
    pub seconds: f64,
    /// Exclusive wall seconds per named stage, in the order the stages opened.
    pub stages: Vec<(String, f64)>,
    pub first_tick: Option<u64>,
    pub audio_synchronized: bool,
    pub cancelled: bool,
    pub repeat: bool,
    pub source: String,
    pub budget_seconds: f64,
    pub over_budget: bool,
    pub passed: bool,
}

// ---------------------------------------------------------------------------
// JSON
// ---------------------------------------------------------------------------

fn number(value: f64) -> serde_json::Value {
    serde_json::Number::from_f64(value).map_or(serde_json::Value::Null, serde_json::Value::Number)
}

fn optional(value: Option<f64>) -> serde_json::Value {
    value.map_or(serde_json::Value::Null, number)
}

// ---------------------------------------------------------------------------
// The audio lane
// ---------------------------------------------------------------------------

/// Distribution of the audio clock against the simulation's own tick.
///
/// A negative offset is expected because priming places audio output behind
/// the simulation. Increasing drift indicates a timing problem; a stable
/// offset reflects the buffered playback design.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct DriftStatistics {
    pub samples: usize,
    pub playing_samples: usize,
    pub mean_ticks: Option<f64>,
    pub p05_ticks: Option<f64>,
    pub p50_ticks: Option<f64>,
    pub p95_ticks: Option<f64>,
    pub min_ticks: Option<f64>,
    pub max_ticks: Option<f64>,
    /// `max - min` over the samples taken while audio was playing: the drift
    /// that is *not* the constant offset.
    pub spread_ticks: Option<f64>,
}

impl DriftStatistics {
    /// Only samples taken while the clock said it was playing enter the
    /// distribution: a reading taken before the device started is not a drift
    /// measurement, and averaging it in would understate the offset.
    #[must_use]
    pub fn of(samples: &[crate::audio_lane::AudioSample]) -> Self {
        let mut values: Vec<f64> = samples
            .iter()
            .filter(|sample| sample.playing)
            .map(|sample| sample.drift_ticks)
            .collect();
        let playing = values.len();
        if values.is_empty() {
            return Self {
                samples: samples.len(),
                ..Self::default()
            };
        }
        values.sort_by(f64::total_cmp);
        let mean = values.iter().sum::<f64>() / values.len() as f64;
        let min = values.first().copied();
        let max = values.last().copied();
        Self {
            samples: samples.len(),
            playing_samples: playing,
            mean_ticks: Some(mean),
            p05_ticks: percentile(&values, 0.05),
            p50_ticks: percentile(&values, 0.50),
            p95_ticks: percentile(&values, 0.95),
            min_ticks: min,
            max_ticks: max,
            spread_ticks: match (min, max) {
                (Some(min), Some(max)) => Some(max - min),
                _ => None,
            },
        }
    }
}

/// The audio lane's section of the run report.
///
/// Audio service counters and picture counters measure independent activity
/// and are reported separately.
#[must_use]
pub fn audio_report_json(status: &crate::audio_lane::AudioLaneStatus) -> serde_json::Value {
    use crate::audio_lane::VoiceComparison;
    let drift = DriftStatistics::of(&status.samples);
    let phases: Vec<f64> = status
        .picture_samples
        .iter()
        .map(|sample| sample.phase_ticks)
        .collect();
    let absolute: Vec<f64> = phases.iter().map(|value| value.abs()).collect();
    let uncertainty: Vec<f64> = status
        .picture_samples
        .iter()
        .map(|sample| sample.uncertainty_ticks)
        .collect();
    let phase_p95 = percentile(&absolute, 0.95);
    let diagnostics = &status.diagnostics;
    let publication = &status.publication;
    let voices: Vec<serde_json::Value> = status
        .voices
        .iter()
        .map(|voice| {
            serde_json::json!({
                "tick": voice.tick,
                "alias": voice.alias,
                "session_hold_ticks": voice.session_hold_ticks,
                "service_first_tick": voice.service_first_tick,
                "service_last_tick": voice.service_last_tick,
                "service_span_ticks": voice.service_span_ticks,
                "service_voiced_ticks": voice.service_voiced_ticks,
                "silent": voice.silent,
                "agrees": voice.agrees(),
            })
        })
        .collect();
    let disagreements = status
        .voices
        .iter()
        .filter(|voice| !VoiceComparison::agrees(voice))
        .count();
    serde_json::json!({
        "attached": status.attached,
        "master": status.master,
        "device": status.device,
        "device_rate": status.device_rate,
        "state": status.state,
        "muted": status.muted,
        "publication": {
            "published": publication.published,
            "requests_published": publication.requests_published,
            "consumed": publication.consumed,
            "requests_consumed": publication.requests_consumed,
            "flushed_on_seek": publication.flushed_on_seek,
            "requests_flushed": publication.requests_flushed,
            "out_of_order": publication.out_of_order,
            "generations_adopted": publication.generations_adopted,
            "generation": publication.generation,
            "closed": publication.closed,
        },
        "late_events": {
            "se": diagnostics.late_se,
            "bgm": diagnostics.late_bgm,
            "voice": diagnostics.late_voice,
        },
        "starvation": {
            "bgm_frames": diagnostics.starvation_frames_bgm,
            "producer_stalls": diagnostics.producer_stalls,
        },
        "device_underruns": {
            "frames": diagnostics.device_underrun_frames,
            "chunks": diagnostics.device_underrun_chunks,
        },
        "gaps": {
            "device_gaps": diagnostics.device_gaps,
            "device_gap_frames": diagnostics.device_gap_frames,
            "seeks": diagnostics.seeks,
            "seek_gap_frames": diagnostics.seek_gap_frames,
            "seeks_refused": diagnostics.seeks_refused,
        },
        "blocks": {
            "rendered": diagnostics.blocks_rendered,
            "submitted": diagnostics.blocks_submitted,
            "replayed_silently": diagnostics.blocks_replayed_silently,
            "timeline_frames_submitted": diagnostics.timeline_frames_submitted,
            "backpressure_retries": diagnostics.backpressure_retries,
            "stale_batches_refused": diagnostics.stale_batches_refused,
            "stale_requests_refused": diagnostics.stale_requests_refused,
            "converter_clipped_samples": diagnostics.converter_clipped_samples,
            "mix_clipped_samples": diagnostics.mix_clipped_samples,
        },
        "device_totals": {
            "callbacks": status.totals.callbacks,
            "output_frames": status.totals.output_frames,
            "rendered_frames": status.totals.rendered_frames,
            "missing_frames": status.totals.missing_frames,
            "discarded_frames": status.totals.discarded_frames,
            "completion_silence_frames": status.totals.completion_silence_frames,
            "errors": status.totals.errors,
        },
        "clock_drift_ticks": {
            "samples": drift.samples,
            "playing_samples": drift.playing_samples,
            "mean": optional(drift.mean_ticks),
            "p05": optional(drift.p05_ticks),
            "p50": optional(drift.p50_ticks),
            "p95": optional(drift.p95_ticks),
            "min": optional(drift.min_ticks),
            "max": optional(drift.max_ticks),
            "spread": optional(drift.spread_ticks),
            "note": "audio tick minus simulation tick. Negative is the service's priming lead, \
                     which is the design; a growing spread is not.",
        },
        "picture_audio_phase": {
            "samples": phases.len(),
            "first_picture_tick": status.picture_samples.first().map(|sample| sample.picture_tick),
            "last_picture_tick": status.picture_samples.last().map(|sample| sample.picture_tick),
            "signed_p50_ticks": optional(percentile(&phases, 0.5)),
            "absolute_p95_ticks": optional(phase_p95),
            "uncertainty_p95_ticks": optional(percentile(&uncertainty, 0.95)),
            "estimate_within_one_tick": phase_p95.map(|value| value <= 1.0),
            "note": "Actual picture tick minus raw endpoint playback tick, sampled after the window present call, including held-picture redraws. Point estimate only; uncertainty is reported separately. Neither the display's physical scanout nor speaker latency is measured; physical audio/video alignment requires observation.",
        },
        "assets": {
            "probe_ticks": status.probe.ticks,
            "probe_seconds": number(status.probe.seconds),
            "probe_truncated": status.probe.truncated,
            "probe_publications": status.probe.publications,
            "probe_requests": status.probe.requests,
            "bank_aliases": status.probe.bank_aliases,
            "voice_aliases": status.probe.voice_aliases,
            "music": status.probe.music,
            "banks_loaded": status.assets.banks_loaded,
            "voices_loaded": status.assets.voices_loaded,
            "voice_bytes": status.assets.voice_bytes,
            "music_prepared": status.assets.music_prepared,
            "music_refused": status.assets.music_refused,
        },
        "voices": voices,
        "voice_disagreements": disagreements,
        "notes": status
            .notes
            .iter()
            .chain(status.probe.notes.iter())
            .chain(status.assets.notes.iter())
            .cloned()
            .collect::<Vec<String>>(),
    })
}

/// The audio lane's own lines, in the shape of the rest of the run log.
#[must_use]
pub fn audio_report_lines(status: &crate::audio_lane::AudioLaneStatus) -> Vec<String> {
    let mut lines = Vec::new();
    if !status.attached {
        lines.push(
            "AUDIO not attached: no playback service ran, so every audio counter is absent rather \
             than zero and picture selection used the wall clock"
                .to_owned(),
        );
        for note in status
            .notes
            .iter()
            .chain(status.probe.notes.iter())
            .chain(status.assets.notes.iter())
        {
            lines.push(format!("AUDIO NOTE {note}"));
        }
        return lines;
    }
    let drift = DriftStatistics::of(&status.samples);
    let diagnostics = &status.diagnostics;
    lines.push(format!(
        "AUDIO {} state {} master {} muted {}",
        status.device, status.state, status.master, status.muted,
    ));
    lines.push(format!(
        "AUDIO PUBLICATION {} publications ({} requests) published, {} ({} requests) consumed in \
         tick order, {} flushed by a seek, {} out of order, {} newer generation(s) adopted, \
         generation {}",
        status.publication.published,
        status.publication.requests_published,
        status.publication.consumed,
        status.publication.requests_consumed,
        status.publication.flushed_on_seek,
        status.publication.out_of_order,
        status.publication.generations_adopted,
        status.publication.generation,
    ));
    lines.push(format!(
        "AUDIO COUNTERS late se/bgm/voice {}/{}/{}; starvation {} BGM frames and {} producer \
         stall(s); device underruns {} frames in {} chunk(s); gaps {} device ({} frames) and {} \
         seek(s) ({} frames), {} seek(s) refused",
        diagnostics.late_se,
        diagnostics.late_bgm,
        diagnostics.late_voice,
        diagnostics.starvation_frames_bgm,
        diagnostics.producer_stalls,
        diagnostics.device_underrun_frames,
        diagnostics.device_underrun_chunks,
        diagnostics.device_gaps,
        diagnostics.device_gap_frames,
        diagnostics.seeks,
        diagnostics.seek_gap_frames,
        diagnostics.seeks_refused,
    ));
    lines.push(format!(
        "AUDIO BLOCKS {} rendered, {} submitted ({} timeline frames), {} replayed silently, {} \
         backpressure retr(ies), {} stale batch(es) refused at the service, {} converter and {} \
         mix clipped sample(s)",
        diagnostics.blocks_rendered,
        diagnostics.blocks_submitted,
        diagnostics.timeline_frames_submitted,
        diagnostics.blocks_replayed_silently,
        diagnostics.backpressure_retries,
        diagnostics.stale_batches_refused,
        diagnostics.converter_clipped_samples,
        diagnostics.mix_clipped_samples,
    ));
    lines.push(format!(
        "AUDIO DEVICE {} callback(s), {} output frames, {} rendered, {} missing, {} discarded, {} \
         error(s)",
        status.totals.callbacks,
        status.totals.output_frames,
        status.totals.rendered_frames,
        status.totals.missing_frames,
        status.totals.discarded_frames,
        status.totals.errors,
    ));
    let value =
        |figure: Option<f64>| figure.map_or("n/a".to_owned(), |value| format!("{value:.3}"));
    let phase: Vec<f64> = status
        .picture_samples
        .iter()
        .map(|sample| sample.phase_ticks.abs())
        .collect();
    let uncertainty: Vec<f64> = status
        .picture_samples
        .iter()
        .map(|sample| sample.uncertainty_ticks)
        .collect();
    lines.push(format!(
        "AUDIO PICTURE PHASE: {} post-present samples, absolute p95 {} ticks, endpoint uncertainty p95 {} ticks. Physical display/speaker alignment requires observation.",
        phase.len(), value(percentile(&phase, 0.95)), value(percentile(&uncertainty, 0.95)),
    ));
    lines.push(format!(
        "AUDIO DRIFT vs the tick clock: {} sample(s) ({} while playing), mean {} p05 {} p50 {} p95 \
         {} min {} max {} spread {} ticks. Negative is the priming lead, which is the design.",
        drift.samples,
        drift.playing_samples,
        value(drift.mean_ticks),
        value(drift.p05_ticks),
        value(drift.p50_ticks),
        value(drift.p95_ticks),
        value(drift.min_ticks),
        value(drift.max_ticks),
        value(drift.spread_ticks),
    ));
    lines.push(format!(
        "AUDIO ASSETS residency was read while the run ran, over {} probe Run(s) — there is no \
         probe — and {:.3} s on the loader thread{}; the script asked for {} bank alias(es), {} \
         voice alias(es) and {} music id(s); prepared {} bank(s), {} voice body(ies) ({} bytes) \
         and {} music stream(s), {} refused",
        status.probe.ticks,
        status.probe.seconds,
        if status.probe.truncated {
            " (truncated on its own bound)"
        } else {
            ""
        },
        status.probe.bank_aliases.len(),
        status.probe.voice_aliases.len(),
        status.probe.music.len(),
        status.assets.banks_loaded,
        status.assets.voices_loaded,
        status.assets.voice_bytes,
        status.assets.music_prepared,
        status.assets.music_refused,
    ));
    for voice in &status.voices {
        lines.push(format!(
            "AUDIO VOICE tick {} alias {}: the body is {} Run(s) long and the session holds the \
             page for exactly that; the service rendered voice on ticks {}..{} — a {}-Run span \
             with {} voiced — {}",
            voice.tick,
            voice.alias,
            voice.session_hold_ticks,
            voice.service_first_tick,
            voice.service_last_tick,
            voice.service_span_ticks,
            voice.service_voiced_ticks,
            if voice.agrees() {
                "AGREE".to_owned()
            } else if voice.silent {
                "DISAGREE: the service rendered no voice at all for this request".to_owned()
            } else if voice.service_voiced_ticks != voice.service_span_ticks {
                format!(
                    "DISAGREE: {} tick(s) inside the span carried no voice, which is a gap and \
                     not a short tail",
                    voice.service_span_ticks - voice.service_voiced_ticks
                )
            } else if voice
                .session_hold_ticks
                .saturating_sub(voice.service_span_ticks)
                == 1
            {
                "DISAGREE by 1 Run: the span is one Run short with no gap in it. \
                 `VoiceLength::ticks` is a `div_ceil`, so a body that does not end on a Run \
                 boundary spends its last Run only partly sounding, and a per-tick RMS over the \
                 whole 800-frame block can read zero there. This reading is consistent with that \
                 rounding and is reported, not absorbed: it is not evidence that the two agree."
                    .to_owned()
            } else {
                format!(
                    "DISAGREE by {} Run(s)",
                    voice.service_span_ticks.abs_diff(voice.session_hold_ticks)
                )
            },
        ));
    }
    for note in status
        .notes
        .iter()
        .chain(status.probe.notes.iter())
        .chain(status.assets.notes.iter())
    {
        lines.push(format!("AUDIO NOTE {note}"));
    }
    lines
}

/// The complete playback report, in one machine-readable object.
#[derive(Debug, Clone, Default)]
pub struct PlaybackReport {
    pub schema: &'static str,
    pub event: String,
    pub backend: String,
    pub adapter: String,
    pub ticks_requested: u64,
    pub runs_executed: u64,
    pub final_tick: u64,
    pub session_state: String,
    /// Highest simulation debt in ticks, and the debt at the end.
    pub peak_debt_ticks: f64,
    pub final_debt_ticks: f64,
    pub counters: PictureCounters,
    pub picture_supersedes: u64,
    pub publication_refusals: u64,
    pub buffering_events: u64,
    pub history_peak_entries: usize,
    pub history_peak_bytes: usize,
    pub checkpoints_retained: usize,
    pub checkpoint_bytes: usize,
    pub selection_basis: String,
    pub notes: Vec<String>,
}

/// Additional immutable parsed storage only; absent accounting is not zero.
pub fn parsed_clip_cache_json(
    stats: Option<lycoris_engine::world::ParsedClipCacheStats>,
) -> serde_json::Value {
    stats.map_or(serde_json::Value::Null, |stats| serde_json::json!({
        "retained_bytes": stats.retained_bytes,
        "clips": stats.clips,
        "fallbacks": stats.fallbacks,
        "allocation_refusals": stats.allocation_refusals,
        "budget_bytes": stats.budget_bytes,
        "scope": "additional owned parsed animation storage; excludes raw clip bytes and other provider caches",
    }))
}

/// Source-cache ownership only; active packs overlap other Arc byte charges.
pub fn particle_cache_json(
    stats: Option<lycoris_engine::world::ParticleCacheStats>,
) -> serde_json::Value {
    stats.map_or(serde_json::Value::Null, |stats| serde_json::json!({
        "maps": stats.maps,
        "active_bytes": stats.active_bytes,
        "evictable_bytes": stats.evictable_bytes,
        "scope": "map particle source cache only; active shared packs cannot be evicted; world/history/checkpoint charges may overlap, so these are not additive RSS",
    }))
}

/// Render a full report — stage percentiles, the correlated gate, the tail
/// attribution and the startup trace — as JSON.
///
/// `run_stages` contains named measurement windows, each with its own timing
/// proxy and calibration status. `run_and_picture` combines simulation and
/// picture preparation without the GUI lane.
#[allow(clippy::too_many_arguments)]
pub fn report_json(
    report: &PlaybackReport,
    timings: &StageTimings,
    cpu: Option<&CpuReport>,
    tail: Option<&TailReport>,
    startup: Option<&StartupReport>,
    run_stages: &[(String, RunStageReport)],
    run_and_picture: Option<&CpuReport>,
) -> serde_json::Value {
    let stages: serde_json::Value = Stage::ALL
        .iter()
        .map(|stage| {
            let samples = timings.stage(*stage);
            (
                stage.code().to_owned(),
                serde_json::json!({
                    "label": stage.label(),
                    "budget_ms": number(stage.budget_ms()),
                    "per_run": stage.per_run(),
                    "count": samples.map_or(0, StageSamples::count),
                    "retained": samples.map_or(0, StageSamples::retained),
                    "dropped": samples.map_or(0, StageSamples::dropped),
                    "mean_ms": optional(samples.and_then(StageSamples::mean_ms)),
                    "p95_ms": optional(samples.and_then(StageSamples::p95_ms)),
                    "p99_ms": optional(samples.and_then(StageSamples::p99_ms)),
                    "max_ms": optional(samples.map(StageSamples::max_ms)),
                    "within_budget": timings.within_budget(*stage),
                    "exclusive": timings.note_of(*stage).is_none(),
                    "measurement_note": timings.note_of(*stage),
                }),
            )
        })
        .collect::<serde_json::Map<_, _>>()
        .into();
    let interval = &timings.presentation_interval;
    let debt = &timings.debt_ticks;
    serde_json::json!({
        "schema": report.schema,
        "event": report.event,
        "backend": report.backend,
        "adapter": report.adapter,
        "ticks_requested": report.ticks_requested,
        "runs_executed": report.runs_executed,
        "final_tick": report.final_tick,
        "session_state": report.session_state,
        "simulation_debt": {
            "peak_ticks": number(report.peak_debt_ticks),
            "final_ticks": number(report.final_debt_ticks),
            "p95_ticks": optional(debt.p95_ms()),
            "max_ticks": number(debt.max_ms()),
            "samples": debt.count(),
        },
        "presentation": {
            "swaps": report.counters.swaps,
            "duplicates": report.counters.duplicates,
            "skipped": report.counters.skipped,
            "regressions": report.counters.regressions,
            "redraws": report.counters.redraws,
            "superseded_pictures": report.picture_supersedes,
            "interval_p95_ms": optional(interval.p95_ms()),
            "interval_p99_ms": optional(interval.p99_ms()),
            "interval_max_ms": number(interval.max_ms()),
            "bench_line": report.counters.bench_line(),
            "selection_basis": report.selection_basis,
        },
        "stages": stages,
        "cpu_proxy": timings.cpu_proxy(),
        "stage_calibrated": timings.calibrated(),
        "run_stages": run_stages.iter()
            .map(|(name, report)| (name.clone(), run_stage_report_json(report)))
            .collect::<serde_json::Map<_, _>>(),
        "run_and_picture": run_and_picture.map(|cpu| serde_json::json!({
            "definition": "one Run plus picture preparation plus upload/submit, joined by tick \
                           tag before the percentile; no GUI swap interval or vsync wait",
            "expected": cpu.expected,
            "matched": cpu.matched,
            "complete": cpu.complete,
            "calibrated": cpu.calibrated,
            "budget_ms": number(cpu.budget_ms),
            "mean_ms": optional(cpu.mean_ms),
            "p95_ms": optional(cpu.p95_ms),
            "p99_ms": optional(cpu.p99_ms),
            "passed": cpu.passed,
            "rejected": cpu.rejected.iter()
                .map(|(reason, count)| (reason.code().to_owned(), serde_json::json!(count)))
                .collect::<serde_json::Map<_, _>>(),
        })),
        "combined": cpu.map(|cpu| serde_json::json!({
            "expected": cpu.expected,
            "matched": cpu.matched,
            "complete": cpu.complete,
            "calibrated": cpu.calibrated,
            "budget_ms": number(cpu.budget_ms),
            "mean_ms": optional(cpu.mean_ms),
            "p95_ms": optional(cpu.p95_ms),
            "p99_ms": optional(cpu.p99_ms),
            "passed": cpu.passed,
            "rejected": cpu.rejected.iter()
                .map(|(reason, count)| (reason.code().to_owned(), serde_json::json!(count)))
                .collect::<serde_json::Map<_, _>>(),
        })),
        "tail": tail.map(|tail| serde_json::json!({
            "tail_count": tail.tail_count,
            "tail_mean_ms": tail.tail_mean_ms.map(|lanes| lanes.map(number).to_vec()),
            "windows": tail.windows.iter().take(8).map(|window| serde_json::json!({
                "first_tick": window.first_tick,
                "last_tick": window.last_tick,
                "count": window.count,
                "tail_count": window.tail_count,
                "mean_ms": window.mean_ms.map(number).to_vec(),
                "p95_ms": number(window.p95_ms),
            })).collect::<Vec<_>>(),
        })),
        "startup": startup.map(|startup| serde_json::json!({
            "seconds": number(startup.seconds),
            "stages": startup.stages.iter()
                .map(|(name, value)| (name.clone(), number(*value)))
                .collect::<serde_json::Map<_, _>>(),
            "first_tick": startup.first_tick,
            "audio_synchronized": startup.audio_synchronized,
            "cancelled": startup.cancelled,
            "repeat": startup.repeat,
            "source": startup.source,
            "budget_seconds": number(startup.budget_seconds),
            "over_budget": startup.over_budget,
            "passed": startup.passed,
        })),
        "memory": {
            "history_peak_entries": report.history_peak_entries,
            "history_peak_bytes": report.history_peak_bytes,
            "checkpoints_retained": report.checkpoints_retained,
            "checkpoint_bytes": report.checkpoint_bytes,
        },
        "publication_refusals": report.publication_refusals,
        "buffering_events": report.buffering_events,
        "notes": report.notes,
    })
}

/// Compare every window a run report carries against a supplied baseline,
/// and save one verdict per window.
///
/// Returns the lines to print and keep in the report. A comparison requires
/// the same event and tick window on both sides. A mismatch is recorded as a
/// refusal without publishing a ratio.
pub fn write_cpu_comparisons(
    report: &serde_json::Value,
    baseline_path: &std::path::Path,
    directory: &std::path::Path,
    stem: &str,
    machine: &str,
) -> Vec<String> {
    use lycoris_validation::cpu_comparison::{
        LegacyBaseline, RefusalRecord, RustMeasurement, compare,
    };
    let mut lines = Vec::new();
    let baseline = match LegacyBaseline::load(baseline_path) {
        Ok(baseline) => baseline,
        Err(error) => {
            lines.push(format!(
                "CPU COMPARISON unavailable: {} could not be read: {error}",
                baseline_path.display()
            ));
            return lines;
        }
    };
    let Some(windows) = report
        .get("run_stages")
        .and_then(serde_json::Value::as_object)
    else {
        lines.push(
            "CPU COMPARISON unavailable: the run report carries no per-Run stage windows, so \
             there is nothing to compare (an unmeasured comparison never passes)"
                .to_owned(),
        );
        return lines;
    };
    for name in windows.keys() {
        let measurement = match RustMeasurement::from_report_json(report, name, machine) {
            Ok(measurement) => measurement,
            Err(error) => {
                lines.push(format!("CPU COMPARISON {name}: not readable: {error}"));
                continue;
            }
        };
        match compare(&baseline, &measurement) {
            Ok(verdict) => {
                lines.push(verdict.statement());
                for reason in &verdict.reasons {
                    lines.push(format!("CPU COMPARISON {name} REASON {reason}"));
                }
                let path = directory.join(format!("{stem}-{name}.json"));
                match verdict.save(&path) {
                    Ok(()) => lines.push(format!("CPU COMPARISON {name} saved {}", path.display())),
                    Err(error) => lines.push(format!(
                        "CPU COMPARISON {name} not saved to {}: {error}",
                        path.display()
                    )),
                }
            }
            Err(refusal) => {
                lines.push(format!(
                    "CPU COMPARISON {name} REFUSED {}: {refusal}",
                    refusal.code()
                ));
                // A refusal is a result: it is saved beside the verdicts so
                // the absence of a ratio is evidence, not a gap.
                let record = RefusalRecord::new(&refusal, &baseline, &measurement);
                let path = directory.join(format!("{stem}-{name}-refused.json"));
                match record.save(&path) {
                    Ok(()) => lines.push(format!(
                        "CPU COMPARISON {name} refusal saved {}",
                        path.display()
                    )),
                    Err(error) => lines.push(format!(
                        "CPU COMPARISON {name} refusal not saved to {}: {error}",
                        path.display()
                    )),
                }
            }
        }
    }
    lines
}

/// Format a readable report with one block per named stage window and the
/// combined simulation and picture-preparation measurements.
pub fn report_lines(
    report: &PlaybackReport,
    timings: &StageTimings,
    cpu: Option<&CpuReport>,
    run_stages: &[(String, RunStageReport)],
    run_and_picture: Option<&CpuReport>,
) -> Vec<String> {
    let mut lines = Vec::new();
    lines.push(format!(
        "PLAY {} ticks {} runs {} final tick {} state {}",
        report.event,
        report.ticks_requested,
        report.runs_executed,
        report.final_tick,
        report.session_state
    ));
    lines.push(report.counters.bench_line());
    lines.push(format!(
        "presentation interval p95 {} ms; p99 {} ms; max {:.3} ms",
        timings
            .presentation_interval
            .p95_ms()
            .map_or("n/a".to_owned(), |v| format!("{v:.3}")),
        timings
            .presentation_interval
            .p99_ms()
            .map_or("n/a".to_owned(), |v| format!("{v:.3}")),
        timings.presentation_interval.max_ms(),
    ));
    lines.push(format!(
        "simulation debt peak {:.3} ticks; final {:.3} ticks; publication refused {}",
        report.peak_debt_ticks, report.final_debt_ticks, report.publication_refusals
    ));
    for stage in Stage::ALL {
        let samples = timings.stage(stage);
        lines.push(format!(
            "STAGE {} n {} p95 {} ms p99 {} ms max {} ms budget {:.1} ms {}",
            stage.code(),
            samples.map_or(0, StageSamples::count),
            samples
                .and_then(StageSamples::p95_ms)
                .map_or("n/a".to_owned(), |v| format!("{v:.3}")),
            samples
                .and_then(StageSamples::p99_ms)
                .map_or("n/a".to_owned(), |v| format!("{v:.3}")),
            samples.map_or("n/a".to_owned(), |s| format!("{:.3}", s.max_ms())),
            stage.budget_ms(),
            match timings.within_budget(stage) {
                Some(true) => "within",
                Some(false) => "OVER",
                None => "unmeasured",
            },
        ));
        if let Some(note) = timings.note_of(stage) {
            lines.push(format!("STAGE {} NOT-EXCLUSIVE {note}", stage.code()));
        }
    }
    if let Some(proxy) = timings.cpu_proxy() {
        lines.push(format!("CPU PROXY {proxy}"));
    }
    for (name, window) in run_stages {
        lines.push(format!(
            "RUNSTAGES {name} ticks {}..{} runs {} calibrated {} — {}",
            window.first_tick, window.last_tick, window.runs, window.calibrated, window.cpu_proxy,
        ));
        lines.push(format!("RUNSTAGES {name} {}", window.calibration_statement));
        let row = |label: &str, statistics: &StageStatistics| {
            format!(
                "RUNSTAGES {name} {label} n {} mean {} p95 {} p99 {} max {} budget {:.1} ms {}",
                statistics.count,
                statistics
                    .mean_ms
                    .map_or("n/a".to_owned(), |value| format!("{value:.3}")),
                statistics
                    .p95_ms
                    .map_or("n/a".to_owned(), |value| format!("{value:.3}")),
                statistics
                    .p99_ms
                    .map_or("n/a".to_owned(), |value| format!("{value:.3}")),
                statistics
                    .max_ms
                    .map_or("n/a".to_owned(), |value| format!("{value:.3}")),
                statistics.budget_ms,
                match statistics.within_budget {
                    Some(true) => "within",
                    Some(false) => "OVER",
                    None => "unmeasured",
                },
            )
        };
        lines.push(row("script_world", &window.script_world));
        lines.push(row("animation_dynamics", &window.animation_dynamics));
        lines.push(row("publication", &window.publication));
        lines.push(row("epilogue", &window.epilogue));
        lines.push(row("update_half", &window.update_half));
        lines.push(row("run_total", &window.total));
        if window.inconsistent_rows != 0 {
            lines.push(format!(
                "RUNSTAGES {name} INCONSISTENT {} rows whose stages did not sum to their Run",
                window.inconsistent_rows,
            ));
        }
    }
    if let Some(gate) = run_and_picture {
        lines.push(format!(
            "RUN+PICTURE expected {} matched {} complete {} calibrated {} p95 {} ms budget {:.1} \
             ms {}",
            gate.expected,
            gate.matched,
            gate.complete,
            gate.calibrated,
            gate.p95_ms
                .map_or("n/a".to_owned(), |value| format!("{value:.3}")),
            gate.budget_ms,
            if gate.passed { "PASS" } else { "FAIL" },
        ));
        for (reason, count) in &gate.rejected {
            lines.push(format!("RUN+PICTURE REJECTED {} {}", reason.code(), count));
        }
    }
    match cpu {
        Some(cpu) => {
            lines.push(format!(
                "COMBINED expected {} matched {} complete {} calibrated {} p95 {} ms budget {:.1} ms {}",
                cpu.expected,
                cpu.matched,
                cpu.complete,
                cpu.calibrated,
                cpu.p95_ms.map_or("n/a".to_owned(), |v| format!("{v:.3}")),
                cpu.budget_ms,
                if cpu.passed { "PASS" } else { "FAIL" },
            ));
            for (reason, count) in &cpu.rejected {
                lines.push(format!("COMBINED REJECTED {} {}", reason.code(), count));
            }
        }
        None => lines.push(
            "COMBINED unavailable: no joined Run/picture window was produced, so the 8 ms gate is \
             not evaluated (an unmeasured gate never passes)"
                .to_owned(),
        ),
    }
    lines.push(format!("SELECTION {}", report.selection_basis));
    lines
}

// ---------------------------------------------------------------------------
// The cadence probe
// ---------------------------------------------------------------------------

/// A per-frame trace of the eligibility → selection → swap chain.
///
/// Percentiles cannot distinguish a frame with no eligible picture from one
/// whose prepared picture was superseded. This trace records the eligible
/// tick and its selection basis, newest available lease, selected lease,
/// audio position and source, and presentation outcome for each frame.
///
/// It is **off unless `LYCORIS_CADENCE_PROBE` names a file**, it never feeds a
/// value back into selection or a Run, and it is not part of any reported
/// figure: a run taken with it on is a diagnostic, not a gate measurement.
pub mod cadence_probe {
    use std::fs::File;
    use std::io::{BufWriter, Write};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Mutex, OnceLock};
    use std::time::Instant;

    /// Rows buffered before the writer is flushed. A run killed at the ceiling
    /// loses at most this many rows, which is under a second of frames.
    const FLUSH_ROWS: u64 = 256;

    struct Probe {
        origin: Instant,
        writer: Mutex<(BufWriter<File>, u64)>,
    }

    static ENABLED: AtomicBool = AtomicBool::new(false);
    static PROBE: OnceLock<Option<Probe>> = OnceLock::new();
    static PREPARATION_ROWS: AtomicUsize = AtomicUsize::new(0);

    /// Additional preparation diagnostics share a process-wide bound. The
    /// existing cadence stream is opt-in and its verifier owns a run deadline.
    pub fn preparation(kind: &str, fields: impl FnOnce() -> String) {
        if enabled()
            && PREPARATION_ROWS
                .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |rows| {
                    (rows < 8192).then_some(rows + 1)
                })
                .is_ok()
        {
            record(kind, &fields());
        }
    }

    fn probe() -> Option<&'static Probe> {
        PROBE
            .get_or_init(|| {
                let path = std::env::var_os("LYCORIS_CADENCE_PROBE")?;
                if path.is_empty() {
                    return None;
                }
                let file = File::create(&path).ok()?;
                let mut writer = BufWriter::with_capacity(1 << 20, file);
                // One header, so a reader never has to guess a column order.
                writer
                    .write_all(
                        b"kind,ms,a,b,c,d,e\n\
                          # sel,ms,eligible,basis,position_frames,newest_published,taken\n\
                          # pre,ms,outcome,tick,interval_ms,,\n\
                          # clk,ms,runs_executed,audio_tick,drift_ticks,playing,position_frames\n",
                    )
                    .ok()?;
                ENABLED.store(true, Ordering::Release);
                eprintln!("cadence probe: writing {}", path.to_string_lossy());
                Some(Probe {
                    origin: Instant::now(),
                    writer: Mutex::new((writer, 0)),
                })
            })
            .as_ref()
    }

    /// True when a probe file was opened. Callers gate their formatting on it,
    /// so a run without the switch pays one relaxed load per frame.
    #[must_use]
    pub fn enabled() -> bool {
        if ENABLED.load(Ordering::Acquire) {
            return true;
        }
        probe().is_some()
    }

    /// Append one row. `fields` is already comma-separated; the timestamp and
    /// the kind are added here so every producer shares one clock.
    pub fn record(kind: &str, fields: &str) {
        let Some(probe) = probe() else {
            return;
        };
        let ms = probe.origin.elapsed().as_secs_f64() * 1000.0;
        let Ok(mut held) = probe.writer.lock() else {
            return;
        };
        let (writer, rows) = &mut *held;
        if writeln!(writer, "{kind},{ms:.3},{fields}").is_err() {
            return;
        }
        *rows += 1;
        if rows.is_multiple_of(FLUSH_ROWS) {
            let _ = writer.flush();
        }
    }

    /// Preserve the bounded final trace batch when the application exits.
    pub fn flush() {
        if let Some(probe) = probe()
            && let Ok(mut held) = probe.writer.lock()
        {
            let _ = held.0.flush();
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/metrics/tests.rs"]
mod tests;
