use lycoris_core::DiskIndex;
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

pub const DEFAULT_READ_LIMIT: u64 = 128 * 1024 * 1024;

pub trait AssetSource {
    fn revision(&self) -> io::Result<crate::revision::SourceRevision> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "source has no revision identity; prepared reuse disabled",
        ))
    }
    fn validate_revision(&self, expected: &crate::revision::SourceRevision) -> io::Result<()> {
        if &self.revision()? != expected {
            return Err(crate::revision::changed());
        }
        Ok(())
    }
    fn boot_names(&self) -> Vec<String> {
        Vec::new()
    }
    fn system_cnf(&self) -> io::Result<Option<Vec<u8>>> {
        Ok(None)
    }
    fn indices(&self) -> Vec<DiskIndex>;
    fn size(&self, index: DiskIndex) -> io::Result<u64>;
    fn read_range(&self, index: DiskIndex, offset: u64, length: u64) -> io::Result<Vec<u8>>;
}

pub fn open_source(path: &Path, read_limit: u64) -> io::Result<Box<dyn AssetSource>> {
    if path.is_dir() {
        Ok(Box::new(FolderSource::open(path, read_limit)?))
    } else {
        Ok(Box::new(crate::iso::IsoSource::open(path, read_limit)?))
    }
}

/// An enumeration snapshot. Revision checks belong to preparation, never a playback callback.
pub struct FolderSource {
    root: PathBuf,
    files: BTreeMap<DiskIndex, PathBuf>,
    read_limit: u64,
}
impl FolderSource {
    pub fn open(path: &Path, read_limit: u64) -> io::Result<Self> {
        let root = fs::canonicalize(path)?;
        let mut files = BTreeMap::new();
        for entry in fs::read_dir(&root)? {
            let entry = entry?;
            // Exclude symlinks at enumeration; boundary revisions do not prevent concurrent path races.
            if !entry.file_type()?.is_file() {
                continue;
            }
            let path = entry.path();
            let Some(stem) = path.file_stem().and_then(|v| v.to_str()) else {
                continue;
            };
            if stem.is_empty() || !stem.bytes().all(|v| v.is_ascii_digit()) {
                continue;
            }
            let index = DiskIndex(stem.parse().map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidData, "disk index exceeds u32")
            })?);
            if files.insert(index, path).is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("duplicate disk index {}", index.0),
                ));
            }
        }
        if files.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "no numbered game files",
            ));
        }
        Ok(Self {
            root,
            files,
            read_limit,
        })
    }
    fn path(&self, index: DiskIndex) -> io::Result<&Path> {
        self.files.get(&index).map(PathBuf::as_path).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("disk index {} missing", index.0),
            )
        })
    }
}
impl AssetSource for FolderSource {
    fn revision(&self) -> io::Result<crate::revision::SourceRevision> {
        // Fresh enumeration also rejects duplicate IDs introduced after opening.
        let current = Self::open(&self.root, self.read_limit)?;
        if current.files != self.files {
            return Err(crate::revision::changed());
        }
        let files = self
            .files
            .iter()
            .map(|(&index, path)| Ok((index, crate::revision::FileRevision::capture(path)?)))
            .collect::<io::Result<Vec<_>>>()?;
        Ok(crate::revision::SourceRevision::Folder {
            root: self.root.clone(),
            files,
        })
    }
    fn indices(&self) -> Vec<DiskIndex> {
        self.files.keys().copied().collect()
    }
    fn size(&self, index: DiskIndex) -> io::Result<u64> {
        Ok(fs::metadata(self.path(index)?)?.len())
    }
    fn read_range(&self, index: DiskIndex, offset: u64, length: u64) -> io::Result<Vec<u8>> {
        let file = File::open(self.path(index)?)?;
        bounded_read(file, offset, length, self.read_limit)
    }
}

pub(crate) fn bounded_read(
    mut file: File,
    offset: u64,
    length: u64,
    limit: u64,
) -> io::Result<Vec<u8>> {
    let size = file.metadata()?.len();
    if offset.checked_add(length).is_none_or(|end| end > size) {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "read range exceeds source",
        ));
    }
    if length > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "read exceeds allocation limit",
        ));
    }
    let length = usize::try_from(length).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "read length exceeds address space",
        )
    })?;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(length).map_err(io::Error::other)?;
    bytes.resize(length, 0);
    file.seek(SeekFrom::Start(offset))?;
    file.read_exact(&mut bytes)?;
    Ok(bytes)
}
