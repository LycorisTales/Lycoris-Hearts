//! Bounded source preparation for the sound driver.
//!
//! The driver profile is a constant of the driver implemented here;
//! the IOP modules on disc are not read, so USA, Japan and modified discs
//! share it. Only the always-resident keep SE bank is read from the source.
use lycoris_core::DiskIndex;
use lycoris_formats::source::AssetSource;
use std::{io, sync::Arc};

pub(super) fn cold_work(
    source: &dyn AssetSource,
    room_table: &[u8],
    lanes: [bool; lycoris_engine::native_sound::RECORDING_LANES],
) -> io::Result<Arc<dyn lycoris_engine::native_sound::NativeSoundWork>> {
    use lycoris_engine::native_sound::{
        NativeSoundBankAdmission, NativeSoundProfile, NativeSoundWork, SOUND_BANK_LIMIT,
    };
    let profile = NativeSoundProfile::from_room_table(room_table)?;
    let work = lycoris_audio::native_sound::NativeSoundDriver::new(profile, lanes)?;
    let revision = source.revision()?;
    let size = source.size(DiskIndex(lycoris_formats::seqw::KEEP_SE_DISK))?;
    if size == 0 || size > SOUND_BANK_LIMIT as u64 {
        return Err(invalid(
            "keep SE source extent exceeds native preparation bounds",
        ));
    }
    let bytes: Arc<Vec<u8>> = source
        .read_range(DiskIndex(lycoris_formats::seqw::KEEP_SE_DISK), 0, size)?
        .into();
    if bytes.len() as u64 != size {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "short keep SE source",
        ));
    }
    source.validate_revision(&revision)?;
    work.bind_bank(&NativeSoundBankAdmission {
        slot: 0,
        kind: 5,
        alias: 0,
        content_sha256: lycoris_formats::sac::work::hash(&bytes),
        bytes,
        vocal: None,
        alternates: Default::default(),
    })
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
    use lycoris_engine::native_sound::NativeSoundProfile;

    #[test]
    fn embedded_room_table_builds_a_sound_driver() {
        let profile =
            NativeSoundProfile::from_room_table(&crate::embedded::BGM_ROOM_TABLE).unwrap();
        assert!(lycoris_audio::native_sound::NativeSoundDriver::new(profile, [false; 3]).is_ok());
    }
}
