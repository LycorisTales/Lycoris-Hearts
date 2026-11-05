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

/// The former implementation: write the upload into scratch VRAM with the
/// PSMCT32 layout, then read the view back with the indexed layout.
fn replay(data: &[u8], upload: Surface, view: Surface, layout: Layout) -> std::io::Result<Vec<u8>> {
    let units = match layout {
        Layout::Psmt8 => 4,
        _ => 8,
    };
    let mut words = 0usize;
    for y in 0..upload.height {
        for x in 0..upload.width {
            words = words.max(Layout::Psmct32.address(x, y, upload.pages_across)? + 1);
        }
    }
    for y in 0..view.height {
        for x in 0..view.width {
            words = words.max(layout.address(x, y, view.pages_across)? / units + 1);
        }
    }
    let mut memory = vec![0u8; words * 4];
    let mut written = vec![false; words];
    for y in 0..upload.height {
        for x in 0..upload.width {
            let word = Layout::Psmct32.address(x, y, upload.pages_across)?;
            let source = (y * upload.width + x) * 4;
            memory[word * 4..word * 4 + 4].copy_from_slice(&data[source..source + 4]);
            written[word] = true;
        }
    }
    let mut output = Vec::new();
    for y in 0..view.height {
        for x in 0..view.width {
            let at = layout.address(x, y, view.pages_across)?;
            if !written[at / units] {
                return Err(std::io::Error::other("unwritten"));
            }
            output.push(if units == 4 {
                memory[at]
            } else {
                (memory[at / 2] >> ((at % 2) * 4)) & 15
            });
        }
    }
    Ok(output)
}

#[test]
fn direct_unswizzle_matches_the_vram_replay() {
    // Deterministic noise; every byte value occurs.
    let mut state = 0x1234_5678u32;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state as u8
    };
    let mut cases = 0;
    for (layout, view_w, view_h, upload_w, upload_h) in [
        (Layout::Psmt8, 128, 64, 64, 32),
        (Layout::Psmt8, 128, 128, 64, 64),
        (Layout::Psmt8, 256, 256, 128, 128),
        (Layout::Psmt8, 256, 512, 128, 256),
        (Layout::Psmt8, 64, 32, 32, 16),
        (Layout::Psmt8, 32, 16, 16, 8),
        (Layout::Psmt4, 128, 128, 64, 32),
        (Layout::Psmt4, 128, 64, 64, 16),
        (Layout::Psmt4, 256, 256, 128, 64),
        (Layout::Psmt4, 64, 64, 32, 16),
        (Layout::Psmt4, 32, 32, 16, 8),
    ] {
        for upload_pages in [0, 1, 2, 4] {
            let data: Vec<u8> = (0..upload_w * upload_h * 4).map(|_| next()).collect();
            let upload = Surface {
                width: upload_w,
                height: upload_h,
                pages_across: upload_pages,
            };
            let view = Surface {
                width: view_w,
                height: view_h,
                pages_across: view_w >> 7,
            };
            let expected = replay(&data, upload, view, layout).ok();
            let direct = indexed_upload(&data, upload, view, layout, 1 << 20, 1 << 24).ok();
            assert_eq!(
                direct, expected,
                "{layout:?} view {view_w}x{view_h} upload {upload_w}x{upload_h}/{upload_pages}"
            );
            cases += usize::from(expected.is_some());
        }
    }
    assert!(cases > 20, "{cases} cases decoded");
}
