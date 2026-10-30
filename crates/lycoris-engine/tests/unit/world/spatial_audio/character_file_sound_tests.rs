use super::*;
#[test]
fn character_file_sound_uses_native_alias_and_clears_spatial_source() -> io::Result<()> {
    let mut world = World::new(
        lycoris_core::GameBuild::Usa,
        super::super::PlaybackPolicy::default(),
    );
    world.slot_defaults = (53, 0);
    let crate::actors::CreateOutcome::Created(actor) = world.actors.create(53, 0, None, 0)? else {
        panic!("actor");
    };
    world.actors.get_mut(actor).unwrap().data_attached = true;
    let command = DecodedCommand {
        offset: 0,
        header: 0x80400375,
        opcode: 0x75,
        argument: 0x40,
        operand_count: 3,
        keep_going: true,
        operands: vec![0x3d0000, 33, 0x7f],
    };
    let super::super::audio::Decoded::Requests(mut kinds) = super::super::audio::decode(
        &command,
        super::super::audio::ScriptIdentity {
            mode: 13,
            script: 0,
            stop_character: None,
        },
    ) else {
        panic!("decode");
    };
    assert!(world.bind_character_file_sound(&command, &mut kinds[0], None)?);
    let AudioRequestKind::SePlay {
        bank,
        id,
        positional,
        spatial,
        params,
        ..
    } = kinds[0]
    else {
        panic!("SE");
    };
    assert_eq!((bank, id), (-3, 330053));
    assert!(!positional);
    assert!(spatial.is_none());
    assert_eq!(params.p6, 127);
    world.slot_defaults = (54, 0);
    assert!(!world.bind_character_file_sound(&command, &mut kinds[0], None)?);
    Ok(())
}
