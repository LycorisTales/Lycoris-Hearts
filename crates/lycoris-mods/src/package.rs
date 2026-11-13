//! A mod package read in place: a folder, or a `.zip` that is never unpacked.
//!
//! The manifest is `mod.toml` at the package root, or inside one top-level
//! folder when that folder is the only top-level entry (Finder and Explorer
//! often zip a folder rather than its contents). Housekeeping entries
//! (`__MACOSX`, names starting with `.`, `Thumbs.db`, `desktop.ini`) do not
//! count as top-level entries. Every name a package serves is relative to the
//! manifest's folder, uses forward slashes and is case-sensitive, also for
//! folders on case-insensitive file systems, so a folder and its zip behave
//! the same.
//!
//! Zip support: the end-of-central-directory record (ZIP64 records too),
//! methods 0 (stored) and 8 (deflate), CRC-32 and size checks. Encrypted
//! entries, split archives and other methods are refused. A member may hold
//! at most [`MAX_MEMBER`] bytes, the central directory [`MAX_CENTRAL`].
//!
//! A whole disc file a mod supplies (music, a movie) need not sit in memory:
//! [`ModPackage::stream`] serves a folder file or a stored zip member in
//! place, reading only the ranges asked for ([`StreamedFile`]). A deflated
//! member has to be unpacked whole, so media is best stored uncompressed.
use crate::manifest::{self, MANIFEST_NAME, ModManifest};
use lycoris_core::digest::Digest;
use lycoris_formats::spliced::PieceRead;
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::SystemTime,
};

/// Largest file a package may serve (uncompressed), and the largest
/// compressed member read.
pub const MAX_MEMBER: u64 = 512 << 20;
/// Largest zip central directory read.
pub const MAX_CENTRAL: u64 = 64 << 20;
/// Most entries a zip may list.
pub const MAX_ENTRIES: usize = 200_000;
/// Largest `mod.toml` read.
pub const MAX_MANIFEST: u64 = 1 << 20;
/// Deepest folder walked by [`ModPackage::files`].
const MAX_DEPTH: usize = 32;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

fn not_found(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, message.into())
}

/// Whether a top-level name is housekeeping that does not count when looking
/// for the single top-level folder.
fn is_junk(name: &str) -> bool {
    name == "__MACOSX"
        || name.starts_with('.')
        || name.eq_ignore_ascii_case("Thumbs.db")
        || name.eq_ignore_ascii_case("desktop.ini")
}

#[derive(Clone, Debug)]
pub enum ModPackage {
    /// The folder that holds `mod.toml` (the package folder itself, or its
    /// single top-level folder).
    Folder(PathBuf),
    Zip(ZipPackage),
}

impl ModPackage {
    /// Open a folder or a `.zip` and find its manifest. A package without
    /// `mod.toml` answers [`io::ErrorKind::NotFound`].
    pub fn open(path: &Path) -> io::Result<Self> {
        if fs::metadata(path)?.is_dir() {
            Ok(Self::Folder(folder_root(path)?))
        } else {
            Ok(Self::Zip(ZipPackage::open(path)?))
        }
    }

    /// Read a file by its name relative to the manifest's folder.
    pub fn read(&self, name: &str) -> io::Result<Vec<u8>> {
        let name = manifest::normalise_path(name).map_err(invalid)?;
        match self {
            Self::Folder(root) => {
                let path = folder_lookup(root, &name)?
                    .ok_or_else(|| not_found(format!("`{name}` is not in the mod")))?;
                read_bounded(&path, MAX_MEMBER, &name)
            }
            Self::Zip(zip) => zip.read(&name),
        }
    }

