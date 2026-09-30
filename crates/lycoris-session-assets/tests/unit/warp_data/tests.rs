use super::*;
use lycoris_formats::source::{DEFAULT_READ_LIMIT, open_source};
use std::path::PathBuf;

#[test]
fn original_usa_warp_other_data_members_are_present() -> io::Result<()> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH").map(PathBuf::from) else {
        return Ok(());
    };
    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    let data = WarpSource::load(source.as_ref())?
        .ok_or_else(|| io::Error::other("warp OtherData8 missing"))?;
    for (index, region) in data.regions.iter().enumerate() {
        let parsed =
            lycoris_engine::message::warp::WarpRegion::parse(&region.points, region.names.clone())?;
        assert_eq!(
            parsed.points.len(),
            [126, 204, 164][index],
            "USA OtherData 8 member point count"
        );
        assert!(region.names.starts_with(b"RMF1"));
        let admitted_without_flags = parsed
            .points
            .iter()
            .filter(|point| point.kind == 1 && (1..=25).contains(&point.id))
            .count();
        assert_eq!(
            admitted_without_flags,
            [0, 11, 0][index],
            "USA point rows passing native kind and ID guards before event flags"
        );
        if index == lycoris_engine::message::warp::region(0).unwrap() as usize {
            let first_icon = parsed
                .points
                .iter()
                .find(|point| point.kind == 1 && point.id == 4)
                .ok_or_else(|| io::Error::other("authored world warp point 4 missing"))?;
            assert_eq!(
                (
                    first_icon.map,
                    first_icon.x,
                    first_icon.y,
                    first_icon.radius
                ),
                (136, 72, -147, 15),
                "world hover geometry comes from member 3 record bytes"
            );
            assert_eq!(
                parsed.selected_ids(|_| true).len(),
                11,
                "world geographic route selects internal OtherData member 3"
            );
        }
        if index == 1 {
            let packet = lycoris_engine::message::warp::name_packet(136);
            let asset =
                crate::message_asset_from_rmf(&region.names, packet, lycoris_core::GameBuild::Usa)?;
            assert!(
                asset.is_some(),
                "world OtherData region 1 has map 136 name packet"
            );
        }
    }
    Ok(())
}
