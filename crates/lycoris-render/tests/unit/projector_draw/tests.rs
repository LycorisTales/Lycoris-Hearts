use super::*;

/// InitProjectorTexture USA 209F94..209FE8 with m_ulTransparentAlphaTable
/// (0x329220): `+0x2BE` 2 is entry 0x44, `(Cs-Cd)*As+Cd`, with ABE added to
/// the record's PRIM; 0 leaves ABE clear (no blending) but still adds TME.
/// MakeTag 20C368: `+0x796` 1 clamps, 2 repeats.
#[test]
fn the_projection_pass_takes_the_transparent_table_entry_and_tme() {
    // A TRISTRIP GIFtag upper word with PRE and IIP: PRIM 0x0C at bit 15.
    let header = (0x000C << 15) | (1 << 14);
    let state = projection_pass_state(header, 2, 1).unwrap();
    assert_eq!(state.prim.raw, 0x0C | Prim::TME | Prim::ABE);
    assert_eq!(state.alpha.map(|alpha| alpha.raw), Some(0x44));
    assert_eq!(state.blend, BlendMode::Alpha);
    assert_eq!(state.address, ProjectionAddress::Clamp);

    let state = projection_pass_state(header, 0, 2).unwrap();
    assert_eq!(state.prim.raw, 0x0C | Prim::TME);
    assert_eq!(state.alpha, None);
    assert_eq!(state.blend, BlendMode::Opaque);
    assert_eq!(state.address, ProjectionAddress::Repeat);

    assert_eq!(
        projection_pass_state(header, 1, 1).unwrap().blend,
        BlendMode::Add
    );
    assert_eq!(projection_pass_state(header, 11, 1), None);
}
