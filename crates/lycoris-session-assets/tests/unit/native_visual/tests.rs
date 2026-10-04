use super::*;
use lycoris_engine::world::EventAssets;
use lycoris_formats::source::AssetSource;

struct Fixture;
impl AssetSource for Fixture {
    fn indices(&self) -> Vec<DiskIndex> {
        vec![DiskIndex(5)]
    }
    fn size(&self, disk: DiskIndex) -> io::Result<u64> {
        if disk == DiskIndex(5) {
            Ok(8)
        } else {
            Err(io::ErrorKind::NotFound.into())
        }
    }
    fn read_range(&self, disk: DiskIndex, offset: u64, length: u64) -> io::Result<Vec<u8>> {
        if disk != DiskIndex(5) {
            return Err(io::ErrorKind::NotFound.into());
        }
        let bytes = b"Kods\0\0\0\0";
        let start = usize::try_from(offset).map_err(io::Error::other)?;
        let length = usize::try_from(length).map_err(io::Error::other)?;
        let end = start
            .checked_add(length)
            .ok_or_else(|| io::Error::other("fixture read overflow"))?;
        bytes
            .get(start..end)
            .map(<[u8]>::to_vec)
            .ok_or_else(|| io::Error::other("fixture read outside disk"))
    }
}

#[test]
fn usa_build_label_and_fixture_provider_do_not_supply_main_loop_proof() -> io::Result<()> {
    let assets = super::super::SourceAssets::new(Box::new(Fixture), GameBuild::Usa)?;
    assert_eq!(assets.persistence_main_loop_identity(), None);
    assert_eq!(assets.native_video_main_loop_identity(), None);
    assert_eq!(
        qualify_persistence(
            Path::new("not-read-for-other-build"),
            &assets,
            GameBuild::Japan
        )?,
        None
    );
    Ok(())
}

#[test]
#[ignore = "requires original USA game source"]
fn retail_open_prepares_both_main_loop_receipts_before_application_startup() -> io::Result<()> {
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(std::path::PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let (assets, build, _) = super::super::SourceAssets::open(&path)?;
    assert_eq!(build, GameBuild::Usa);
    assert_eq!(
        assets.persistence_main_loop_identity(),
        Some(lycoris_engine::world::global_visual::ORDINARY_USA_PERSISTENCE)
    );
    assert_eq!(
        assets.native_video_main_loop_identity(),
        Some(lycoris_engine::world::global_visual::ORDINARY_USA_VIRTUAL_GS)
    );
    Ok(())
}
