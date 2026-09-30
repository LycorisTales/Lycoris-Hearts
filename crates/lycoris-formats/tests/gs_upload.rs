use lycoris_formats::gs::{Layout, Surface, indexed_upload};
#[test]
fn full_page_transfer_preserves_bytes_and_nibbles() -> std::io::Result<()> {
    let upload = Surface {
        width: 64,
        height: 32,
        pages_across: 1,
    };
    let data: Vec<_> = (0..8192).map(|i| (i % 256) as u8).collect();
    let view8 = Surface {
        width: 128,
        height: 64,
        pages_across: 1,
    };
    let out = indexed_upload(&data, upload, view8, Layout::Psmt8, 16384, 8192)?;
    let mut source = data.clone();
    source.sort_unstable();
    let mut sorted = out.clone();
    sorted.sort_unstable();
    assert_eq!(source, sorted);
    // Word 0 carries source bytes 0,1,2,3. PSMT8 x=8 addresses byte 2.
    assert_eq!(out[8], 2);
    let out4 = indexed_upload(
        &data,
        upload,
        Surface {
            height: 128,
            ..view8
        },
        Layout::Psmt4,
        16384,
        8192,
    )?;
    assert_eq!(out4[16], 2); // nibble address 4 = low nibble of byte 2
    for index in 0..16 {
        assert_eq!(out4.iter().filter(|v| **v == index).count(), 1024);
    }
    Ok(())
}
#[test]
fn budgets_and_unwritten_addresses_fail() {
    let src = Surface {
        width: 1,
        height: 1,
        pages_across: 1,
    };
    let dst = Surface {
        width: 16,
        height: 16,
        pages_across: 1,
    };
    assert!(indexed_upload(&[0; 4], src, dst, Layout::Psmt8, 256, 8192).is_err());
    assert!(indexed_upload(&[0; 4], src, src, Layout::Psmt8, 1, 0).is_err());
    assert!(indexed_upload(&[0; 3], src, src, Layout::Psmt8, 1, 8192).is_err());
}