    /// `name` served in place, read on demand: a folder file, or a stored
    /// zip member. `None` for a deflated member, which must be unpacked whole
    /// ([`ModPackage::read`]).
    pub fn stream(&self, name: &str) -> io::Result<Option<StreamedFile>> {
        let name = manifest::normalise_path(name).map_err(invalid)?;
        match self {
            Self::Folder(root) => {
                let path = folder_lookup(root, &name)?
                    .ok_or_else(|| not_found(format!("`{name}` is not in the mod")))?;
                let metadata = fs::metadata(&path)?;
                let len = metadata.len();
                if len > MAX_MEMBER {
                    return Err(invalid(format!(
                        "`{name}` is larger than {} MiB",
                        MAX_MEMBER >> 20
                    )));
                }
                let modified = metadata.modified().ok();
                let mut stamp = b"folder".to_vec();
                stamp.extend_from_slice(&len.to_le_bytes());
                stamp.extend_from_slice(&time_stamp(modified).to_le_bytes());
                Ok(Some(StreamedFile {
                    name,
                    path,
                    start: 0,
                    len,
                    file_len: len,
                    modified,
                    stamp,
                }))
            }
            Self::Zip(zip) => zip.stream(&name),
        }
    }

    /// Whether the package holds a file by this name.
    pub fn contains(&self, name: &str) -> bool {
        let Ok(name) = manifest::normalise_path(name) else {
            return false;
        };
        match self {
            Self::Folder(root) => matches!(folder_lookup(root, &name), Ok(Some(_))),
            Self::Zip(zip) => zip.entries.contains_key(&name),
        }
    }

    /// Every file under the manifest's folder, sorted by name (byte order).
    pub fn files(&self) -> io::Result<Vec<String>> {
        match self {
            Self::Folder(root) => {
                let mut out = Vec::new();
                walk(root, "", 0, &mut out)?;
                out.sort();
                Ok(out)
            }
            Self::Zip(zip) => Ok(zip.entries.keys().cloned().collect()),
        }
    }

    /// The raw `mod.toml` bytes (at most [`MAX_MANIFEST`]).
    pub fn read_manifest(&self) -> io::Result<Vec<u8>> {
        let bytes = self.read(MANIFEST_NAME)?;
        if bytes.len() as u64 > MAX_MANIFEST {
            return Err(invalid(format!("{MANIFEST_NAME} is larger than 1 MiB")));
        }
        Ok(bytes)
    }

    /// Read and parse `mod.toml`.
    pub fn manifest(&self) -> Result<ModManifest, String> {
        let bytes = self
            .read_manifest()
            .map_err(|e| format!("{MANIFEST_NAME}: {e}"))?;
        let text =
            String::from_utf8(bytes).map_err(|_| format!("{MANIFEST_NAME} is not UTF-8 text"))?;
        manifest::parse(&text).map_err(|e| format!("{MANIFEST_NAME}: {e}"))
    }

    /// The package's content hash: see [`ContentHasher`]. Reads `mod.toml` and
    /// every file it names, sources included: each `[[replace]]`'s (a whole
    /// disc file read in place counts by its stamp), each `[[add]]`'s and the
    /// `items` file, in that order; a missing or unreadable file is hashed as
    /// missing, as the resolver does.
    pub fn content_hash(&self) -> io::Result<[u8; 32]> {
        let bytes = self.read_manifest()?;
        let text =
            std::str::from_utf8(&bytes).map_err(|_| invalid("mod.toml is not UTF-8 text"))?;
        let manifest = manifest::parse(text).map_err(|e| invalid(e.to_string()))?;
        let mut hasher = ContentHasher::new(&bytes);
        for replace in &manifest.replaces {
            let what = crate::resolve::target_of(&replace.target);
            let piece = crate::resolve::load_piece(self, what.as_ref(), &replace.file);
            crate::resolve::hash_piece(&mut hasher, &replace.file, &piece);
        }
        for add in &manifest.adds {
            let manifest::Addition::File { file, .. } = &add.addition;
            let piece = crate::resolve::read_piece(self, file);
            crate::resolve::hash_piece(&mut hasher, file, &piece);
        }
        if let Some(file) = &manifest.items {
            let piece = crate::resolve::read_piece(self, file);
            crate::resolve::hash_piece(&mut hasher, file, &piece);
        }
        Ok(hasher.finish())
    }

