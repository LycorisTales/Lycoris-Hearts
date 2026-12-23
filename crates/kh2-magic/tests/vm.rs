//! The interpreter on small hand-built scripts.

mod common;

use common::{CASTER, Mock};
use kh2_magic::Machine;

/// A script with `work` bytes of work and entries 20/21 at the given code
/// words; returns its bytes.
fn script(work: u32, entries: &[(u32, &[u16])]) -> Vec<u8> {
    let mut b = vec![0u8; 16];
    for v in [work, 256, 256] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    let table_end = 0x1c + 8 * (entries.len() + 1);
    let mut code: Vec<u16> = Vec::new();
    let first = ((table_end - 0x10) / 2) as u32;
    for (key, words) in entries {
        b.extend_from_slice(&key.to_le_bytes());
        b.extend_from_slice(&(first + code.len() as u32).to_le_bytes());
        code.extend_from_slice(words);
    }
    b.extend_from_slice(&[0; 8]);
    for w in code {
        b.extend_from_slice(&w.to_le_bytes());
    }
    b
}

fn imm(v: i32) -> [u16; 3] {
    [0, v as u16, (v as u32 >> 16) as u16]
}

fn tiers() -> Vec<u8> {
    let mut t = vec![];
    t.extend_from_slice(&1u32.to_le_bytes());
    t.extend_from_slice(&8u32.to_le_bytes());
    t.extend_from_slice(&[0; 124]);
    t
}

/// pop/push with base 1 (work) and 0 (frame).
const POP_WORK: u16 = 1 | (1 << 6);
const POP_FRAME: u16 = 1;
const WAIT: u16 = 9;
const RET: u16 = 9 | (2 << 6);
const DROP: u16 = 9 | (3 << 6);
const ADD: u16 = 6;

fn machine(entries: &[(u32, &[u16])]) -> Machine {
    let bytes = script(48, entries);
    let scripts = [Some(bytes.as_slice()), None, None, None, None, None];
    Machine::new(&scripts, &tiers()).unwrap()
}

#[test]
fn entry_20_takes_its_arguments_and_waits_for_21() {
    // Entry 20: drop the four arguments, store 5 + 7 in work+16, then wait
    // forever; entry 21 stores 9 in work+20 and returns (the script ends).
    let mut e20 = vec![DROP, DROP, DROP, DROP];
    e20.extend(imm(5));
    e20.extend(imm(7));
    e20.extend([ADD, POP_WORK, 16, WAIT, 7, (-3i16) as u16]);
    let mut e21: Vec<u16> = imm(9).to_vec();
    e21.extend([POP_WORK, 20, RET]);
    let mut m = machine(&[(20, &e20), (21, &e21)]);
    let mut host = Mock::new();
    let id = m.cast(0, CASTER, 7, 0).unwrap();
    assert_eq!(m.run(&mut host), 0);
    assert!(m.running(id));
    let work = m.list[0].process.work;
    assert_eq!(m.world.memory.word(work + 16), Some(12));
    m.run(&mut host);
    assert!(m.running(id), "still waiting");
    assert!(m.fire(id));
    m.run(&mut host);
    assert_eq!(
        m.world.memory.word(work + 20),
        None,
        "work freed with the script"
    );
    assert!(!m.running(id));
}

#[test]
fn calls_return_and_jumps_branch() {
    // Entry 20 pops its args into the frame, calls a function that adds
    // its two arguments, stores the result, then ends.
    let mut e20 = vec![POP_FRAME, 0, POP_FRAME, 4, POP_FRAME, 8, POP_FRAME, 12];
    e20.extend(imm(30));
    e20.extend(imm(12));
    // call(argc 4) to the function 4 words on.
    e20.extend([8 | (4 << 6), 5, POP_WORK, 0, WAIT, 7, (-3i16) as u16]);
    // The function: pop b, a into its frame, push a + b, return.
    e20.extend([POP_FRAME, 0, POP_FRAME, 4, 0x30, 4, 0x30, 0, ADD, RET]);
    let mut m = machine(&[(20, &e20)]);
    let mut host = Mock::new();
    m.cast(0, CASTER, 0, 0).unwrap();
    let work = m.list[0].process.work;
    m.run(&mut host);
    assert_eq!(m.world.memory.word(work), Some(42));
    assert!(m.running(1));
}

#[test]
fn traps_add_vectors_into_their_own_result() {
    // Two vectors in work, added by trap 0:4, the result copied to work+32.
    let mut e20 = vec![DROP, DROP, DROP, DROP];
    for (i, v) in [1.0f32, 2.0, 3.0, 1.0, 10.0, 20.0, 30.0, 0.0]
        .iter()
        .enumerate()
    {
        let bits = v.to_bits() as i32;
        e20.extend(imm(bits));
        e20.extend([POP_WORK, (i * 4) as u16]);
    }
    // pushaddr wp+0, pushaddr wp+16, trap 0:4, memcpy 16 to wp+32.
    e20.extend([0x20 | (1 << 6), 0, 0x20 | (1 << 6), 16, 10, 4]);
    e20.extend([2 | (1 << 6), 16, 32, WAIT, 7, (-3i16) as u16]);
    let mut m = machine(&[(20, &e20)]);
    let mut host = Mock::new();
    m.cast(0, CASTER, 0, 0).unwrap();
    let work = m.list[0].process.work;
    m.run(&mut host);
    assert_eq!(
        m.world.memory.vec4(work + 32),
        Some([11.0, 22.0, 33.0, 1.0])
    );
}
