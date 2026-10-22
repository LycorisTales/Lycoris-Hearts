use super::*;

fn command(field: Field, kind: CommandKind, colours: &[[u8; 4]]) -> Command {
    Command {
        slot: if field == Field::Colour { 7 } else { 10 },
        field,
        kind,
        operand: colours.iter().flatten().copied().collect(),
    }
}

#[test]
fn an_already_faded_corner_does_not_reappear_on_later_alpha_steps() {
    let mut primitive = Primitive {
        colours: Some([u32::from_le_bytes([12, 34, 56, 7]); 4]),
        ..Default::default()
    };
    let step = command(Field::Colour, CommandKind::Relative(2), &[[0, 0, 0, 253]]);
    for expected_alpha in [4, 1, 0, 0, 0] {
        apply_command(&mut primitive, &step, [0, 0]);
        assert_eq!(
            primitive.colours,
            Some([u32::from_le_bytes([12, 34, 56, expected_alpha]); 4])
        );
    }
}
