use super::*;

fn usa() -> Option<PathBuf> {
    let path = std::env::var_os("LYCORIS_GAME_PATH").map(PathBuf::from)?;
    path.exists().then_some(path)
}
fn japan() -> Option<PathBuf> {
    let path = std::env::var_os("LYCORIS_JAPAN_ISO").map(PathBuf::from)?;
    path.exists().then_some(path)
}

/// The alias is the same number on both discs and both resolve it, and the
/// two bodies are different waveforms. 500/13's base is 10101, so page 1
/// is alias 10101001.
#[test]
fn the_same_alias_resolves_on_both_releases_to_different_bodies() -> io::Result<()> {
    let (Some(usa), Some(japan)) = (usa(), japan()) else {
        eprintln!("SKIP the_same_alias_resolves_on_both_releases: a release is absent");
        return Ok(());
    };
    let mut english = SecondaryVoiceSource::open(&usa)?;
    let mut japanese = SecondaryVoiceSource::open(&japan)?;
    let alias = 10_101_001;
    let Some(left) = english.take_container(alias)? else {
        return Err(io::Error::other("the USA release does not carry 10101001"));
    };
    let Some(right) = japanese.take_container(alias)? else {
        return Err(io::Error::other("the Japanese ISO does not carry 10101001"));
    };
    assert!(!left.is_empty() && !right.is_empty());
    assert_ne!(left, right, "the two releases hold different voice bodies");
    // Both decode through the same chain and answer a plausible length.
    let english_length = english
        .length(alias)?
        .ok_or_else(|| io::Error::other("no USA body length"))?;
    let japanese_length = japanese
        .length(alias)?
        .ok_or_else(|| io::Error::other("no Japanese body length"))?;
    assert!(english_length.samples > 0 && japanese_length.samples > 0);
    assert_eq!(
        english_length.sample_rate, japanese_length.sample_rate,
        "the same zone tuning plays both"
    );
    Ok(())
}

/// A session's voiced lines must not accumulate in the second source: only
/// the newest few bodies stay resident, and a lookup refreshes recency.
#[test]
fn recent_containers_keep_only_the_newest_bodies() {
    let mut recent = RecentContainers::default();
    for alias in 0..(RECENT_CONTAINERS as u32 + 3) {
        assert_eq!(
            recent.insert(alias, vec![alias as u8; 16]),
            &[alias as u8; 16]
        );
        assert!(recent.len() <= RECENT_CONTAINERS);
    }
    assert_eq!(recent.len(), RECENT_CONTAINERS);
    assert_eq!(recent.retained_bytes(), RECENT_CONTAINERS * 16);
    let oldest = 3;
    assert!(recent.get(0).is_none() && recent.get(2).is_none());
    // Touching the oldest body keeps it across the next insertion.
    assert_eq!(recent.get(oldest), Some(&[oldest as u8; 16][..]));
    recent.insert(100, vec![1; 8]);
    assert!(recent.contains(oldest));
    assert!(!recent.contains(oldest + 1));
    // Re-inserting a held alias replaces it rather than duplicating it.
    recent.insert(100, vec![2; 8]);
    assert_eq!(recent.len(), RECENT_CONTAINERS);
    assert_eq!(recent.get(100), Some(&[2u8; 8][..]));
}

/// Reading many distinct aliases leaves at most `RECENT_CONTAINERS` bodies
/// resident, while a repeat after eviction still answers the same bytes.
#[test]
fn many_voiced_lines_stay_bounded_and_rereads_match() -> io::Result<()> {
    let Some(usa) = usa() else {
        eprintln!("SKIP many_voiced_lines_stay_bounded: the USA release is absent");
        return Ok(());
    };
    let mut source = SecondaryVoiceSource::open(&usa)?;
    let first = 10_101_001;
    let Some(original) = source.take_container(first)? else {
        return Err(io::Error::other("the USA release does not carry 10101001"));
    };
    let mut resolved = 1u64;
    for alias in (first + 1)..(first + 200) {
        if source.container(alias)?.is_some() {
            resolved += 1;
        }
        assert!(source.retained_containers().0 <= RECENT_CONTAINERS);
    }
    assert!(
        resolved > RECENT_CONTAINERS as u64,
        "too few aliases resolved to evict"
    );
    assert_eq!(source.hits(), resolved);
    let bytes_read = source.bytes_read();
    assert_eq!(
        source.take_container(first)?.as_deref(),
        Some(&original[..])
    );
    // A re-read of an evicted body is not a new distinct resolution.
    assert_eq!((source.hits(), source.bytes_read()), (resolved, bytes_read));
    Ok(())
}

#[test]
fn an_alias_no_source_carries_is_none_not_an_error() -> io::Result<()> {
    let Some(usa) = usa() else {
        eprintln!("SKIP an_alias_no_source_carries_is_none: the USA release is absent");
        return Ok(());
    };
    let mut source = SecondaryVoiceSource::open(&usa)?;
    assert!(source.container(4_294_967_290)?.is_none());
    assert_eq!(source.misses(), 1);
    Ok(())
}