    /// Every file `mod.toml` names (`[[replace]]`, `[[add]]` and `items`),
    /// sources included, in manifest order without repeats: what a zip of the
    /// mod must keep.
    pub fn named_files(&self) -> Result<Vec<String>, String> {
        let manifest = self.manifest()?;
        let mut names: Vec<String> = Vec::new();
        let files = manifest
            .replaces
            .iter()
            .map(|replace| replace.file.clone())
            .chain(manifest.adds.iter().map(|add| {
                let manifest::Addition::File { file, .. } = &add.addition;
                file.clone()
            }))
            .chain(manifest.items.iter().cloned());
        for file in files {
            if !names.contains(&file) {
                names.push(file);
            }
        }
        Ok(names)
    }
}

/// Nanoseconds since the Unix epoch, or 0 when unknown.
fn time_stamp(time: Option<SystemTime>) -> u128 {
    time.and_then(|time| time.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map_or(0, |since| since.as_nanos())
}

/// A package file read in place: `len` bytes of the file at `path` from
/// `start`. Every read checks the file still has the length and modification
/// time it had when the mods loaded, so a file replaced mid-session answers
/// an error instead of mixed bytes.
#[derive(Debug)]
pub struct StreamedFile {
    name: String,
    path: PathBuf,
    start: u64,
    len: u64,
    file_len: u64,
    modified: Option<SystemTime>,
    stamp: Vec<u8>,
}

impl StreamedFile {
    /// The file's name inside the mod.
    pub fn name(&self) -> &str {
        &self.name
    }
    /// What identifies this version of the file without reading it, for the
    /// mod set's fingerprint: its length and modification time (a folder
    /// file) or its CRC-32 and length (a zip member).
    pub fn stamp(&self) -> &[u8] {
        &self.stamp
    }
    /// The first `count` bytes (fewer when the file is shorter).
    pub fn head(&self, count: u64) -> io::Result<Vec<u8>> {
        self.read(0, count.min(self.len))
    }
}

impl PieceRead for StreamedFile {
    fn len(&self) -> u64 {
        self.len
    }
    fn read(&self, offset: u64, len: u64) -> io::Result<Vec<u8>> {
        if offset.checked_add(len).is_none_or(|end| end > self.len) {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                format!("read past the end of `{}`", self.name),
            ));
        }
        let mut file = File::open(&self.path)?;
        let metadata = file.metadata()?;
        if metadata.len() != self.file_len || metadata.modified().ok() != self.modified {
            return Err(invalid(format!(
                "`{}` changed after the mods loaded; restart the game",
                self.name
            )));
        }
        file.seek(SeekFrom::Start(self.start + offset))?;
        let capacity = usize::try_from(len).map_err(|_| invalid("read too large"))?;
        let mut out = Vec::new();
        out.try_reserve_exact(capacity).map_err(io::Error::other)?;
        out.resize(capacity, 0);
        file.read_exact(&mut out)?;
        Ok(out)
    }
}

/// The content hash rule: the raw `mod.toml` bytes, then, for every file the
/// manifest names (each `[[replace]]`'s, each `[[add]]`'s, then `items`), its
/// file name and the file's bytes (or a "missing" marker), or for a file read
/// in place its [`StreamedFile::stamp`]. A source (`.evds`, `.txt`,
/// `items.toml`) counts like any piece; files nothing names (read-mes) do
/// not count. Every field is length-prefixed.
#[derive(Debug)]
pub struct ContentHasher(Digest);

impl ContentHasher {
    pub fn new(manifest_bytes: &[u8]) -> Self {
        let mut digest = Digest::new();
        digest.update(b"lycoris-mod-content-v1");
        digest.update(&(manifest_bytes.len() as u64).to_le_bytes());
        digest.update(manifest_bytes);
        Self(digest)
    }

