//! Preparation-owned item table; no source access during record lookup.
use lycoris_formats::{
    datacenter::parameter_file, item_parameters::ItemParameters, revision::SourceRevision, slz,
    source::AssetSource,
};
use std::io;

pub struct PreparedItemParameters {
    pub revision: SourceRevision,
    bytes: Vec<u8>,
}

impl PreparedItemParameters {
    pub fn load(
        source: &dyn AssetSource,
        read_limit: usize,
        output_limit: usize,
        record_limit: usize,
    ) -> io::Result<Self> {
        let revision = source.revision()?;
        let file =
            parameter_file(5).ok_or_else(|| io::Error::other("item parameter kind missing"))?;
        let size = source.size(file)?;
        if size > read_limit as u64 {
            return Err(io::Error::new(
                io::ErrorKind::OutOfMemory,
                "item parameter source budget exceeded",
            ));
        }
        let raw = source.read_range(file, 0, size)?;
        if raw.len() as u64 != size {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "item parameter source short read",
            ));
        }
        let bytes = if raw.starts_with(b"SLZ") {
            let header = slz::Header::parse(&raw)?;
            let end = 16usize
                .checked_add(header.compressed_size as usize)
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        "item compressed extent overflow",
                    )
                })?;
            let payload = raw.get(16..end).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "item compressed payload truncated",
                )
            })?;
            slz::decode_payload(payload, header.mode, header.raw_size as usize, output_limit)?
        } else {
            if raw.len() > output_limit {
                return Err(io::Error::new(
                    io::ErrorKind::OutOfMemory,
                    "item parameter output budget exceeded",
                ));
            }
            raw
        };
        ItemParameters::parse(&bytes, record_limit)?;
        source.validate_revision(&revision)?;
        Ok(Self { revision, bytes })
    }
    pub fn table(&self) -> io::Result<ItemParameters<'_>> {
        ItemParameters::parse(&self.bytes, self.bytes.len() / 28)
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}
