//! Shared evidence for authored Command78 through the actual source sound owner.
use super::*;
use serde_json::{Value, json};

pub(super) fn reject_preview_omissions(session: &PlaybackSession) {
    let omissions: Vec<_> = session
        .diagnostics()
        .iter()
        .filter(|row| {
            row.code == "accuracy.preview.fallback" || row.code.starts_with("script.command.")
        })
        .collect();
    assert!(
        omissions.is_empty(),
        "additional source limitations need separate qualification: {omissions:?}"
    );
}

pub(super) fn receipt(session: &PlaybackSession, map: u32, forms: &[(usize, u8)]) -> Value {
    let reached: Vec<_> = session
        .interpreter()
        .trace()
        .iter()
        .filter(|row| row.mode == 3 && row.slot == 0 && row.script == 0 && row.opcode == 0x78)
        .collect();
    for row in &reached {
        assert!(
            forms.contains(&(row.offset, row.argument)),
            "map{map} executed a room form outside its original source declaration: {row:?}"
        );
        assert_eq!(row.operand_count, 0);
        assert!(row.operands.is_empty());
        assert_eq!(row.result, 0, "USA2D8C80 stores E0 and returns zero");
    }
    let diagnostics = session.diagnostics();
    assert!(
        !diagnostics.iter().any(|row| row.opcode == Some(0x78)
            && (row.code == "accuracy.preview.fallback"
                || row.code.starts_with("script.command.")
                || row.code == "session.audio.positional")),
        "source-backed room commands must never retain the old omission"
    );
    let owner = session
        .world()
        .audio
        .native_bgm
        .as_ref()
        .expect("original USA field startup must install the native sound controller");
    assert!(owner.has_native_sound());
    let control = owner.snapshot();
    control
        .validate()
        .expect("retained sound state must be source-qualified");
    let sound = control.sound.as_ref().unwrap();
    assert_ne!(sound.profile.libsd_sha256, [0; 32]);
    json!({
        "map": map, "tick": session.tick().0,
        "accuracy_preview": session.world().policy.accuracy
            == lycoris_engine::accuracy::AccuracyPolicy::Preview,
        "native_sound_owner": true, "room_request_owned": true,
        "room": sound.room, "pending_room": sound.pending_room,
        "room_stage": sound.room_stage, "manager_task": control.manager.task,
        "music_phase": format!("{:?}", control.phase),
        "distance_curve": sound.distance_curve,
        "libsd_sha256": sound.profile.libsd_sha256,
        "driver_sha256": sound.profile.driver_sha256,
        "actually_reached_source78": reached.iter().map(|row| json!({
            "tick": row.tick, "offset": row.offset, "argument": row.argument,
            "operands": row.operands, "result": row.result,
        })).collect::<Vec<_>>(),
        "room_omission_diagnostics": [],
        "full_native_map_or_mix_qualified": false,
    })
}

pub(super) fn strict_prefix(
    request: &PlayRequest,
    map: u32,
    forms: &[(usize, u8)],
) -> io::Result<Value> {
    let mut strict_request = request.clone();
    strict_request.accuracy_preview = false;
    let (mut strict, _) = start_session(&strict_request, || false)?;
    let &(offset, argument) = forms
        .first()
        .ok_or_else(|| io::Error::other("source room prefix has no authored form"))?;
    for _ in 0..64 {
        strict.run()?;
        if strict.interpreter().trace().iter().any(|row| {
            row.mode == 3
                && row.slot == 0
                && row.script == 0
                && row.opcode == 0x78
                && row.offset == offset
                && row.argument == argument
        }) {
            let owner = strict.world().audio.native_bgm.as_ref().unwrap().snapshot();
            let sound = owner.sound.as_ref().unwrap();
            assert!(!owner.manager.disabled);
            assert!(
                sound.pending_room == i32::from(argument & 15)
                    || sound.room == argument & 15 && matches!(sound.pending_room, -1 | 0x100),
                "same-Run source room request must reach its retained native owner"
            );
            reject_preview_omissions(&strict);
            return Ok(receipt(&strict, map, forms));
        }
    }
    Err(io::Error::other(format!(
        "map{map} did not reach its original room request at {offset:#x} within 64 Runs"
    )))
}