    pub fn file(&mut self, name: &str, data: Option<&[u8]>) {
        self.0.update(&(name.len() as u64).to_le_bytes());
        self.0.update(name.as_bytes());
        match data {
            Some(data) => {
                self.0.update(&[1]);
                self.0.update(&(data.len() as u64).to_le_bytes());
                self.0.update(data);
            }
            None => self.0.update(&[0]),
        }
    }

    /// A file read in place, identified by its stamp.
    pub fn stamp(&mut self, name: &str, stamp: &[u8]) {
        self.0.update(&(name.len() as u64).to_le_bytes());
        self.0.update(name.as_bytes());
        self.0.update(&[2]);
        self.0.update(&(stamp.len() as u64).to_le_bytes());
        self.0.update(stamp);
    }

    pub fn finish(self) -> [u8; 32] {
        self.0.finish()
    }
}

/// The child of `dir` named exactly `name` (case-sensitive), with its type.
fn exact_child(dir: &Path, name: &str) -> io::Result<Option<(PathBuf, bool)>> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_name() == std::ffi::OsStr::new(name) {
            let path = entry.path();
            let is_dir = fs::metadata(&path)?.is_dir();
            return Ok(Some((path, is_dir)));
        }
    }
    Ok(None)
}

/// A file under `root` by its normalised name, matching every component's
/// case exactly.
fn folder_lookup(root: &Path, name: &str) -> io::Result<Option<PathBuf>> {
    let mut dir = root.to_path_buf();
    let mut parts = name.split('/').peekable();
    while let Some(part) = parts.next() {
        let Some((path, is_dir)) = exact_child(&dir, part)? else {
            return Ok(None);
        };
        if parts.peek().is_none() {
            return Ok((!is_dir).then_some(path));
        }
        if !is_dir {
            return Ok(None);
        }
        dir = path;
    }
    Ok(None)
}

fn folder_root(path: &Path) -> io::Result<PathBuf> {
    if matches!(exact_child(path, MANIFEST_NAME)?, Some((_, false))) {
        return Ok(path.to_path_buf());
    }
    let mut tops = Vec::new();
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let name = entry.file_name();
        if !name.to_str().is_some_and(is_junk) {
            tops.push(entry.path());
        }
    }
    if let [only] = tops.as_slice()
        && fs::metadata(only)?.is_dir()
        && matches!(exact_child(only, MANIFEST_NAME)?, Some((_, false)))
    {
        return Ok(only.clone());
    }
    Err(not_found(format!(
        "no {MANIFEST_NAME} at the top of the folder or inside its single top-level folder"
    )))
}

fn read_bounded(path: &Path, limit: u64, name: &str) -> io::Result<Vec<u8>> {
    let file = File::open(path)?;
    let len = file.metadata()?.len();
    if len > limit {
        return Err(invalid(format!(
            "`{name}` is larger than {} MiB",
            limit >> 20
        )));
    }
    let mut data = Vec::with_capacity(len as usize);
    file.take(limit + 1).read_to_end(&mut data)?;
    if data.len() as u64 > limit {
        return Err(invalid(format!(
            "`{name}` is larger than {} MiB",
            limit >> 20
        )));
    }
    Ok(data)
}

fn walk(dir: &Path, prefix: &str, depth: usize, out: &mut Vec<String>) -> io::Result<()> {
    if depth > MAX_DEPTH {
        return Err(invalid("folders nested too deeply"));
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue; // not addressable from mod.toml
        };
        let full = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        let path = entry.path();
        if fs::metadata(&path)?.is_dir() {
            walk(&path, &full, depth + 1, out)?;
        } else {
            if out.len() >= MAX_ENTRIES {
                return Err(invalid("too many files"));
            }
            out.push(full);
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Zip

const CRC_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut n = 0;
    while n < 256 {
        let mut c = n as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
            k += 1;
        }
        table[n] = c;
        n += 1;
    }
    table
};

