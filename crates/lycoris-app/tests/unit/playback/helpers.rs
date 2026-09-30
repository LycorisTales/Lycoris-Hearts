impl SnapshotMailbox {
    /// Take the newest lease at or before `eligible`, dropping every older one.
    ///
    /// This is the plan's "presentation selects the newest eligible picture
    /// using the audio timeline". Older leases are released here rather than
    /// left to a collector; each drop is deterministic
    /// (`runtime-tests-audit.md` legacy compromise 5).
    pub fn take_newest_at_or_before(&self, eligible: Tick) -> Option<TickLease> {
        self.take_newest_in_epoch(eligible, 0)
    }
}

impl PacketSlot {
    fn take_at(&self, now: Instant) -> Option<FramePacket> {
        self.take_matching(CollectionEligibility::Deadline(now))
    }
}
