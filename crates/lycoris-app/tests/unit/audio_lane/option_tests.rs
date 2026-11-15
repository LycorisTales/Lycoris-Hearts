use super::*;

#[test]
fn retained_lane_keeps_publication_open_until_successful_owner_completion() {
    let (sender, _source, link) = session_publication_channel(1);
    let mut lane = AudioLane::detached("transition fixture".into());
    lane.sender = Some(sender);
    lane.link = Some(link.clone());
    lane.sender()
        .unwrap()
        .publish(&lycoris_engine::world::audio::AudioPublication {
            tick: 12,
            generation: 1,
            ..Default::default()
        })
        .unwrap();
    lane.continue_from_next_tick().unwrap();
    assert!(lane.has_foreign_history());
    assert!(!link.stats().closed);
    lane.sender()
        .unwrap()
        .publish(&lycoris_engine::world::audio::AudioPublication {
            tick: 0,
            generation: 1,
            ..Default::default()
        })
        .unwrap();
    lane.continue_from_local_tick(1).unwrap();
    assert!(!link.stats().closed);
    assert_eq!(link.last_submitted_tick(), Some(13));
    lane.complete();
    assert!(link.stats().closed);
    assert!(lane.continue_from_next_tick().is_err());
}
#[test]
fn settings_carry_the_mute_and_the_device_into_the_lane() {
    let settings = crate::config::AudioSettings {
        voice_source_2: None,
        device_2: None,
        dual_voice_wait: false,
        enabled: true,
        mute: true,
        volume: 0.25,
        device: Some("Speakers (Realtek(R) Audio)".to_owned()),
        ..Default::default()
    };
    let options = AudioOptions::from_settings(&settings);
    assert!(options.enabled && options.mute);
    assert_eq!(options.volume, 32);
    assert_eq!(
        options.device.as_deref(),
        Some("Speakers (Realtek(R) Audio)")
    );
}

/// Second Audio Track off: the lane gets no second source or device even
/// with both stored. On: both come through.
#[test]
fn second_audio_track_gates_the_second_lane() {
    let mut settings = crate::config::AudioSettings {
        voice_source_2: Some(PathBuf::from("second.iso")),
        device_2: Some("Recording Cable".to_owned()),
        ..Default::default()
    };
    let off = AudioOptions::from_settings(&settings);
    assert!(off.voice_source_2.is_none());
    assert!(off.device_2.is_none());
    settings.second_track = true;
    let on = AudioOptions::from_settings(&settings);
    assert_eq!(on.voice_source_2, Some(PathBuf::from("second.iso")));
    assert_eq!(on.device_2.as_deref(), Some("Recording Cable"));
}

/// The one funnel both producers take: the event lane's own
/// `MediaOutputConfig` and the movie claim's `from_settings` must name the
/// same endpoint, or a movie would open the host default while the event
/// route opened the chosen device.
#[test]
fn both_producers_carry_the_same_chosen_endpoint() {
    let settings = crate::config::AudioSettings {
        device: Some("Test Audio Output".to_owned()),
        ..crate::config::AudioSettings::default()
    };
    let options = AudioOptions::from_settings(&settings);
    let lane = MediaOutputConfig {
        enabled: options.enabled,
        keep_endpoint_open: options.live_controls,
        mute: options.mute,
        output_mode: options.output_mode,
        requested_device_rate: options.rate,
        volume: options.volume,
        mix: options.mix,
        device_name: options.device.as_deref().map(std::sync::Arc::from),
    };
    let movie = MediaOutputConfig::from_settings(&settings);
    assert_eq!(lane.device_name, movie.device_name);
    assert_eq!(lane.device_name.as_deref(), Some("Test Audio Output"));
    // The default stays the host default: no name is invented for a
    // setting that was never made.
    assert!(
        MediaOutputConfig::from_settings(&crate::config::AudioSettings::default())
            .device_name
            .is_none()
    );
}