/// CRC-32 (ISO 3309, the zip and PNG polynomial).
pub fn crc32(data: &[u8]) -> u32 {
    let mut c = !0u32;
    for &b in data {
        c = CRC_TABLE[((c ^ u32::from(b)) & 0xFF) as usize] ^ (c >> 8);
    }
    !c
}

#[derive(Clone, Debug)]
struct ZipEntry {
    method: u16,
    encrypted: bool,
    crc: u32,
    compressed: u64,
    size: u64,
    local_offset: u64,
}

/// A `.zip` package: its central directory, read once; members are read from
/// the file on demand (the file is not kept open).
#[derive(Clone, Debug)]
pub struct ZipPackage {
    path: PathBuf,
    /// Files by name relative to the manifest's folder.
    entries: BTreeMap<String, ZipEntry>,
}

fn u16_at(data: &[u8], at: usize) -> io::Result<u16> {
    data.get(at..at + 2)
        .and_then(|b| b.try_into().ok())
        .map(u16::from_le_bytes)
        .ok_or_else(|| invalid("zip record is cut short"))
}

fn u32_at(data: &[u8], at: usize) -> io::Result<u32> {
    data.get(at..at + 4)
        .and_then(|b| b.try_into().ok())
        .map(u32::from_le_bytes)
        .ok_or_else(|| invalid("zip record is cut short"))
}

fn u64_at(data: &[u8], at: usize) -> io::Result<u64> {
    data.get(at..at + 8)
        .and_then(|b| b.try_into().ok())
        .map(u64::from_le_bytes)
        .ok_or_else(|| invalid("zip record is cut short"))
}

fn read_at(file: &mut File, offset: u64, len: usize) -> io::Result<Vec<u8>> {
    file.seek(SeekFrom::Start(offset))?;
    let mut data = vec![0; len];
    file.read_exact(&mut data)?;
    Ok(data)
}

const EOCD_SIG: u32 = 0x0605_4b50;
const ZIP64_LOCATOR_SIG: u32 = 0x0706_4b50;
const ZIP64_EOCD_SIG: u32 = 0x0606_4b50;
const CENTRAL_SIG: u32 = 0x0201_4b50;
const LOCAL_SIG: u32 = 0x0403_4b50;

/// Where the central directory is: (entry count, size, offset).
fn find_central(file: &mut File, file_len: u64) -> io::Result<(u64, u64, u64)> {
    let tail_len = file_len.min(22 + 0xFFFF + 20);
    let tail_start = file_len - tail_len;
    let tail = read_at(file, tail_start, tail_len as usize)?;
    let mut found = None;
    let mut at = tail.len().saturating_sub(22) as isize;
    while at >= 0 {
        let i = at as usize;
        if u32_at(&tail, i)? == EOCD_SIG {
            let comment = usize::from(u16_at(&tail, i + 20)?);
            if i + 22 + comment <= tail.len() {
                found = Some(i);
                break;
            }
        }
        at -= 1;
    }
    let i = found.ok_or_else(|| invalid("not a zip file (no end-of-central-directory record)"))?;
    let disk = u16_at(&tail, i + 4)?;
    let central_disk = u16_at(&tail, i + 6)?;
    let mut count = u64::from(u16_at(&tail, i + 10)?);
    let mut size = u64::from(u32_at(&tail, i + 12)?);
    let mut offset = u64::from(u32_at(&tail, i + 16)?);
    let eocd_pos = tail_start + i as u64;
    let has_locator = i >= 20 && u32_at(&tail, i - 20)? == ZIP64_LOCATOR_SIG;
    if has_locator {
        let locator = &tail[i - 20..i];
        let zip64_pos = u64_at(locator, 8)?;
        if u32_at(locator, 4)? != 0 || u32_at(locator, 16)? > 1 {
            return Err(invalid("split zip archives are not supported"));
        }
        if zip64_pos.checked_add(56).is_none_or(|end| end > eocd_pos) {
            return Err(invalid("ZIP64 end record lies outside the file"));
        }
        let record = read_at(file, zip64_pos, 56)?;
        if u32_at(&record, 0)? != ZIP64_EOCD_SIG {
            return Err(invalid("ZIP64 end record is missing"));
        }
        if u32_at(&record, 16)? != 0 || u32_at(&record, 20)? != 0 {
            return Err(invalid("split zip archives are not supported"));
        }
        count = u64_at(&record, 32)?;
        size = u64_at(&record, 40)?;
        offset = u64_at(&record, 48)?;
    } else {
        if disk != 0 || central_disk != 0 {
            return Err(invalid("split zip archives are not supported"));
        }
        if count == 0xFFFF || size == 0xFFFF_FFFF || offset == 0xFFFF_FFFF {
            return Err(invalid("ZIP64 archive without its locator record"));
        }
    }
    if size > MAX_CENTRAL {
        return Err(invalid("zip central directory is larger than 64 MiB"));
    }
    if count > MAX_ENTRIES as u64 {
        return Err(invalid(format!(
            "zip lists more than {MAX_ENTRIES} entries"
        )));
    }
    if offset.checked_add(size).is_none_or(|end| end > eocd_pos) {
        return Err(invalid("zip central directory lies outside the file"));
    }
    Ok((count, size, offset))
}

