use super::*;
#[test]
#[ignore = "reads USA source from LYCORIS_GAME_PATH"]
fn equipment_packets_match_full_decode_with_native_split_boundaries() -> io::Result<()> {
    let root = std::path::PathBuf::from(
        std::env::var_os("LYCORIS_GAME_PATH")
            .ok_or_else(|| invalid("LYCORIS_GAME_PATH missing"))?,
    );
    let mut checked = 0;
    for disk in [1940u32, 1981, 2038] {
        let path = root.join(format!("{disk:04}.kod"));
        let data = std::fs::read(path)?;
        let packet = lycoris_formats::kods::Kods::parse(&data, 0)?;
        let mut per_packet = 0;
        for member in packet.internal_slices()? {
            let block = &data[member.offset..member.offset + member.bytes];
            if !matches!(block.get(..3), Some(b"SLZ") | Some(b"SLE")) {
                continue;
            }
            let h = slz::Header::parse(block)?;
            let mut payload = block[16..16 + h.compressed_size as usize].to_vec();
            if h.encrypted {
                slz::decrypt(&mut payload);
            }
            let expected =
                slz::decode_payload(&payload, h.mode, h.raw_size as usize, 32 * 1024 * 1024)?;
            let mut decoder = SplitDecoder::new(block, 32 * 1024 * 1024)?;
            let first = decoder.step(65536)?;
            let mut calls = 1;
            if !first {
                while !decoder.step(65536)? {
                    calls += 1;
                }
                calls += 1;
            }
            assert_eq!(
                decoder.output(),
                expected,
                "disk{disk}/member{}",
                member.slot
            );
            // Restore an actually unfinished source decode, including for
            // equipment models smaller than the native65536 budget.
            let mut partial = SplitDecoder::new(block, 32 * 1024 * 1024)?;
            assert!(
                !partial.step(17)?,
                "source stream too small for checkpoint case"
            );
            let mut restored = partial.clone();
            while !partial.step(65536)? {}
            while !restored.step(17)? {}
            assert_eq!(restored.output(), expected);
            assert_eq!(restored, partial);
            println!(
                "USA disk={disk} member={} mode={} raw={} calls65536={calls}",
                member.slot, h.mode, h.raw_size
            );
            checked += 1;
            per_packet += 1;
        }
        assert!(per_packet > 0, "packet has no compression members");
    }
    println!("USA split streams checked={checked}");
    Ok(())
}
