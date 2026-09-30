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
