use std::time::{Duration, Instant};

pub const SECONDS_PER_FRAME: f32 = f32::from_bits(0x3c88_8889);

/// Multiply the latched frame count by the stored single-precision reciprocal of 60.
#[inline]
pub(crate) fn seconds(sync: f32) -> f32 {
    crate::camera_runtime::r5900::mul(SECONDS_PER_FRAME, sync)
}

pub const CPU_PROXY: &str =
    "exclusive wall time on the dedicated simulation thread; not thread CPU time";

/// The three per-Run stages plan section 6 budgets separately.
///
/// Each [`crate::session::RunPhase`] maps onto exactly one of these, so the
/// three durations partition the Run's phase walk and no phase's time is
/// charged twice or dropped. The mapping lives on `RunPhase::stage`, next to
/// the order it belongs to.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
pub enum RunStage {
    /// Sync, script, background, camera, message and fade: the script,
    /// control-flow and world-integration work. Plan budget 2.0 ms/Run.
    ///
    /// It is not contiguous in [`crate::session::RUN_ORDER`] — the camera,
    /// message and fade phases run *after* the characters — and it does not
    /// need to be: the stage's figure is the sum of its phases' exclusive
    /// intervals, which is what an exclusive per-stage budget asks for.
    ScriptWorld,

    AnimationDynamics,
    /// The `Publication` phase: building the `TickSnapshot`, digesting it and
    /// appending it to the history. Plan budget 0.5 ms/Run.
    Publication,
}

impl RunStage {
    pub const ALL: [Self; 3] = [
        Self::ScriptWorld,
        Self::AnimationDynamics,
        Self::Publication,
    ];

    /// The code the application's `metrics::Stage` uses for the same row, so a
    /// report and a verdict name one stage identically.
    pub fn code(self) -> &'static str {
        match self {
            Self::ScriptWorld => "script_world",
            Self::AnimationDynamics => "animation_dynamics",
            Self::Publication => "publication",
        }
    }

    /// The plan's exclusive p95 budget in milliseconds, per Run.
    pub fn budget_ms(self) -> f64 {
        match self {
            Self::ScriptWorld | Self::AnimationDynamics => 2.0,
            Self::Publication => 0.5,
        }
    }
}

/// What one Run spent, per stage.
///
/// The invariant every consumer may rely on, and which the tests pin:
/// `script_world + animation_dynamics + publication + epilogue == total`,
/// exactly, because [`epilogue`](Self::epilogue) is *defined* as the remainder
/// rather than measured independently. The epilogue is the work `run_once`
/// does after the phase walk — draining diagnostics and events, capturing a
/// checkpoint on its 120-tick boundary — which belongs to no plan stage and is
/// reported rather than silently charged to one of the three.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct RunTimings {
    /// Sync + Script + Background + Camera + Message + Fade.
    pub script_world: Duration,
    /// Actors: the `ENGINE_STAGES` span.
    pub animation_dynamics: Duration,
    /// Publication: snapshot, digest and history append.
    pub publication: Duration,
    /// Work outside the phase walk, including strict transaction capture/drop
    /// and boundary preparation. Not a plan stage; never folded into one.
    pub epilogue: Duration,
    /// The whole Run, measured once from the top.
    pub total: Duration,
}

impl RunTimings {
    /// The three budgeted stages, without the epilogue.
    pub fn staged(&self) -> Duration {
        self.script_world
            .saturating_add(self.animation_dynamics)
            .saturating_add(self.publication)
    }

    /// One stage's duration.
    pub fn stage(&self, stage: RunStage) -> Duration {
        match stage {
            RunStage::ScriptWorld => self.script_world,
            RunStage::AnimationDynamics => self.animation_dynamics,
            RunStage::Publication => self.publication,
        }
    }

    /// The stage durations and the epilogue, which sum to [`Self::total`].
    pub fn accounts_for_total(&self) -> bool {
        self.staged().saturating_add(self.epilogue) == self.total
    }

    pub fn stage_ms(&self, stage: RunStage) -> f64 {
        self.stage(stage).as_secs_f64() * 1000.0
    }

    pub fn total_ms(&self) -> f64 {
        self.total.as_secs_f64() * 1000.0
    }

    pub fn epilogue_ms(&self) -> f64 {
        self.epilogue.as_secs_f64() * 1000.0
    }
}

/// Accumulates [`RunTimings`] across one phase walk.
///
/// The timer holds a cursor rather than a per-phase start stamp, so the
/// intervals are **exclusive by construction**: closing one phase opens the
/// next at the same instant, and no wall time between the first and the last
/// phase can fall outside every stage or inside two of them.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct RunTimer {
    #[serde(skip, default = "Instant::now")]
    start: Instant,
    #[serde(skip, default = "Instant::now")]
    cursor: Instant,
    timings: RunTimings,
}

impl RunTimer {
    /// Open a Run's measurement. The caller must call this immediately before
    /// the phase walk, so no setup is charged to the first stage.
    pub fn start() -> Self {
        let now = Instant::now();
        Self {
            start: now,
            cursor: now,
            timings: RunTimings::default(),
        }
    }

    /// Close the interval that has been open since the last call and charge it
    /// to `stage`.
    pub fn charge(&mut self, stage: RunStage) {
        let now = Instant::now();
        let delta = now.saturating_duration_since(self.cursor);
        self.cursor = now;
        match stage {
            RunStage::ScriptWorld => {
                self.timings.script_world = self.timings.script_world.saturating_add(delta);
            }
            RunStage::AnimationDynamics => {
                self.timings.animation_dynamics =
                    self.timings.animation_dynamics.saturating_add(delta);
            }
            RunStage::Publication => {
                self.timings.publication = self.timings.publication.saturating_add(delta);
            }
        }
    }

    /// Close the Run. The epilogue is the remainder, so the returned timings
    /// always satisfy [`RunTimings::accounts_for_total`].
    pub fn finish(mut self) -> RunTimings {
        let total = Instant::now().saturating_duration_since(self.start);
        let staged = self.timings.staged();
        // `total` cannot be smaller than the sum of intervals carved out of it,
        // but a saturating subtraction states that rather than assuming it.
        self.timings.epilogue = total.saturating_sub(staged);
        self.timings.total = staged.saturating_add(self.timings.epilogue);
        self.timings
    }

    /// The timings so far. Used when a Run returns early: the phases that ran
    /// are still reported, and the ones that did not are zero rather than
    /// invented.
    pub fn partial(&self) -> RunTimings {
        self.timings
    }
}

#[cfg(test)]
#[path = "../tests/unit/timing/tests.rs"]
mod tests;
