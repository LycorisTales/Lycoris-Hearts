use super::*;

#[test]
fn the_fetch_entries_read_colour_zero_at_the_single_pass_slots() -> Result<(), String> {
    for samples in [1, 4] {
        let [prime, colour] = fetch_msl(samples)?;
        for (msl, entry) in [(&prime, PRIME_FETCH_ENTRY), (&colour, COLOUR_FETCH_ENTRY)] {
            let at = msl
                .find(&format!("fragment {entry}Output {entry}("))
                .ok_or_else(|| format!("no {entry}"))?;
            let function = &msl[at..];
            assert_eq!(function.matches("[[color(0)]]").count(), 1, "{entry}");
            assert_eq!(
                function
                    .matches("metal::float4 gs_fetched = gs_framebuffer;")
                    .count(),
                1,
                "{entry}"
            );
            // A multisampled target runs it once per sample, reading that sample.
            assert_eq!(function.contains("[[sample_id]]"), samples > 1, "{entry}");
            // The texture is neither declared nor read.
            assert!(!function.contains("destination"), "{entry}");
        }
        assert!(colour.contains("[[buffer(0)]]"));
        assert!(!prime.contains("[[buffer("));
    }
    Ok(())
}
