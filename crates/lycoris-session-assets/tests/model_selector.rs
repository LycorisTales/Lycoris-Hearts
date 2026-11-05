use lycoris_core::{DiskIndex, GameBuild};
use lycoris_engine::world::EventAssets;
use lycoris_formats::source::AssetSource;
use lycoris_session_assets::SourceAssets;
use std::io;

/// A `Kods` whose slots are literal first-table words, shift 0, width 4.
fn kods_words(words: &[u32]) -> Vec<u8> {
    let mut bytes = b"Kods".to_vec();
    bytes.extend_from_slice(&(words.len() as u32).to_le_bytes());
    for word in words {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    bytes
}

/// One stored (mode 0) SLZ block that terminates its chain.
fn slz_stored(payload: &[u8]) -> Vec<u8> {
    let mut bytes = b"SLZ\0".to_vec();
    for word in [payload.len() as u32, payload.len() as u32, 0] {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    bytes.extend_from_slice(payload);
    bytes
}

fn chara_attr_block(flags: u8, eye_byte: u8, collision: u32, expressions: u16) -> Vec<u8> {
    let mut block = vec![0u8; 0x8c];
    block[..4].copy_from_slice(b"RCAD");
    block[0x08] = 0x08 | if flags & 0x80 != 0 { 0x10 } else { 0 };
    block[0x09] = flags;
    block[0x0a] = eye_byte;
    block[0x14..0x18].copy_from_slice(&0x8cu32.to_le_bytes());
    block[0x60..0x64].copy_from_slice(&collision.to_le_bytes());

    block.extend_from_slice(&1u16.to_le_bytes());
    block.extend_from_slice(&2u16.to_le_bytes());
    block.extend_from_slice(&expressions.to_le_bytes());
    block
}

/// One kind-0 entry: `Kods` member 0 is the `RCAD` block and member 1 the model
/// chain, which is the `<disk>#0.<entry>/0~0` and `/1~0` pair the provider
/// addresses.
fn model_entry(attr: &[u8], chain: &[u8]) -> Vec<u8> {
    let attr = slz_stored(attr);
    let chain = slz_stored(chain);
    let mut bytes = kods_words(&[0, attr.len() as u32]);
    bytes.extend_from_slice(&attr);
    bytes.extend_from_slice(&chain);
    bytes
}

struct ModelSource {
    index: Vec<u8>,
    entity: Vec<u8>,
    reads: std::rc::Rc<std::cell::Cell<u32>>,
}

impl AssetSource for ModelSource {
    fn indices(&self) -> Vec<DiskIndex> {
        vec![DiskIndex(5), DiskIndex(1207)]
    }
    fn size(&self, disk: DiskIndex) -> io::Result<u64> {
        Ok(match disk.0 {
            5 => self.index.len() as u64,
            1207 => self.entity.len() as u64,
            _ => return Err(io::ErrorKind::NotFound.into()),
        })
    }
    fn read_range(&self, disk: DiskIndex, offset: u64, length: u64) -> io::Result<Vec<u8>> {
        let bytes = match disk.0 {
            5 => &self.index,
            1207 => {
                self.reads.set(self.reads.get() + 1);
                &self.entity
            }
            _ => return Err(io::ErrorKind::NotFound.into()),
        };
        let start = usize::try_from(offset).map_err(io::Error::other)?;
        let end = start
            .checked_add(usize::try_from(length).map_err(io::Error::other)?)
            .ok_or_else(|| io::Error::other("fixture range overflow"))?;
        bytes
            .get(start..end)
            .map(<[u8]>::to_vec)
            .ok_or_else(|| io::Error::other("fixture short read"))
    }
}

fn model_provider() -> io::Result<(SourceAssets, std::rc::Rc<std::cell::Cell<u32>>)> {
    model_provider_with(
        &chara_attr_block(0xa0, 0x05, 2, 7),
        &chara_attr_block(0x20, 0x06, 5, 0),
    )
}

/// Disk 1207 with kind-0 entries 1 and 43, whose `RCAD` blocks are these.
fn model_provider_with(
    first: &[u8],
    second: &[u8],
) -> io::Result<(SourceAssets, std::rc::Rc<std::cell::Cell<u32>>)> {
    let first = model_entry(first, b"first model chain\0");
    let second = model_entry(second, b"second model chain, of another length\0");
    let mut entity = first.clone();
    entity.extend_from_slice(&second);

    // Entry i spans raw[i]..raw[i + 1]; slot 44 is the terminator.
    let mut entry_offsets = [first.len() as u32; 45];
    entry_offsets[0] = 0;
    entry_offsets[1] = 0;
    entry_offsets[44] = entity.len() as u32;
    // Nine kinds and a terminator; kind 0 tiles the whole archive.
    let mut region_offsets = [entity.len() as u32; 10];
    region_offsets[0] = 0;

    let mut pointers = [u32::MAX; 20];
    let header = kods_words(&region_offsets);
    pointers[10] = 0;
    pointers[11] = header.len() as u32;
    let mut group = kods_words(&pointers);
    group.extend(header);
    group.extend(kods_words(&entry_offsets));

    let mut index = kods_words(&[u32::MAX, u32::MAX, 0]);
    index.extend(slz_stored(&group));
    let reads = std::rc::Rc::new(std::cell::Cell::new(0));
    let assets = SourceAssets::new(
        Box::new(ModelSource {
            index,
            entity,
            reads: std::rc::Rc::clone(&reads),
        }),
        GameBuild::Unknown,
    )?;
    Ok((assets, reads))
}

/// The selector is the kind-0 entry index, and every model-tied fact follows
/// it. Keyed by the disk alone, all three answers below were entry 1's.
#[test]
fn a_model_selector_selects_the_kind_zero_entry_and_its_facts() -> io::Result<()> {
    let (mut assets, _) = model_provider()?;
    let disk = DiskIndex(1207);

    let default = assets
        .package_facts_for(disk, None)?
        .ok_or_else(|| io::Error::other("the default entry answered no facts"))?;
    let first = assets
        .package_facts_for(disk, Some(1))?
        .ok_or_else(|| io::Error::other("entry 1 answered no facts"))?;
    let forty_three = assets
        .package_facts_for(disk, Some(43))?
        .ok_or_else(|| io::Error::other("entry 43 answered no facts"))?;

    // `None` is the package's own first non-empty entry, which here is 1.
    assert_eq!(default, first);
    assert_eq!(first.attributes.expressions, 7);
    assert!(first.attributes.face_morph);
    assert!(first.attributes.eye_control);
    assert!(first.attributes.ground_effect);
    // Entry 43 is a different `RCAD` block: no face morph, no eye control and
    // no expressions.
    assert_eq!(forty_three.attributes.expressions, 0);
    assert!(!forty_three.attributes.face_morph);
    assert!(!forty_three.attributes.eye_control);
    assert!(!forty_three.attributes.ground_effect);
    assert!(forty_three.attributes.attach_flag);

    // The head-look and collision half comes out of the same entry.
    let look_first = assets
        .look_facts_for(disk, Some(1))?
        .ok_or_else(|| io::Error::other("entry 1 answered no look record"))?;
    let look_second = assets
        .look_facts_for(disk, Some(43))?
        .ok_or_else(|| io::Error::other("entry 43 answered no look record"))?;
    assert_eq!(
        (look_first.attributes.joints, look_first.collision_attribute),
        (2, 2)
    );
    assert_eq!(
        (
            look_second.attributes.joints,
            look_second.collision_attribute
        ),
        (3, 5)
    );

    assert_eq!(assets.package_facts_for(disk, Some(2))?, None);
    assert_eq!(assets.package_facts_for(disk, Some(200))?, None);
    assert_eq!(assets.look_facts_for(disk, Some(2))?, None);

    // The report says which entry each pair resolved to, and at which address.
    let mut rows = assets.model_packages();
    rows.sort_by_key(|row| (row.disk, row.selector));
    let named: Vec<(u32, Option<u8>, u32, String)> = rows
        .into_iter()
        .map(|row| (row.disk, row.selector, row.entry, row.address))
        .collect();
    assert_eq!(
        named,
        vec![
            (1207, None, 1, "1207#0.1/1~0".to_owned()),
            (1207, Some(1), 1, "1207#0.1/1~0".to_owned()),
            (1207, Some(43), 43, "1207#0.43/1~0".to_owned()),
        ]
    );
    Ok(())
}

/// The caches are keyed by the model: a selector change is a new read, and a
/// repeat of one selector is not.
#[test]
fn model_caches_are_keyed_by_selector_and_never_answer_across_models() -> io::Result<()> {
    let (mut assets, reads) = model_provider()?;
    let disk = DiskIndex(1207);

    let _ = assets.package_facts_for(disk, Some(1))?;
    let after_first = reads.get();
    assert!(after_first > 0, "the first model was read");
    // One model is read at most once, exactly as the disk-keyed cache promised.
    let _ = assets.package_facts_for(disk, Some(1))?;
    let _ = assets.look_facts_for(disk, Some(1))?;
    assert_eq!(reads.get(), after_first);

    // The other model is a different package and *is* read. Answering a model
    // change from the model already held is the defect this keying ends.
    let _ = assets.package_facts_for(disk, Some(43))?;
    let after_second = reads.get();
    assert!(
        after_second > after_first,
        "a model change re-reads: {after_first} -> {after_second}"
    );
    let _ = assets.package_facts_for(disk, Some(43))?;
    assert_eq!(reads.get(), after_second);

    // Both models are retained side by side; neither evicted the other, and the
    // occupancy counter counts models rather than disk files.
    assert_eq!(assets.counts().packages_cached, 2);
    assert_eq!(
        assets
            .package_facts_for(disk, Some(1))?
            .map(|facts| facts.attributes.expressions),
        Some(7)
    );
    Ok(())
}

/// Face facts follow CExpressionControl::Initialize's own gate (USA
/// 2AF5F0..2AF5FC): the entry whose RCAD+0x09 bit 7 names a CHRFM table
/// answers it, and the entry without one answers nothing.
#[test]
fn face_facts_answer_only_an_entry_whose_rcad_names_a_chrfm_table() -> io::Result<()> {
    // CHRFM: blink interval base 1, range 2, no expression records.
    let mut face = chara_attr_block(0xa0, 0x05, 2, 0);
    face.extend_from_slice(&0u16.to_le_bytes());
    let (mut assets, _) = model_provider_with(&face, &chara_attr_block(0x20, 0x06, 5, 0))?;
    let disk = DiskIndex(1207);

    let facts = assets
        .face_facts(disk, Some(1))?
        .ok_or_else(|| io::Error::other("entry 1 answered no face facts"))?;
    let table = facts
        .table
        .ok_or_else(|| io::Error::other("entry 1 answered no CHRFM table"))?;
    assert_eq!((table.blink_base, table.blink_range), (1, 3));
    assert!(table.records.is_empty());
    assert!(assets.face_facts(disk, Some(43))?.is_none());
    Ok(())
}
