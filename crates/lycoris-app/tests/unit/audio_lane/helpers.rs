impl AudioLane {
    /// Everything the report prints. Call [`Self::finish`] first for the
    /// worker's own totals.
    #[must_use]
    /// Highest mixed PCM sample magnitude retained by a completed service.
    /// Movement tests filter publications to footsteps before reading this.
    pub(crate) fn rendered_mix_peak(&self) -> i32 {
        self.report.as_ref().map_or(0, |report| {
            report
                .ticks
                .iter()
                .map(|tick| tick.mix_peak)
                .max()
                .unwrap_or(0)
        })
    }
}
