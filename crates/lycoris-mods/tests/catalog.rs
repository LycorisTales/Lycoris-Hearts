//! Friendly names resolve to exact addresses, the same on every release.
use lycoris_mods::catalog::{entity_entry_name, resolve, slug};

#[test]
fn friendly_names_resolve_to_exact_addresses() {
    for (name, address) in [
        ("characters/jack/model-1", "1207#0.1"),
        ("characters/jack/model-1/package", "1207#0.1/1"),
        ("characters/jack/field-animations-1", "1207#1.1"),
        ("characters/elwen/battle-sets-2", "1218#3.2"),
        ("entities/1/actions-20", "1207#7.20"),
        ("events/500/13", "186@500/13~0"),
        ("events/32769/2", "187@1/2~0"),
        ("voices/story/10101/1", "sound:3/10101001"),
        ("voices/set-0/jack/3", "sound:0/30001"),
        ("voices/set-4/1/2", "sound:4/20001"),
        ("sounds/event/515060", "sound:5/515060"),
        ("music/4", "45"),
        ("movies/6", "13"),
        ("items/338", "item:338"),
        ("textures/bank-1/3", "190@3"),
    ] {
        assert_eq!(resolve(name).as_deref(), Ok(address), "{name}");
    }
    for bad in [
        "characters/nobody/model-1",
        "characters/jack/hat-1",
        "music/0",
        "movies/11",
        "voices/set-3/jack/1",
        "textures/bank-13/0",
        "weather/rain",
    ] {
        assert!(resolve(bad).is_err(), "{bad}");
    }
    assert_eq!(slug("Light Guardsman (Tall)"), "light-guardsman-tall");
    assert_eq!(
        entity_entry_name(lycoris_core::DiskIndex(1207), 0, 45).as_deref(),
        Some("characters/jack/model-45")
    );
}
