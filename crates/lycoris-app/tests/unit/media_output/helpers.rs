impl MediaOutput {
    fn with_sink(sink: impl BlockSink + 'static, config: MediaOutputConfig) -> Self {
        let endpoint = MediaEndpoint {
            audible: true,
            description: sink.describe(),
            device_rate: sink.device_rate(),
            note: None,
        };
        let baseline = sink.totals();
        let core = Core {
            sink: Some(Box::new(sink)),
            config: Some(config),
            endpoint,
            attribution_baseline: baseline,
            ..Core::default()
        };
        Self {
            shared: Arc::new(Shared {
                core: Mutex::new(core),
                selector: AtomicU64::new(SELECTOR_NONE),
                next_event_token: AtomicU64::new(1),
                menu: Mutex::new(None),
            }),
        }
    }
}
