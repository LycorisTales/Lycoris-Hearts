/// The one-sample variant must declare no `sample_index` and no
/// multisampled texture, and the multisampled variant must still declare
/// both. No token may survive either substitution.
#[test]
fn the_sample_count_selects_the_shader_variant() {
    let source = include_str!("../../../src/shadow_resolve.wgsl");
    let multisampled = super::sample_frequency_source(source, 4);
    assert!(multisampled.contains("texture_multisampled_2d<f32>"));
    assert!(multisampled.contains("@builtin(sample_index) sample: u32"));
    assert!(multisampled.contains("vec2<i32>(position.xy), i32(sample)"));
    let single = super::sample_frequency_source(source, 1);
    assert!(multisampled.contains("var destination: texture_multisampled_2d<f32>;"));
    assert!(single.contains("var destination: texture_2d<f32>;"));
    // The prose above the declaration names both forms, so the check is on
    // the declaration and on the entry points, not on the whole file.
    assert!(!single.contains("var destination: texture_multisampled_2d"));
    assert!(!single.contains("@builtin(sample_index)"));
    assert!(single.contains("vec2<i32>(position.xy), 0)"));
    // A leftover token would compile to nothing; check both variants.
    for variant in [&multisampled, &single] {
        for token in [
            "SHADOW_DESTINATION_TEXTURE",
            "SHADOW_SAMPLE_PARAM",
            "SHADOW_SAMPLE_INDEX",
        ] {
            assert!(!variant.contains(token), "{token} survived substitution");
        }
    }
}
