//! Preparation-owned map archive; attaching its resources is a separate phase.
use lycoris_formats::{
    datacenter::{MapFile, map_file},
    kods::Kods,
    revision::SourceRevision,
    source::AssetSource,
};
use std::io;

/// Segments a background SAF's chain may hold.
const SAF_SEGMENT_LIMIT: usize = 65_536;

pub struct PreparedMapArchive {
    pub map: u32,
    pub file: MapFile,
    /// The source revision this archive was bracketed by, when it was read at a
    /// preparation boundary. [`PreparedMapArchive::load_in_session`] leaves it
    /// `None`: a session read carries the revision its provider already took
    /// once, and re-taking it is what this type must never make a caller pay
    /// for inside a Run.
    pub revision: Option<SourceRevision>,
    bytes: Vec<u8>,
    attachments: [Option<usize>; 9],
}

impl PreparedMapArchive {
    /// Read the archive at a **preparation boundary**, bracketed by the
    /// source's metadata revision so a source that changed under the read is
    /// refused.
    ///
    /// `AssetSource::revision` is `O(files)` on a folder source — it
    /// re-enumerates the game folder and captures every file's metadata — and
    /// `AssetSource::validate_revision`'s default implementation takes it a
    /// second time, so one call here is **two** full enumerations. That is the
    /// price of a preparation boundary and it must never be paid on a
    /// simulation or audio path: `lycoris_formats::revision`'s own module
    /// documentation says these are "preparation-boundary metadata revisions,
    /// never invoked from simulation/audio", and `FolderSource` repeats it.
    /// A caller already inside a session takes
    /// [`PreparedMapArchive::load_in_session`] instead.
    pub fn load(source: &dyn AssetSource, map: u32, byte_limit: usize) -> io::Result<Option<Self>> {
        let revision = source.revision()?;
        let Some(file) = map_file(source, map)? else {
            source.validate_revision(&revision)?;
            return Ok(None);
        };
        let archive = Self::read(source, map, file, byte_limit)?;
        source.validate_revision(&revision)?;
        Ok(Some(Self {
            revision: Some(revision),
            ..archive
        }))
    }

    /// Read the archive **inside an open session**, without taking the source
    /// revision.
    ///
    /// The session's identity is established once, by `SourceAssets::open`,
    /// and stamped into `lycoris_engine::session::PreparedIdentity`; a read
    /// made under that identity does not re-establish it. This is the same
    /// rule `lycoris-session-assets`' field-motion cache already follows, and
    /// it is what keeps a map-owned read off the two 3,119-file enumerations
    /// [`PreparedMapArchive::load`] performs.
    pub fn load_in_session(
        source: &dyn AssetSource,
        map: u32,
        byte_limit: usize,
    ) -> io::Result<Option<Self>> {
        let Some(file) = map_file(source, map)? else {
            return Ok(None);
        };
        Self::read(source, map, file, byte_limit).map(Some)
    }

    fn read(
        source: &dyn AssetSource,
        map: u32,
        file: MapFile,
        byte_limit: usize,
    ) -> io::Result<Self> {
        if file.bytes > byte_limit as u64 {
            return Err(io::Error::new(
                io::ErrorKind::OutOfMemory,
                "map archive exceeds byte budget",
            ));
        }
        let bytes = source.read_range(file.disk, 0, file.bytes)?;
        if bytes.len() as u64 != file.bytes {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "map archive short read",
            ));
        }
        let archive = Kods::parse(&bytes, 0)?;
        let mut attachments = [None; 9];
        for (index, attachment) in attachments.iter_mut().enumerate() {
            let slot = index + 1;
            if slot < archive.count {
                // GetKodsAddress (USA 0x304DD0) resolves each slot on its own:
                // one pointing past the archive (a modded one, say) has no
                // bytes here and stays absent without failing the others.
                *attachment = archive.internal_address(slot).ok().flatten();
            }
        }
        Ok(Self {
            map,
            file,
            revision: None,
            bytes,
            attachments,
        })
    }

    pub fn attachments(&self) -> &[Option<usize>; 9] {
        &self.attachments
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Decode block0 of one attachment slot (1..=9), or `None` when the archive
    /// has no such slot. A caller that needs two slots must not pay for nine,
    /// and a slot that is not an SLZ block fails on its own rather than
    /// stopping the whole archive.
    pub fn decode_attachment(
        &self,
        slot: usize,
        output_limit: usize,
    ) -> io::Result<Option<Vec<u8>>> {
        use lycoris_formats::{reader::Reader, slz};
        let Some(offset) = slot
            .checked_sub(1)
            .and_then(|index| self.attachments.get(index))
            .copied()
            .flatten()
        else {
            return Ok(None);
        };
        let decode = || -> io::Result<Vec<u8>> {
            let tail = self
                .bytes
                .get(offset..)
                .ok_or_else(|| io::Error::other("map attachment outside owner"))?;
            let header = slz::Header::parse(tail)?;
            if header.raw_size as usize > output_limit {
                return Err(io::Error::new(
                    io::ErrorKind::OutOfMemory,
                    "map attachments exceed output budget",
                ));
            }
            let payload = Reader::new(tail)
                .bytes(16, header.compressed_size as usize)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
            let mut scratch = Vec::new();
            let payload = if header.encrypted {
                scratch
                    .try_reserve_exact(payload.len())
                    .map_err(io::Error::other)?;
                scratch.extend_from_slice(payload);
                slz::decrypt(&mut scratch);
                &scratch
            } else {
                payload
            };
            slz::decode_payload(payload, header.mode, header.raw_size as usize, output_limit)
        };
        decode().map(Some).map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("map {} attachment {slot}: {error}", self.map),
            )
        })
    }

    /// Slot 4, the background SAF, when it creates controllers
    /// ([`Self::animation_attaches`]). A SAF CreateControllers refuses fails
    /// the whole map's attach, so nothing ever reads its animation: it is
    /// `None`, as for a map without one.
    pub fn decode_animation(&self, output_limit: usize) -> io::Result<Option<Vec<u8>>> {
        let Some(bytes) = self.decode_attachment(4, output_limit)? else {
            return Ok(None);
        };
        Ok(lycoris_formats::fas::creates_controllers(&bytes, SAF_SEGMENT_LIMIT)?.then_some(bytes))
    }

    /// CBackGround::AttachData_Main 27598C..275A98: a map without slot 4
    /// attaches; one with it attaches only when CSafController::
    /// CreateControllers creates its controllers (an `HFAS` segment of
    /// version 9). Otherwise AttachData_Main returns -1 and SettingMap
    /// (274494) or ChangeMapProcess (271E3C) deletes the slot.
    pub fn animation_attaches(&self, output_limit: usize) -> io::Result<bool> {
        match self.decode_attachment(4, output_limit)? {
            Some(bytes) => lycoris_formats::fas::creates_controllers(&bytes, SAF_SEGMENT_LIMIT),
            None => Ok(true),
        }
    }

    /// Decode block0 of each attachment, in slot order, under one aggregate
    /// output budget. Keep the archive itself for compressed slot9 retention.
    pub fn decode_attachments(&self, output_limit: usize) -> io::Result<[Option<Vec<u8>>; 9]> {
        let mut decoded: [Option<Vec<u8>>; 9] = std::array::from_fn(|_| None);
        let mut remaining = output_limit;
        for (index, slot) in decoded.iter_mut().enumerate() {
            let Some(bytes) = self.decode_attachment(index + 1, remaining)? else {
                continue;
            };
            remaining -= bytes.len();
            *slot = Some(bytes);
        }
        Ok(decoded)
    }
}
