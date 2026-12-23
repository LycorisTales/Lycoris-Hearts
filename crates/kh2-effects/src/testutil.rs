//! Builds small PDTs for the program tests.

use crate::pdt::{FRAME_ONE, Pdt, PdtHeader, RECORD_END};

pub fn f(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

pub fn i(v: &[i32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

pub fn h(v: &[u16]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

pub struct It {
    pub program: u32,
    pub stride: u16,
    /// (frame number, parameters after the frame word).
    pub recs: Vec<(i32, Vec<u8>)>,
    pub vars: Vec<i32>,
}

pub fn it(program: u32, stride: u16, recs: Vec<(i32, Vec<u8>)>, vars: &[i32]) -> It {
    It {
        program,
        stride,
        recs,
        vars: vars.to_vec(),
    }
}

pub struct Ent {
    pub start: i32,
    pub total: i32,
    pub loop_start: i32,
    pub loop_end: i32,
    pub state: i32,
    pub prio: i16,
    pub items: Vec<It>,
}

/// An entry that starts at once, never dies and never loops.
pub fn ent(state: i32, items: Vec<It>) -> Ent {
    Ent {
        start: 0,
        total: 0x7000_0000,
        loop_start: 0x7000_0000,
        loop_end: 0x7000_0000,
        state,
        prio: 0,
        items,
    }
}

fn put(b: &mut [u8], at: usize, v: &[u8]) {
    b[at..at + v.len()].copy_from_slice(v);
}

pub fn pdt(length_frames: i32, loops: bool, entries: Vec<Ent>) -> Pdt {
    let mut b = vec![0u8; 0x10];
    let mut entry_at = Vec::new();
    for e in &entries {
        entry_at.push(b.len());
        b.resize(b.len() + 0x28 + 16 * e.items.len(), 0);
    }
    let sentinel = b.len();
    b.resize(b.len() + 0x28, 0);
    let progs_at = b.len();
    let mut ids: Vec<u32> = entries
        .iter()
        .flat_map(|e| e.items.iter().map(|i| i.program))
        .collect();
    ids.dedup();
    b.extend((ids.len() as u32).to_le_bytes());
    ids.iter().for_each(|p| b.extend(p.to_le_bytes()));
    let eoffs_at = b.len();
    b.extend((entries.len() as u32).to_le_bytes());
    entry_at
        .iter()
        .for_each(|&o| b.extend((o as u32).to_le_bytes()));

    for (k, e) in entries.iter().enumerate() {
        let a = entry_at[k];
        let next = entry_at.get(k + 1).copied().unwrap_or(sentinel) as u32;
        put(&mut b, a, &next.to_le_bytes());
        put(&mut b, a + 0x10, &e.start.to_le_bytes());
        put(&mut b, a + 0x14, &e.total.to_le_bytes());
        put(&mut b, a + 0x18, &e.loop_start.to_le_bytes());
        put(&mut b, a + 0x1c, &e.loop_end.to_le_bytes());
        put(&mut b, a + 0x20, &(0xa0 + e.state).to_le_bytes());
        put(&mut b, a + 0x24, &e.prio.to_le_bytes());
        put(&mut b, a + 0x26, &(e.items.len() as i16).to_le_bytes());
        for (n, item) in e.items.iter().enumerate() {
            let s = item.stride as usize;
            let rec_at = b.len();
            for (frame, data) in &item.recs {
                let mut r = vec![0u8; s];
                put(&mut r, 0, &(frame * FRAME_ONE).to_le_bytes());
                put(&mut r, 4, data);
                b.extend(r);
            }
            let mut end = vec![0u8; s.max(4)];
            put(&mut end, 0, &RECORD_END.to_le_bytes());
            b.extend(end);
            let var_at = b.len();
            item.vars.iter().for_each(|v| b.extend(v.to_le_bytes()));
            let q = a + 0x28 + 16 * n;
            put(&mut b, q, &item.program.to_le_bytes());
            put(&mut b, q + 4, &item.stride.to_le_bytes());
            put(&mut b, q + 6, &(item.recs.len() as u16).to_le_bytes());
            put(&mut b, q + 8, &(rec_at as u32).to_le_bytes());
            put(&mut b, q + 12, &(var_at as u32).to_le_bytes());
        }
    }
    put(&mut b, 0, &(length_frames * FRAME_ONE).to_le_bytes());
    put(&mut b, 4, &(loops as u32).to_le_bytes());
    put(&mut b, 8, &(progs_at as u32).to_le_bytes());
    put(&mut b, 12, &(eoffs_at as u32).to_le_bytes());
    let mut d = vec![0u8; PdtHeader::SIZE];
    d.extend(b);
    Pdt::parse(&d).expect("built PDT parses")
}
