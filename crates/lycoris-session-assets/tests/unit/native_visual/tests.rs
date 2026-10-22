use super::*;
use lycoris_core::DiskIndex;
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
fn fixture_provider_without_open_does_not_supply_main_loop_proof() -> io::Result<()> {
    let assets = super::super::SourceAssets::new(Box::new(Fixture), GameBuild::Usa)?;
    assert_eq!(assets.persistence_main_loop_identity(), None);
    assert_eq!(assets.native_video_main_loop_identity(), None);
    Ok(())
}

#[test]
fn usa_and_japan_builds_share_the_fixed_main_loop_labels() -> io::Result<()> {
    let assets = super::super::SourceAssets::new(Box::new(Fixture), GameBuild::Usa)?;
    let path = Path::new("not-read");
    for build in [GameBuild::Usa, GameBuild::Japan] {
        assert_eq!(
            qualify(path, &assets, build)?,
            Some(lycoris_engine::world::global_visual::ORDINARY_USA_VIRTUAL_GS)
        );
        assert_eq!(
            qualify_persistence(path, &assets, build)?,
            Some(lycoris_engine::world::global_visual::ORDINARY_USA_PERSISTENCE)
        );
    }
    for build in [GameBuild::Debug, GameBuild::Unknown] {
        assert_eq!(qualify(path, &assets, build)?, None);
        assert_eq!(qualify_persistence(path, &assets, build)?, None);
    }
    Ok(())
}
