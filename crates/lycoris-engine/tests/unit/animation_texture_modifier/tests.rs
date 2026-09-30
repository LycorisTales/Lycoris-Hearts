use super::*;
#[test]
fn exact_kind_name_variant_and_mesh_select_the_owner() {
    let mesh = ColourObjectId {
        tree_offset: 12,
        node: 3,
    };
    let other = ColourObjectId {
        tree_offset: 12,
        node: 4,
    };
    let owner = TextureModifierOwner {
        mesh,
        segment_offset: 0x100,
        record_offset: 0x80,
        slot: 2,
        id: 17,
        name: [0x1234, 0x5678],
        value: TextureModifierValue::Palette {
            parameter_bits: 0x3f000000,
            variant: -2,
        },
        scroll_record: None,
    };
    let layout = TextureModifierLayout {
        owners: vec![owner],
        unresolved_names: Vec::new(),
    };
    let mut parameter = [0u8; 12];
    parameter[..4].copy_from_slice(&owner.name[0].to_le_bytes());
    parameter[4..8].copy_from_slice(&owner.name[1].to_le_bytes());
    parameter[8..12].copy_from_slice(&(-2i32).to_le_bytes());
    assert_eq!(
        layout.resolve_checked(mesh, 76, &parameter),
        Ok(Some(owner))
    );
    assert_eq!(layout.resolve_checked(other, 76, &parameter), Ok(None));
    assert_eq!(layout.resolve_checked(mesh, 30, &parameter), Ok(None));
    parameter[8..12].copy_from_slice(&(-1i32).to_le_bytes());
    assert_eq!(layout.resolve_checked(mesh, 76, &parameter), Ok(None));
}
