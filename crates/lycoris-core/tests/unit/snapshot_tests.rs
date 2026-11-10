use super::*;

#[serde_with::serde_as]
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct Holder {
    #[serde_as(as = "Vec<Shared>")]
    models: Vec<Arc<Vec<u16>>>,
    #[serde_as(as = "Option<SharedBytes>")]
    file: Option<Arc<[u8]>>,
    #[serde_as(as = "SharedBytes")]
    same_file: Arc<[u8]>,
    #[serde_as(as = "Shared")]
    token: Arc<()>,
    #[serde_as(as = "Shared")]
    other_token: Arc<()>,
    #[serde_as(as = "StaticStr")]
    name: StaticName,
    #[serde_as(as = "[_; 40]")]
    table: [u32; 40],
}

#[test]
fn shared_allocations_round_trip_once_with_identity() -> io::Result<()> {
    let model = Arc::new(vec![1u16, 2, 3]);
    let file: Arc<[u8]> = Arc::from(vec![7u8; 4096]);
    let token = Arc::new(());
    let holder = Holder {
        models: vec![Arc::clone(&model), Arc::clone(&model), Arc::new(vec![9])],
        file: Some(Arc::clone(&file)),
        same_file: file,
        token: Arc::clone(&token),
        other_token: Arc::new(()),
        name: "SC17",
        table: std::array::from_fn(|index| index as u32),
    };
    let bytes = encode(&holder)?;
    // The 4 KiB buffer is written once, not twice.
    assert!(bytes.len() < 4096 + 512, "{} bytes", bytes.len());
    let loaded: Holder = decode(&bytes, None)?;
    assert!(Arc::ptr_eq(&loaded.models[0], &loaded.models[1]));
    assert!(!Arc::ptr_eq(&loaded.models[0], &loaded.models[2]));
    assert_eq!(*loaded.models[2], vec![9]);
    let loaded_file = loaded
        .file
        .as_ref()
        .ok_or_else(|| io::Error::other("file"))?;
    assert!(Arc::ptr_eq(loaded_file, &loaded.same_file));
    assert_eq!(loaded_file.len(), 4096);
    assert!(!Arc::ptr_eq(&loaded.token, &loaded.other_token));
    assert_eq!(loaded.name, "SC17");
    assert_eq!(loaded.table, holder.table);
    Ok(())
}

