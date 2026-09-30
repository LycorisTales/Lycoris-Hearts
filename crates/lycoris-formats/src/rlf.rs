//! Bounded on-disc RLF2 group directory. No pointer relocation or scene writes.
use crate::reader::Reader;
use std::io;

#[derive(Debug)]
pub struct Group<'a> {
    pub offset: usize,
    pub flags: u16,
    pub id: u8,
    pub header: &'a [u8],
    pub triangles: &'a [u8],
    pub edges: &'a [u8],
}

#[derive(Debug)]
pub struct Landscape<'a> {
    pub groups: Vec<Group<'a>>,
    pub vertices: &'a [u8],
    /// Preserved for separate stand-table decoding; absent when offset is zero.
    pub stand_table: Option<&'a [u8]>,
    pub source: &'a [u8],
}

pub fn parse(data: &[u8], max_groups: usize, max_triangles: usize) -> io::Result<Landscape<'_>> {
    let invalid = |message| io::Error::new(io::ErrorKind::InvalidData, message);
    let reader = Reader::new(data);
    let header = reader.bytes(0, 16).map_err(io::Error::other)?;
    if &header[..4] != b"RLF2" {
        return Err(invalid("not an RLF2 landscape"));
    }
    let count = usize::from(header[4]);
    if count > max_groups {
        return Err(invalid("RLF group budget exceeded"));
    }
    let vertex_count = usize::from(reader.u16(6).map_err(io::Error::other)?);
    let vertex_offset = reader.u32(8).map_err(io::Error::other)? as usize;
    let stand_offset = reader.u32(12).map_err(io::Error::other)? as usize;
    let vertex_bytes = vertex_count * 16;
    let vertices = reader
        .bytes(vertex_offset, vertex_bytes)
        .map_err(io::Error::other)?;
    let end = vertex_offset
        .checked_add(vertex_bytes)
        .ok_or_else(|| invalid("RLF vertex overflow"))?;
    let stand_table = if stand_offset == 0 {
        None
    } else {
        if stand_offset < end || stand_offset > data.len() {
            return Err(invalid("RLF stand table overlaps vertices or exceeds file"));
        }
        Some(&data[stand_offset..])
    };
    let mut groups = Vec::new();
    groups.try_reserve_exact(count).map_err(io::Error::other)?;
    let mut cursor = 16usize;
    let mut total = 0usize;
    for _ in 0..count {
        let group_header = reader.bytes(cursor, 48).map_err(io::Error::other)?;
        let group = Reader::new(group_header);
        let flags = group.u16(0).map_err(io::Error::other)?;
        let triangles_count = usize::from(group.u16(4).map_err(io::Error::other)?);
        let edges_count = usize::from(group.u16(6).map_err(io::Error::other)?);
        total += triangles_count;
        if total > max_triangles {
            return Err(invalid("RLF triangle budget exceeded"));
        }
        let size = 48 + triangles_count * 12 + edges_count * 4;
        let bytes = reader.bytes(cursor, size).map_err(io::Error::other)?;
        let triangles = &bytes[48..48 + triangles_count * 12];
        for triangle in triangles.as_chunks::<12>().0 {
            let triangle = Reader::new(triangle);
            // Fourth index is an auxiliary vertex only for normal groups.
            for lane in 0..if flags & 7 == 0 { 4 } else { 3 } {
                if usize::from(triangle.u16(lane * 2).map_err(io::Error::other)?) >= vertex_count {
                    return Err(invalid("RLF triangle vertex out of bounds"));
                }
            }
        }
        groups.push(Group {
            offset: cursor,
            flags,
            id: group_header[2],
            header: group_header,
            triangles,
            edges: &bytes[48 + triangles_count * 12..],
        });
        cursor += size;
    }
    if cursor > vertex_offset {
        return Err(invalid("RLF groups overlap vertex array"));
    }
    Ok(Landscape {
        groups,
        vertices,
        stand_table,
        source: data,
    })
}
