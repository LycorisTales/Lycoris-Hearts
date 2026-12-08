impl SnapshotMailbox {
    /// Take the newest held snapshot at or before `eligible`, dropping every older one.
    ///
    /// Presentation selects the newest picture the audio clock has reached.
    /// Older holds are released here rather than left to a
    /// collector, so each drop is deterministic.
    pub fn take_newest_at_or_before(&self, eligible: Tick) -> Option<TickLease> {
        self.take_newest_in_epoch(eligible, 0)
    }
}

impl PacketSlot {
    fn take_at(&self, now: Instant) -> Option<FramePacket> {
        self.take_matching(CollectionEligibility::Deadline(now))
    }
}
