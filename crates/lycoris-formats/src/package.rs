//! Structural package inventory. Presence of a tag does not imply renderer support.
use crate::chain;
use std::{collections::BTreeMap, io};
#[derive(Debug)]
pub struct Inventory {
    pub bytes: usize,
    pub segments: usize,
    pub fss_nodes: usize,
    pub geometry_records: usize,
    pub vif_commands: BTreeMap<u8, usize>,
    pub colour_states: BTreeMap<crate::vif::Registers, usize>,
    pub outgoing_states: BTreeMap<crate::vif::Registers, usize>,
    pub draw_states: BTreeMap<crate::vif::Registers, usize>,
    pub texture_kinds: BTreeMap<i16, usize>,
    pub decoded_texture_assets: usize,
    pub unresolved_texture_assets: BTreeMap<String, usize>,
    pub tags: BTreeMap<[u8; 4], usize>,
}
impl Inventory {
    pub fn read(data: &[u8], limit: usize) -> io::Result<Self> {
        Self::read_with_texa(data, limit, None)
    }
    pub fn read_with_texa(
        data: &[u8],
        limit: usize,
        texa: Option<crate::gs::Texa>,
    ) -> io::Result<Self> {
        let segments = chain::segments(data, limit)?;
        let mut tags = BTreeMap::new();
        let mut fss_nodes = 0;
        let mut geometry_records = 0;
        let mut vif_commands = BTreeMap::new();
        let mut colour_states = BTreeMap::new();
        let mut outgoing_states = BTreeMap::new();
        let mut draw_states = BTreeMap::new();
        let mut texture_kinds = BTreeMap::new();
        let mut decoded_texture_assets = 0;
        let mut unresolved_texture_assets = BTreeMap::new();
        for segment in &segments {
            if &segment.magic == b"FPS\0" {
                for entry in crate::texture::entries(data, segment, 65536)? {
                    *texture_kinds.entry(entry.kind).or_insert(0) += 1;
                    if let crate::texture::ImageReference::ClutHeader { package_offset } =
                        entry.image
                    {
                        let start = package_offset
                            .checked_sub(16)
                            .ok_or_else(|| io::Error::other("FIS reference underflow"))?;
                        let image = crate::fis::parse(data, start, 16 * 1024 * 1024)?;
                        image.validate_pixel_size()?;
                        if matches!(image.psm, 0x13 | 0x14) {
                            image.indices(data, 4 * 1024 * 1024, 4 * 1024 * 1024)?;
                            image.palettes_from_upload(data, 32)?;
                        }
                        crate::fis::validate_upload(
                            data,
                            image.image_packet_offset,
                            image.pixels.len(),
                        )?;
                        if let Some(offset) = image.clut_packet_offset {
                            crate::fis::validate_upload(data, offset, image.palette_storage.len())?;
                        }
                    }
                }
                let records = crate::fps::records(segment, 65536)?;
                let prepared = crate::model::prepare(
                    segment,
                    crate::fps::POSITION_DIVISOR,
                    crate::fps::Record::polygon_vif_profile(),
                    crate::model::Limits {
                        records: 65536,
                        vertices: 4 * 1024 * 1024,
                        triangles: 4 * 1024 * 1024,
                    },
                )?;
                if prepared.meshes.len() != records.len() {
                    return Err(io::Error::other(
                        "prepared mesh count differs from FPS records",
                    ));
                }
                let texture_entries = crate::texture::entries(data, segment, 65536)?;
                let textures = prepared.decode_textures_with_texa(
                    data,
                    &texture_entries,
                    crate::model::TextureLimits {
                        image_bytes: 16 * 1024 * 1024,
                        total_pixels: 16 * 1024 * 1024,
                        vram_bytes: 4 * 1024 * 1024,
                    },
                    texa,
                )?;
                for asset in textures.assets {
                    match asset.decoded {
                        Ok(_) => decoded_texture_assets += 1,
                        Err(error) => *unresolved_texture_assets.entry(error).or_insert(0) += 1,
                    }
                }
                for record in records {
                    if let Some(state) = record.draw_vif_state(segment.data)? {
                        *draw_states.entry(state).or_insert(0) += 1;
                    }
                    let outgoing = record.outgoing_vif_state(segment.data, Default::default())?;
                    *outgoing_states.entry(outgoing).or_insert(0) += 1;
                    // Geometry and carried VIF state were retained by prepare above.
                    // External DMA packets remain separate evidence.
                    geometry_records += 1;
                    let mut packets = Vec::new();
                    for address in record.packets {
                        let packet = match address {
                            Some(address) => crate::vif::unpack(segment.data, address)?,
                            None => None,
                        };
                        if let Some(p) = &packet {
                            *vif_commands.entry(p.command).or_insert(0) += 1;
                        }
                        packets.push(packet);
                    }
                    let position = packets[0].as_ref().ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::InvalidData,
                            "geometry record has no position UNPACK",
                        )
                    })?;
                    if packets[3].as_ref().is_some_and(|p| p.masked) {
                        let target = record.packets[3]
                            .ok_or_else(|| io::Error::other("missing colour address"))?;
                        let state = crate::vif::registers_before(
                            segment.data,
                            record.offset,
                            target,
                            65536,
                        )?;
                        *colour_states.entry(state).or_insert(0) += 1;
                    }
                    if let Some(strips) = &packets[4] {
                        let mut sum = 0i64;
                        for vector in 0..strips.count {
                            for component in 0..strips.components {
                                let length = strips.integer(vector, component)?;
                                if length < 0 {
                                    return Err(io::Error::new(
                                        io::ErrorKind::InvalidData,
                                        "negative strip length",
                                    ));
                                }
                                sum += length;
                            }
                        }
                        if sum != position.count as i64 {
                            return Err(io::Error::new(
                                io::ErrorKind::InvalidData,
                                format!(
                                    "strip sum {sum} differs from {} positions at FPS +{:#x}",
                                    position.count, record.offset
                                ),
                            ));
                        }
                    }
                }
            }
            *tags.entry(segment.magic).or_insert(0) += 1;
            if &segment.magic == b"FSS\0" {
                let tree = crate::ssf::parse(segment, 65536, 65536)?;
                tree.hierarchy()?;
                fss_nodes += tree.nodes.len();
            }
        }
        Ok(Self {
            bytes: data.len(),
            segments: segments.len(),
            fss_nodes,
            geometry_records,
            vif_commands,
            colour_states,
            outgoing_states,
            draw_states,
            texture_kinds,
            decoded_texture_assets,
            unresolved_texture_assets,
            tags,
        })
    }
    pub fn count(&self, tag: &[u8; 4]) -> usize {
        self.tags.get(tag).copied().unwrap_or(0)
    }
}
