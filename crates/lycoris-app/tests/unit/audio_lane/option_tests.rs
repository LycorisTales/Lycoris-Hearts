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
fn transition_origins_are_contiguous_for_menu_zero_and_engine_one() {
    let menu = transition_tick_origin(Some(800), 0).unwrap();
    assert_eq!(menu + 0, 801);
    let engine = transition_tick_origin(Some(menu + 200), 1).unwrap();
    assert_eq!(engine + 1, 1002);
    assert_eq!(transition_tick_origin(None, 1).unwrap(), 0);
    assert!(transition_tick_origin(Some(u64::MAX), 0).is_err());
    assert!(!AudioLane::detached("fresh field".into()).has_foreign_history());
}
#[test]
fn ordinary_playback_defaults_to_audio_on_and_off_stays_off() {
    // Ordinary playback follows the configured default; explicit audio-off
    // remains disabled regardless of the default.
    let ordinary = AudioOptions::from_settings(&crate::config::AudioSettings::default());
    assert!(ordinary.enabled);
    assert!(!ordinary.mute);
    assert_eq!(ordinary.tables, None);
    assert_eq!(ordinary.volume, lycoris_audio::recovery::UNITY_VOLUME);
    let silent = AudioOptions::off();
    assert!(!silent.enabled);
    assert_ne!(ordinary, silent);
}

#[test]
fn the_volume_slider_maps_onto_the_gs_unity_scale() {
    assert_eq!(volume_scale(1.0), lycoris_audio::recovery::UNITY_VOLUME);
    assert_eq!(volume_scale(0.0), 0);
    assert_eq!(volume_scale(0.5), 64);
    // Out of range and non-finite values never amplify or silence.
    assert_eq!(volume_scale(9.0), lycoris_audio::recovery::UNITY_VOLUME);
    assert_eq!(volume_scale(-1.0), 0);
    assert_eq!(
        volume_scale(f32::NAN),
        lycoris_audio::recovery::UNITY_VOLUME
    );
}

#[test]
fn settings_carry_the_mute_the_tables_and_the_device_into_the_lane() {
    let settings = crate::config::AudioSettings {
        voice_source_2: None,
        device_2: None,
        dual_voice_wait: false,
        enabled: true,
        mute: true,
        volume: 0.25,
        tables: Some([
            std::path::PathBuf::from("pass1"),
            std::path::PathBuf::from("idct"),
            std::path::PathBuf::from("pass3"),
        ]),
        device: Some("Speakers (Realtek(R) Audio)".to_owned()),
        ..Default::default()
    };
    let options = AudioOptions::from_settings(&settings);
    assert!(options.enabled && options.mute);
    assert_eq!(options.volume, 32);
    assert_eq!(
        options.tables.as_ref().map(|paths| paths.len()),
        Some(3),
        "the decoder needs all three, in sac-decode order"
    );
    assert_eq!(
        options.device.as_deref(),
        Some("Speakers (Realtek(R) Audio)")
    );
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
