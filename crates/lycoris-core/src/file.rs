//! File durability shared by every writer.

use std::{fs::File, io};

/// [`File::sync_all`], except where the volume cannot flush to stable
/// storage. On Apple platforms that call is `fcntl(F_FULLFSYNC)`, which SMB
/// and other network volumes refuse with ENOTSUP (45) or EOPNOTSUPP (102);
/// the written bytes have still reached the file system, so the write stands.
pub fn sync_all(file: &File) -> io::Result<()> {
    match file.sync_all() {
        Err(error)
            if cfg!(target_vendor = "apple") && matches!(error.raw_os_error(), Some(45 | 102)) =>
        {
            Ok(())
        }
        result => result,
    }
}
