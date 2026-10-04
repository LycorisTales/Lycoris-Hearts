use lycoris_engine::world::talk_resources::{
    CompleteResult, FIXED_SLOT, LoadAdmission, LoadResult, SCRIPT_SLOT, SlotPhase, SlotSource,
    SourceSpan, TalkResources,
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
fn battle_talk_slots_load_independently_and_keep_completion_identity() {
    let mut talk = TalkResources::default();
    talk.load_fixed_at(1, 5, span(500), LoadAdmission::Ready(bytes(5)));
    let LoadResult::Started {
        ticket,
        closed_window: false,
    } = talk.load_fixed_at(2, 3, span(300), LoadAdmission::Pending)
    else {
        panic!("battle slot2 did not enter loading");
    };
    assert_eq!(talk.pending().collect::<Vec<_>>(), vec![(2, 3, ticket)]);
    assert_eq!(
        talk.complete(1, ticket, Some(bytes(3))),
        CompleteResult::Stale
    );
    assert_eq!(talk.ready_bytes(1).unwrap().as_ref(), &[5]);
    let mut restored = talk.clone();
    assert_eq!(
        restored.complete(2, ticket, Some(bytes(3))),
        CompleteResult::Installed
    );
    assert!(restored.open_window(2));
    assert!(!restored.release(1).closed_window);
    assert_eq!(restored.active_window(), Some(2));
    assert!(restored.release(2).closed_window);
    assert_eq!(restored.active_window(), None);
    assert!(talk.is_loading(2));
    assert_eq!(
        restored.load_fixed_at(4, 1, span(100), LoadAdmission::Pending),
        LoadResult::Refused {
            closed_window: false
        }
    );
}

#[test]
fn command88_reuses_the_native_span_and_replaces_different_data() {
    let mut talk = TalkResources::default();
    assert_eq!(
        talk.load_fixed(7, span(100), LoadAdmission::Ready(bytes(7))),
        LoadResult::Ready {
            closed_window: false
        }
    );
    assert_eq!(talk.ready_bytes(FIXED_SLOT).unwrap().as_ref(), &[7]);
    // Native compares disc/length/sector, rather than the request number.
    assert_eq!(
        talk.load_fixed(8, span(100), LoadAdmission::Refused),
        LoadResult::Reused
    );
    assert_eq!(
        talk.slot(FIXED_SLOT).unwrap().source,
        SlotSource::Fixed {
            number: 7,
            span: span(100)
        }
    );
    assert!(talk.open_window(FIXED_SLOT));
    assert_eq!(
        talk.load_fixed(9, span(200), LoadAdmission::Ready(bytes(9))),
        LoadResult::Ready {
            closed_window: true
        }
    );
    assert_eq!(talk.active_window(), None);
    assert_eq!(talk.ready_bytes(FIXED_SLOT).unwrap().as_ref(), &[9]);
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
fn refusal_discards_replaced_slot_and_pending_failure_clears_it() {
    let mut talk = TalkResources::default();
    talk.load_fixed(1, span(100), LoadAdmission::Ready(bytes(1)));
    assert_eq!(
        talk.load_fixed(2, span(200), LoadAdmission::Refused),
        LoadResult::Refused {
            closed_window: false
        }
    );
    assert!(talk.slot(FIXED_SLOT).is_none());
    let LoadResult::Started { ticket, .. } = talk.load_fixed(3, span(300), LoadAdmission::Pending)
    else {
        panic!("not pending")
    };
    assert_eq!(
        talk.complete(FIXED_SLOT, ticket, None),
        CompleteResult::Refused
    );
    assert!(talk.slot(FIXED_SLOT).is_none());
}

#[test]
fn command00_releases_only_matching_script_slot_and_its_window() {
    let mut talk = TalkResources::default();
    talk.attach_ready(0, 41, bytes(1));
    talk.attach_ready(SCRIPT_SLOT, 42, bytes(2));
    talk.attach_ready(3, 43, bytes(3));
    assert!(talk.open_window(SCRIPT_SLOT));
    assert_eq!(talk.release_script(41), None);
    assert_eq!(talk.active_window(), Some(SCRIPT_SLOT));
    let released = talk.release_script(42).unwrap();
    assert!(released.had_file && released.closed_window);
    assert!(talk.slot(SCRIPT_SLOT).is_none());
    assert!(talk.ready_bytes(0).is_some());
    assert!(talk.ready_bytes(3).is_some());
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

#[test]
fn command88_bytes_feed_command89_mode_zero() {
    let mut talk = TalkResources::default();
    let source = Arc::<[u8]>::from(&b"RMF1:packet0:packet1"[..]);
    let LoadResult::Started { ticket, .. } =
        talk.load_fixed(12, span(1200), LoadAdmission::Pending)
    else {
        panic!("not pending")
    };
    assert!(talk.mode_zero_bytes().is_none());
    assert_eq!(
        talk.complete(FIXED_SLOT, ticket, Some(source.clone())),
        CompleteResult::Installed
    );
    let mode_zero_file = talk.mode_zero_bytes().unwrap();
    assert!(Arc::ptr_eq(mode_zero_file, &source));
    assert_eq!(&mode_zero_file[..4], b"RMF1");
    assert_eq!(
        talk.slot(FIXED_SLOT).unwrap().source,
        SlotSource::Fixed {
            number: 12,
            span: span(1200)
        }
    );
    assert!(talk.open_window(FIXED_SLOT));
}

#[test]
fn attach_refuses_to_replace_its_live_window_but_reuses_same_pointer() {
    let mut talk = TalkResources::default();
    let original = bytes(11);
    talk.attach_ready(SCRIPT_SLOT, 41, original.clone());
    assert!(talk.open_window(SCRIPT_SLOT));
    assert!(talk.attach_ready(SCRIPT_SLOT, 42, bytes(12)).is_none());
    assert_eq!(talk.active_window(), Some(SCRIPT_SLOT));
    assert_eq!(talk.ready_bytes(SCRIPT_SLOT).unwrap().as_ref(), &[11]);
    assert!(
        talk.attach_ready(SCRIPT_SLOT, 41, bytes(11)).is_none(),
        "equal bytes from a different Arc are a different native pointer"
    );
    assert_eq!(
        talk.attach_ready(SCRIPT_SLOT, 41, original)
            .unwrap()
            .had_file,
        false
    );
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

#[test]
fn authored_mode_one_script_release_closes_only_its_slot_two_talk() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(command(0x88, 0, &[12]));
    words.extend(command(0x89, 5, &[selector(280, 0), 0]));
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
    session.run()?;
    assert_eq!(
        session.world().talk_resources.active_window(),
        Some(SCRIPT_SLOT)
    );
    assert!(session.world().talk.runtime.window_open());
    session.run()?;
    assert!(session.world().talk_resources.slot(SCRIPT_SLOT).is_none());
    assert!(session.world().talk_resources.slot(FIXED_SLOT).is_some());
    assert!(!session.world().talk.runtime.window_open());
    Ok(())
}