/// A member name as served: backslashes from old Windows tools become forward
/// slashes; absolute names and `..` refuse the archive.
fn zip_name(raw: &[u8], utf8: bool) -> io::Result<(String, bool)> {
    let text = match std::str::from_utf8(raw) {
        Ok(text) => text.to_owned(),
        Err(_) if utf8 => return Err(invalid("zip member name is not valid UTF-8")),
        // CP437 names outside ASCII are not addressable from mod.toml anyway.
        Err(_) => String::from_utf8_lossy(raw).into_owned(),
    };
    let text = text.replace('\\', "/");
    let is_dir = text.ends_with('/');
    if text.starts_with('/') || text.contains(':') || text.split('/').any(|p| p == "..") {
        return Err(invalid(format!("zip member `{text}` has an unsafe path")));
    }
    let normal: Vec<&str> = text
        .split('/')
        .filter(|p| !p.is_empty() && *p != ".")
        .collect();
    Ok((normal.join("/"), is_dir))
}

impl ZipPackage {
    pub fn open(path: &Path) -> io::Result<Self> {
        let mut file = File::open(path)?;
        let file_len = file.metadata()?.len();
        let (count, size, offset) = find_central(&mut file, file_len)?;
        let central = read_at(&mut file, offset, size as usize)?;

        let mut all = BTreeMap::new();
        let mut dirs = std::collections::BTreeSet::new();
        let mut at = 0usize;
        for _ in 0..count {
            if u32_at(&central, at)? != CENTRAL_SIG {
                return Err(invalid("zip central directory is damaged"));
            }
            let flags = u16_at(&central, at + 8)?;
            let method = u16_at(&central, at + 10)?;
            let crc = u32_at(&central, at + 16)?;
            let mut compressed = u64::from(u32_at(&central, at + 20)?);
            let mut size = u64::from(u32_at(&central, at + 24)?);
            let name_len = usize::from(u16_at(&central, at + 28)?);
            let extra_len = usize::from(u16_at(&central, at + 30)?);
            let comment_len = usize::from(u16_at(&central, at + 32)?);
            let disk = u16_at(&central, at + 34)?;
            let mut local_offset = u64::from(u32_at(&central, at + 42)?);
            let name_start = at + 46;
            let extra_start = name_start + name_len;
            let end = extra_start + extra_len + comment_len;
            let raw_name = central
                .get(name_start..extra_start)
                .ok_or_else(|| invalid("zip central directory is cut short"))?;
            let extra = central
                .get(extra_start..extra_start + extra_len)
                .ok_or_else(|| invalid("zip central directory is cut short"))?;
            if end > central.len() {
                return Err(invalid("zip central directory is cut short"));
            }
            // ZIP64 extended information: present fields follow in this order.
            let mut wide_disk = u32::from(disk);
            if compressed == 0xFFFF_FFFF
                || size == 0xFFFF_FFFF
                || local_offset == 0xFFFF_FFFF
                || disk == 0xFFFF
            {
                let mut e = 0;
                let mut zip64 = None;
                while e + 4 <= extra.len() {
                    let id = u16_at(extra, e)?;
                    let len = usize::from(u16_at(extra, e + 2)?);
                    let body = extra
                        .get(e + 4..e + 4 + len)
                        .ok_or_else(|| invalid("zip extra field is cut short"))?;
                    if id == 0x0001 {
                        zip64 = Some(body);
                        break;
                    }
                    e += 4 + len;
                }
                let body = zip64.ok_or_else(|| invalid("ZIP64 sizes are missing"))?;
                let mut p = 0;
                if size == 0xFFFF_FFFF {
                    size = u64_at(body, p)?;
                    p += 8;
                }
                if compressed == 0xFFFF_FFFF {
                    compressed = u64_at(body, p)?;
                    p += 8;
                }
                if local_offset == 0xFFFF_FFFF {
                    local_offset = u64_at(body, p)?;
                    p += 8;
                }
                if disk == 0xFFFF {
                    wide_disk = u32_at(body, p)?;
                }
            }
            if wide_disk != 0 {
                return Err(invalid("split zip archives are not supported"));
            }
            let (name, is_dir) = zip_name(raw_name, flags & 0x0800 != 0)?;
            at = end;
            if name.is_empty() {
                continue;
            }
            if is_dir {
                dirs.insert(name);
                continue;
            }
            let entry = ZipEntry {
                method,
                encrypted: flags & 0x0001 != 0 || flags & 0x0040 != 0 || method == 99,
                crc,
                compressed,
                size,
                local_offset,
            };
            if all.insert(name.clone(), entry).is_some() {
                return Err(invalid(format!("zip member `{name}` appears twice")));
            }
        }

        // Find the manifest: at the root, or in the single top-level folder.
        let prefix = if all.contains_key(MANIFEST_NAME) {
            String::new()
        } else {
            let mut tops = std::collections::BTreeSet::new();
            for name in all.keys().chain(dirs.iter()) {
                let top = name.split('/').next().unwrap_or(name);
                if !is_junk(top) {
                    tops.insert(top.to_owned());
                }
            }
            match tops.iter().next() {
                Some(top)
                    if tops.len() == 1 && all.contains_key(&format!("{top}/{MANIFEST_NAME}")) =>
                {
                    format!("{top}/")
                }
                _ => {
                    return Err(not_found(format!(
                        "no {MANIFEST_NAME} at the top of the zip or inside its single top-level folder"
                    )));
                }
            }
        };
        let entries = all
            .into_iter()
            .filter_map(|(name, entry)| Some((name.strip_prefix(&prefix)?.to_owned(), entry)))
            .collect();
        Ok(Self {
            path: path.to_path_buf(),
            entries,
        })
    }

