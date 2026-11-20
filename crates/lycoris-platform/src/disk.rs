//! How much room a volume has left, for a caller about to write a lot.
use std::path::Path;

#[cfg(target_vendor = "apple")]
#[allow(unsafe_code)]
mod apple {
    use std::{ffi::CString, os::unix::ffi::OsStrExt, path::Path};

    pub(super) fn free_bytes(path: &Path) -> Option<u64> {
        let path = CString::new(path.as_os_str().as_bytes()).ok()?;
        // SAFETY: `statvfs` reads the NUL-terminated path and writes one
        // `statvfs` record, which is zeroed plain data of that size.
        let record = unsafe {
            let mut record: libc::statvfs = std::mem::zeroed();
            (libc::statvfs(path.as_ptr(), &mut record) == 0).then_some(record)
        }?;
        // Blocks an unprivileged writer may take, in the fragment size.
        u64::from(record.f_bavail).checked_mul(u64::from(record.f_frsize))
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod windows {
    use std::path::Path;
    use windows::{Win32::Storage::FileSystem::GetDiskFreeSpaceExW, core::HSTRING};

    pub(super) fn free_bytes(path: &Path) -> Option<u64> {
        let directory = HSTRING::from(path.as_os_str());
        let mut available = 0u64;
        // SAFETY: the directory is a NUL-terminated wide string that lives
        // through the call, and the one result is written to `available`.
        unsafe { GetDiskFreeSpaceExW(&directory, Some(&mut available), None, None) }.ok()?;
        Some(available)
    }
}

/// The bytes this user may still write on the volume that holds `path`, or
/// `None` where the host does not say (and on hosts this is not written
/// for). `path` need not exist yet: its nearest existing folder is asked.
#[must_use]
pub fn free_bytes(path: &Path) -> Option<u64> {
    let existing = path.ancestors().find(|folder| folder.is_dir())?;
    #[cfg(target_vendor = "apple")]
    return apple::free_bytes(existing);
    #[cfg(windows)]
    return windows::free_bytes(existing);
    #[cfg(not(any(target_vendor = "apple", windows)))]
    {
        let _ = existing;
        None
    }
}
