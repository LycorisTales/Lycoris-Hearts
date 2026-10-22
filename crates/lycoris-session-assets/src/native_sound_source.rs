//! Bounded source preparation for the native sound driver.
//!
//! The driver profile (libsd/Csm/Csd/Csi witnesses) is a constant of the
//! native driver this port implements; the IOP modules on disc are not read,
//! so USA, Japan and modified discs share it. Only the always-resident keep
//! SE bank is read from the source.
use lycoris_core::DiskIndex;
use lycoris_formats::source::AssetSource;
use std::{io, sync::Arc};

pub(super) fn cold_work(
    source: &dyn AssetSource,
    room_table: &[u8],
    secondary: bool,
) -> io::Result<Arc<dyn lycoris_engine::native_sound::NativeSoundWork>> {
    use lycoris_engine::native_sound::{
        NativeSoundBankAdmission, NativeSoundProfile, NativeSoundWork, SOUND_BANK_LIMIT,
    };
    let profile = NativeSoundProfile::retail(room_table)?;
    let work = lycoris_audio::native_sound::NativeSoundDriver::new(profile, secondary)?;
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
        alternate: None,
    })
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
    use lycoris_engine::native_sound::NativeSoundProfile;

    #[test]
    fn constant_profile_matches_the_embedded_room_table_and_libsd_dsp() {
        let profile = NativeSoundProfile::retail(&crate::embedded::BGM_ROOM_TABLE).unwrap();
        let libsd: String = profile
            .libsd_sha256
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(libsd, lycoris_audio::reverb::USA_LIBSD_SHA256);
        assert!(lycoris_audio::native_sound::NativeSoundDriver::new(profile, false).is_ok());
    }
}