    /// The zip file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// A stored member served in place; `None` for a deflated one.
    fn stream(&self, name: &str) -> io::Result<Option<StreamedFile>> {
        let entry = self
            .entries
            .get(name)
            .ok_or_else(|| not_found(format!("`{name}` is not in the mod")))?;
        if entry.encrypted {
            return Err(invalid(format!(
                "`{name}` is encrypted; encrypted zips are not supported"
            )));
        }
        if entry.method == 8 {
            return Ok(None);
        }
        if entry.method != 0 {
            return Err(invalid(format!(
                "`{name}` uses zip compression method {}; only stored (0) and deflate (8) are supported",
                entry.method
            )));
        }
        if entry.size > MAX_MEMBER {
            return Err(invalid(format!(
                "`{name}` is larger than {} MiB",
                MAX_MEMBER >> 20
            )));
        }
        if entry.compressed != entry.size {
            return Err(invalid(format!("`{name}`: stored sizes disagree")));
        }
        let mut file = File::open(&self.path)?;
        let metadata = file.metadata()?;
        let file_len = metadata.len();
        let header = read_at(&mut file, entry.local_offset, 30)
            .map_err(|_| invalid(format!("`{name}`: local header lies outside the file")))?;
        if u32_at(&header, 0)? != LOCAL_SIG {
            return Err(invalid(format!("`{name}`: local header is missing")));
        }
        let start = entry.local_offset
            + 30
            + u64::from(u16_at(&header, 26)?)
            + u64::from(u16_at(&header, 28)?);
        if start
            .checked_add(entry.size)
            .is_none_or(|end| end > file_len)
        {
            return Err(invalid(format!(
                "`{name}`: data runs past the end of the zip"
            )));
        }
        let mut stamp = b"zip".to_vec();
        stamp.extend_from_slice(&entry.crc.to_le_bytes());
        stamp.extend_from_slice(&entry.size.to_le_bytes());
        Ok(Some(StreamedFile {
            name: name.to_owned(),
            path: self.path.clone(),
            start,
            len: entry.size,
            file_len,
            modified: metadata.modified().ok(),
            stamp,
        }))
    }

