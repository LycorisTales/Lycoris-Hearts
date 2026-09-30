// Integer GS alpha-counter semantics, shared by GPU validation and future passes.
fn prime_counter(input_alpha: u32, date_enabled: bool, prime_seven: bool) -> u32 {
    var alpha = input_alpha & 255u;
    if date_enabled && (alpha & 128u) == 0u { alpha = 32u; }
    if prime_seven && (!date_enabled || (alpha & 128u) != 0u) { alpha = 112u; }
    return alpha;
}
fn advance_counter(alpha: u32, increment: bool) -> u32 {
    let delta = select(15u, 1u, increment);
    return (((alpha >> 4u) + delta) & 15u) << 4u;
}
fn resolve_counter(alpha: u32) -> bool { return (alpha & 128u) != 0u; }
// Caller guarantees byte RGB and quantized shadow alpha 0..128.
fn resolve_shadow_rgb(source: vec3<u32>, destination: vec3<u32>, alpha: u32) -> vec3<u32> {
    return (destination * (128u-alpha) + source * alpha) / 128u;
}
