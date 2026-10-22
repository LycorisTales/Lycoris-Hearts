use lycoris_engine::world::talk_resources::{
    CompleteResult, FIXED_SLOT, LoadAdmission, LoadResult, SlotPhase, SourceSpan, TalkResources,
};
use std::sync::Arc;

fn bytes(id: u8) -> Arc<[u8]> {
    Arc::from([id])
}
fn span(sector: u32) -> SourceSpan {
    SourceSpan {
        disk: 204,
        length: 40,
        sector,
    }
}

#[test]
fn release_and_replacement_invalidate_pending_completion() {
    let mut talk = TalkResources::default();
    let LoadResult::Started { ticket: old, .. } =
        talk.load_fixed(1, span(100), LoadAdmission::Pending)
    else {
        panic!("not pending")
    };
    let LoadResult::Started { ticket: new, .. } =
        talk.load_fixed(2, span(200), LoadAdmission::Pending)
    else {
        panic!("not replaced")
    };
    assert_ne!(old, new);
    assert_eq!(
        talk.complete(FIXED_SLOT, old, Some(bytes(1))),
        CompleteResult::Stale
    );
    assert_eq!(
        talk.complete(FIXED_SLOT, new, Some(bytes(2))),
        CompleteResult::Installed
    );
    assert_eq!(talk.ready_bytes(FIXED_SLOT).unwrap().as_ref(), &[2]);
    let LoadResult::Started { ticket, .. } = talk.load_fixed(3, span(300), LoadAdmission::Pending)
    else {
        panic!("not pending")
    };
    assert!(talk.release(FIXED_SLOT).had_file);
    assert_eq!(
        talk.complete(FIXED_SLOT, ticket, Some(bytes(3))),
        CompleteResult::Stale
    );
    assert!(talk.slot(FIXED_SLOT).is_none());
}

#[test]
fn checkpoint_retains_pending_ticket_and_restored_owner() {
    let mut talk = TalkResources::default();
    let LoadResult::Started { ticket, .. } = talk.load_fixed(5, span(500), LoadAdmission::Pending)
    else {
        panic!("not pending")
    };
    let mut restored = talk.clone();
    assert!(matches!(
        restored.slot(FIXED_SLOT).unwrap().phase,
        SlotPhase::Pending { .. }
    ));
    assert_eq!(
        restored.complete(FIXED_SLOT, ticket, Some(bytes(5))),
        CompleteResult::Installed
    );
    assert!(talk.ready_bytes(FIXED_SLOT).is_none());
    assert_eq!(restored.ready_bytes(FIXED_SLOT).unwrap().as_ref(), &[5]);
}

use crate::common::{self, command, evd, selector};
use lycoris_core::GameBuild;
use lycoris_engine::{
    message::{AttachMode, MessageAsset},
    world::{EventAssets, PlaybackPolicy},
};
use std::io;

fn authored_rmf() -> Arc<[u8]> {
    // One USA/debug packet at +0x1C: one glyph and an End callback.
    let packet = [1_u32.to_le_bytes(), 0_u32.to_le_bytes()].concat();
    let mut rmf = vec![0_u8; 0x1c];
    rmf[..4].copy_from_slice(b"RMF1");
    rmf[0x10..0x14].copy_from_slice(&1_u32.to_le_bytes());
    rmf[0x18..0x1c].copy_from_slice(&0x1c_u32.to_le_bytes());
    rmf.extend(packet);
    rmf.extend_from_slice(&0x0041_u16.to_le_bytes());
    rmf.extend_from_slice(&0_u16.to_le_bytes());
    Arc::from(rmf)
}

fn asset_from_file(bytes: &[u8], packet: u16) -> Option<MessageAsset> {
    if bytes.get(..4)? != b"RMF1" || packet != 0 {
        return None;
    }
    let offset = u32::from_le_bytes(bytes.get(0x18..0x1c)?.try_into().ok()?) as usize;
    let mut asset = MessageAsset::packet_only(Arc::from(bytes.get(offset..)?));
    asset.resource_bytes = Some(Arc::from(bytes));
    Some(asset)
}

struct AuthoredAssets {
    file: Arc<[u8]>,
}

impl EventAssets for AuthoredAssets {
    fn fixed_message_source_owned(&self) -> bool {
        true
    }

    fn fixed_message_span(&mut self, number: u16) -> io::Result<Option<SourceSpan>> {
        Ok((number == 12).then(|| span(12)))
    }

    fn prepare_fixed_message_data(&mut self, number: u16) -> io::Result<Option<Arc<[u8]>>> {
        Ok((number == 12).then(|| self.file.clone()))
    }

    fn fixed_message_asset_from_bytes(
        &mut self,
        bytes: &[u8],
        packet: u16,
    ) -> io::Result<Option<MessageAsset>> {
        Ok(asset_from_file(bytes, packet))
    }

    fn message_asset(
        &mut self,
        mode: AttachMode,
        _file: i32,
        _script: u32,
        _map: Option<u32>,
        _character: (u16, u16),
        packet: u16,
    ) -> io::Result<Option<MessageAsset>> {
        Ok((mode == AttachMode::ScriptMessages)
            .then(|| asset_from_file(&self.file, packet))
            .flatten())
    }
}

#[test]
fn authored_command88_wait_command89_mode_zero_keeps_slot_one_after_script_release()
-> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(command(0x88, 0, &[12]));
    words.extend(command(0x03, 0, &[1, 2.0_f32.to_bits()]));
    words.extend(command(0x89, 1, &[selector(280, 0), 0]));
    words.extend(command(0x00, 0, &[]));
    let mut session = common::session_with(
        evd(&words),
        AuthoredAssets {
            file: authored_rmf(),
        },
        GameBuild::Usa,
        PlaybackPolicy::default(),
    )?;
    session.run()?;
    assert!(session.world().talk_resources.is_loading(1));
    for _ in 0..12 {
        session.run()?;
        if session.world().talk.runtime.window_open() {
            break;
        }
    }
    assert_eq!(
        session.world().talk_resources.active_window(),
        Some(FIXED_SLOT)
    );
    assert!(session.world().talk.runtime.window_open());
    assert!(session.world().talk_resources.mode_zero_bytes().is_some());
    for _ in 0..12 {
        session.run()?;
        if session
            .interpreter()
            .slots()
            .iter()
            .all(|slot| !slot.live())
        {
            break;
        }
    }
    assert!(session.world().talk_resources.slot(FIXED_SLOT).is_some());
    Ok(())
}
