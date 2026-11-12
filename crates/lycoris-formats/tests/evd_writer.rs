//! EVD script rebuilding: decode, encode, inserts and the `.evds` line form.
use lycoris_formats::evd_writer::{AsmCommand, AsmPlace, Place, Program, assemble};
use std::io;

fn words(values: &[u32]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}

/// A script: set flag; jump +1 word (over the next command); a 0xF0 marker;
/// a conditional jump back to the first command; end. Marker 0 names the
/// 0xF0 command.
fn script() -> Vec<u8> {
    let mut data = b"EVD\x01".to_vec();
    data.extend(words(&[3, 0])); // flags, table (patched below)
    // +12 set flag 0: header, one operand.
    data.extend(words(&[0x8000_0110, 0x0001_0000]));
    // +20 jump over the next command: base 28, target 36 -> +2 words.
    data.extend(words(&[0x8000_0102, 0x0000_0002]));
    // +28 a two-word command.
    data.extend(words(&[0x8000_0120, 1]));
    // +36 a 0xF0 labelled point.
    data.extend(words(&[0x8000_05f0]));
    // +40 conditional jump to +12: base 56 -> -11 words.
    data.extend(words(&[
        0x8000_0302,
        0x0500_0000 | (-11i32 as u32 & 0x00ff_ffff),
        7,
        0,
    ]));
    // +56 end.
    data.extend(words(&[0x0000_00ff]));
    // +60 marker table: one entry naming +36.
    let table = data.len() as u32 / 4;
    data[8..12].copy_from_slice(&table.to_le_bytes());
    data.extend(words(&[1, 36 / 4]));
    data
}

#[test]
fn a_script_decodes_and_encodes_unchanged() -> io::Result<()> {
    let data = script();
    let program = Program::decode(&data)?;
    assert_eq!(program.commands.len(), 6);
    assert_eq!(program.commands[1].target, Some(Place::Command(3)));
    assert_eq!(program.commands[4].target, Some(Place::Command(0)));
    assert_eq!(program.marker_command(0), Some(3));
    assert_eq!(program.encode()?, data);
    Ok(())
}

#[test]
fn inserts_keep_jumps_and_markers_on_their_commands() -> io::Result<()> {
    let mut program = Program::decode(&script())?;
    let new = assemble(
        "@top:\nop 0x10 0x00020000 ; set flag 0\nop 0x20 yield 1 2\njump @top\njump @end\njump @command:1\n",
        &|_| None,
        &|_| None,
    )?;
    assert_eq!(new.len(), 5);
    assert_eq!(
        new[1].header, 0x0000_0020,
        "yield clears the keep-going bit"
    );
    program.insert(3, new)?;
    let bytes = program.encode()?;
    let again = Program::decode(&bytes)?;
    assert_eq!(again.commands.len(), 11);
    // The original jump over command 2 now lands on the marker's command,
    // which moved to index 8; the marker follows it.
    assert_eq!(again.commands[1].target, Some(Place::Command(8)));
    assert_eq!(again.marker_command(0), Some(8));
    assert_eq!(again.commands[9].target, Some(Place::Command(0)));
    // The inserted jumps: back to the block's start, to the last command,
    // and to original command 1.
    assert_eq!(again.commands[5].target, Some(Place::Command(3)));
    assert_eq!(again.commands[6].target, Some(Place::Command(10)));
    assert_eq!(again.commands[7].target, Some(Place::Command(1)));
    Ok(())
}

#[test]
fn the_line_form_reports_mistakes() {
    let markers = |marker: usize| (marker == 0).then_some(3);
    let named = |name: &str| (name == "hello").then_some(9);
    let ok = assemble(
        "message @hello\nmessage 4\njump @marker:0\n",
        &markers,
        &named,
    )
    .expect("valid lines");
    assert_eq!(ok[0].operands, vec![9]);
    assert_eq!(ok[0].header, 0x8004_0089);
    assert_eq!(ok[2].target, Some(AsmPlace::Original(3)));
    for bad in [
        "jump @nowhere\n",
        "message @unknown\n",
        "jump @marker:5\n",
        "op 0x02 1\n",
        "op 0x100\n",
        "frobnicate\n",
        "@twice:\n@twice:\nop 0x10\n",
        "if 0 1 2 jump @start\n",
    ] {
        assert!(assemble(bad, &markers, &named).is_err(), "{bad:?}");
    }
}

#[test]
fn an_insert_refuses_to_move_a_place_that_is_not_a_command() -> io::Result<()> {
    let mut data = script();
    // Point the marker at the middle of the two-word command (+32).
    let at = data.len() - 4;
    data[at..].copy_from_slice(&(32u32 / 4).to_le_bytes());
    let mut program = Program::decode(&data)?;
    assert_eq!(
        program.encode()?,
        data,
        "kept exactly while nothing moves it"
    );
    let one = vec![AsmCommand {
        header: 0x8000_00f0,
        operands: Vec::new(),
        target: None,
    }];
    assert!(program.clone().insert(0, one.clone()).is_err());
    // Inserting after it is fine.
    program.insert(4, one)?;
    Ok(())
}