    /// Read a member by its normalised name relative to the manifest.
    pub fn read(&self, name: &str) -> io::Result<Vec<u8>> {
        let entry = self
            .entries
            .get(name)
            .ok_or_else(|| not_found(format!("`{name}` is not in the mod")))?;
        if entry.encrypted {
            return Err(invalid(format!(
                "`{name}` is encrypted; encrypted zips are not supported"
            )));
        }
        if entry.method != 0 && entry.method != 8 {
            return Err(invalid(format!(
                "`{name}` uses zip compression method {}; only stored (0) and deflate (8) are supported",
                entry.method
            )));
        }
        if entry.size > MAX_MEMBER || entry.compressed > MAX_MEMBER {
            return Err(invalid(format!(
                "`{name}` is larger than {} MiB",
                MAX_MEMBER >> 20
            )));
        }
        if entry.method == 0 && entry.compressed != entry.size {
            return Err(invalid(format!("`{name}`: stored sizes disagree")));
        }
        let mut file = File::open(&self.path)?;
        let file_len = file.metadata()?.len();
        let header = read_at(&mut file, entry.local_offset, 30)
            .map_err(|_| invalid(format!("`{name}`: local header lies outside the file")))?;
        if u32_at(&header, 0)? != LOCAL_SIG {
            return Err(invalid(format!("`{name}`: local header is missing")));
        }
        let data_start = entry.local_offset
            + 30
            + u64::from(u16_at(&header, 26)?)
            + u64::from(u16_at(&header, 28)?);
        if data_start
            .checked_add(entry.compressed)
            .is_none_or(|end| end > file_len)
        {
            return Err(invalid(format!(
                "`{name}`: data runs past the end of the zip"
            )));
        }
        let compressed = read_at(&mut file, data_start, entry.compressed as usize)?;
        let data = if entry.method == 0 {
            compressed
        } else {
            let mut out = Vec::with_capacity(entry.size as usize);
            flate2::read::DeflateDecoder::new(compressed.as_slice())
                .take(entry.size + 1)
                .read_to_end(&mut out)
                .map_err(|e| invalid(format!("`{name}`: deflate data is damaged ({e})")))?;
            if out.len() as u64 != entry.size {
                return Err(invalid(format!(
                    "`{name}`: unpacked to {} bytes, the zip says {}",
                    out.len(),
                    entry.size
                )));
            }
            out
        };
        if crc32(&data) != entry.crc {
            return Err(invalid(format!("`{name}`: CRC-32 mismatch (damaged zip)")));
        }
        Ok(data)
    }
}
