impl AccuracyFaultSender {
    pub(crate) fn disconnected_for_test() -> Self {
        let (commands, _) = sync_channel(1);
        Self { commands }
    }
}
