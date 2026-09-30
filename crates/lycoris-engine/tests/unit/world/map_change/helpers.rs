use super::*;

pub(crate) fn process(
    world: &mut World,
    assets: &mut dyn crate::world::EventAssets,
) -> io::Result<()> {
    process_with_scripts(world, assets, None)
}