#[test]
fn unknown_fields_are_ignored_and_missing_defaults_fill_in() -> io::Result<()> {
    #[derive(serde::Serialize)]
    struct Newer {
        kept: u32,
        added_later: String,
    }
    #[derive(Debug, Default, serde::Deserialize)]
    #[serde(default)]
    struct Older {
        kept: u32,
        removed_later: Vec<u8>,
    }
    let bytes = encode(&Newer {
        kept: 5,
        added_later: "x".into(),
    })?;
    let older: Older = decode(&bytes, None)?;
    assert_eq!(older.kept, 5);
    assert!(older.removed_later.is_empty());
    Ok(())
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
enum Shape {
    Empty,
    Newtype(i16),
    Pair(u8, String),
    Named { x: f32, tail: Option<Box<Shape>> },
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind")]
enum Tagged {
    First { value: u32 },
    Second { maybe: Option<i8>, text: String },
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
struct Marker;

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
struct Wrapper(u64);

/// A sequence whose length is not known up front.
#[derive(Debug, Clone, PartialEq)]
struct Unsized(Vec<u32>);

impl serde::Serialize for Unsized {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;
        let mut seq = serializer.serialize_seq(None)?;
        for value in &self.0 {
            seq.serialize_element(value)?;
        }
        seq.end()
    }
}

impl<'de> serde::Deserialize<'de> for Unsized {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Vec::deserialize(deserializer).map(Self)
    }
}

#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
struct Everything {
    unsigned: Vec<u64>,
    signed: Vec<i64>,
    small: (u8, i8, u16, i16, u32, i32),
    wide: (u128, i128),
    floats: Vec<u32>,
    double: u64,
    letter: char,
    texts: Vec<String>,
    #[serde_as(as = "Vec<serde_with::Bytes>")]
    blobs: Vec<Vec<u8>>,
    shapes: Vec<Shape>,
    tagged: Vec<Tagged>,
    nothing: Option<u8>,
    marker: Marker,
    wrapper: Wrapper,
    unit: (),
    unsized_seq: Unsized,
    by_number: std::collections::BTreeMap<i32, bool>,
}

/// Every kind of value the snapshot format writes reads back unchanged,
/// floats bit for bit.
#[test]
fn every_value_kind_round_trips() -> io::Result<()> {
    let edges = |bits: u32| [(1u64 << bits) - 1, 1u64 << bits];
    let mut unsigned = vec![0, 0x7f, 0x80];
    for bits in [8, 16, 32] {
        unsigned.extend(edges(bits));
    }
    unsigned.push(u64::MAX);
    let mut signed = vec![-1, -32, -33, -128, -129, -32768, -32769];
    signed.extend([i64::from(i32::MIN), i64::from(i32::MIN) - 1, i64::MIN]);
    signed.extend([i64::MAX, 0, 1]);
    let floats = [
        f32::NAN.to_bits() | 0x1234,
        (-0.0f32).to_bits(),
        1.5f32.to_bits(),
    ];
    let value = Everything {
        unsigned,
        signed,
        small: (u8::MAX, i8::MIN, u16::MAX, i16::MIN, u32::MAX, i32::MIN),
        wide: (u128::MAX - 7, i128::MIN + 9),
        floats: floats.to_vec(),
        double: f64::NAN.to_bits() | 0xbeef,
        letter: 'ß',
        texts: [0, 31, 32, 255, 256, 65_536]
            .into_iter()
            .map(|len| "a".repeat(len))
            .collect(),
        blobs: [0, 255, 256, 65_536]
            .into_iter()
            .map(|len| vec![9; len])
            .collect(),
        shapes: vec![
            Shape::Empty,
            Shape::Newtype(-300),
            Shape::Pair(200, "pair".into()),
            Shape::Named {
                x: 2.25,
                tail: Some(Box::new(Shape::Empty)),
            },
        ],
        tagged: vec![
            Tagged::First { value: 70_000 },
            Tagged::Second {
                maybe: Some(-5),
                text: "t".into(),
            },
            Tagged::Second {
                maybe: None,
                text: String::new(),
            },
        ],
        nothing: None,
        marker: Marker,
        wrapper: Wrapper(1 << 40),
        unit: (),
        unsized_seq: Unsized((0..40).collect()),
        by_number: [(-7, true), (900, false)].into_iter().collect(),
    };
    // Floats travel as their bits inside `Everything`; check the float
    // encoding itself on real floats too.
    let loaded: Everything = decode(&encode(&value)?, None)?;
    assert_eq!(loaded, value);
    let floats_back: Vec<f32> = decode(&encode(&floats.map(f32::from_bits).to_vec())?, None)?;
    assert_eq!(
        floats_back
            .iter()
            .map(|value| value.to_bits())
            .collect::<Vec<_>>(),
        floats
    );
    let double_back: f64 = decode(&encode(&f64::from_bits(value.double))?, None)?;
    assert_eq!(double_back.to_bits(), value.double);
    Ok(())
}

#[test]
fn damaged_snapshots_are_refused() -> io::Result<()> {
    let bytes = encode(&vec![String::from("hello"); 3])?;
    for len in 0..bytes.len() {
        assert!(decode::<Vec<String>>(&bytes[..len], None).is_err(), "{len}");
    }
    let mut longer = bytes.clone();
    longer.push(0);
    assert!(decode::<Vec<String>>(&longer, None).is_err());
    assert!(decode::<(String, String)>(&bytes, None).is_err());
    assert_eq!(decode::<Vec<String>>(&bytes, None)?.len(), 3);
    Ok(())
}

/// A buffer the disc supplies is written as its key, read back through the
/// loading resolver as one shared allocation, and refused when the disc's
/// copy differs from the one saved.
#[test]
fn disc_buffers_are_named_and_read_back_from_the_disc() -> io::Result<()> {
    use disc::{DiscBytes, DiscKey};
    use std::rc::Rc;
    struct Disc(Vec<u8>);
    impl DiscBytes for Disc {
        fn read_disc(&self, key: &DiscKey) -> io::Result<Arc<[u8]>> {
            match key {
                DiscKey::Range { disk: 7, .. } => Ok(Arc::from(self.0.clone())),
                _ => Err(io::Error::other("no such disc data")),
            }
        }
    }
    let content: Vec<u8> = (0..64 * 1024)
        .map(|index| (index * 7 % 251) as u8)
        .collect();
    let file: Arc<[u8]> = Arc::from(content.clone());
    disc::note(
        &file,
        DiscKey::Range {
            disk: 7,
            offset: 0,
            length: content.len() as u64,
        },
    );
    let holder = Holder {
        models: Vec::new(),
        file: Some(Arc::clone(&file)),
        same_file: Arc::clone(&file),
        token: Arc::new(()),
        other_token: Arc::new(()),
        name: "disc",
        table: [0; 40],
    };
    let bytes = encode(&holder)?;
    assert!(
        bytes.len() < 1024,
        "the 64 KiB buffer is named, not stored: {}",
        bytes.len()
    );

    // No resolver: the load says what it is missing.
    assert!(decode::<Holder>(&bytes, None).is_err());
    let loaded: Holder = disc::with_resolver(Some(Rc::new(Disc(content.clone()))), || {
        decode(&bytes, None)
    })?;
    let read = loaded
        .file
        .as_ref()
        .ok_or_else(|| io::Error::other("no file"))?;
    assert_eq!(&read[..], &content[..]);
    assert!(Arc::ptr_eq(read, &loaded.same_file));
    // The read-back buffer keeps its key, so saving again names it again.
    assert!(disc::key_of(read).is_some());

    // A disc whose bytes differ from the saved ones is refused.
    let mut other = content;
    other[100] ^= 1;
    assert!(
        disc::with_resolver(Some(Rc::new(Disc(other))), || decode::<Holder>(
            &bytes, None
        ))
        .is_err()
    );
    Ok(())
}
