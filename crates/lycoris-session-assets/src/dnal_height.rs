use lycoris_assets::{skin, transform::NodeMatrices};
use lycoris_formats::{chain::Segment, dnal, ssf::Tree};
use std::io;

const MAX_SAMPLES: usize = 16 * 1024 * 1024;

#[derive(Clone)]
struct Grid {
    node: usize,
    payload: std::sync::Arc<[u8]>,
    world: skin::MatrixRows,
    rest_world: skin::MatrixRows,
}

#[derive(Default, Clone)]
pub(crate) struct HeightGrids {
    grids: Vec<Grid>,
}

impl HeightGrids {
    pub(crate) fn capture_runtime(
        &self,
        out: &mut Vec<lycoris_engine::world::field_landscape::HeightGrid>,
    ) {
        out.clear();
        out.extend(self.grids.iter().map(|grid| {
            lycoris_engine::world::field_landscape::HeightGrid {
                node: grid.node,
                world: grid.world,
            }
        }));
    }

    pub(crate) fn validate_runtime(
        &self,
        saved: &[lycoris_engine::world::field_landscape::HeightGrid],
    ) -> io::Result<()> {
        if self.grids.len() != saved.len()
            || self
                .grids
                .iter()
                .zip(saved)
                .any(|(grid, saved)| grid.node != saved.node)
        {
            return Err(io::Error::other(
                "restored DNAL node identities differ from prepared source",
            ));
        }
        Ok(())
    }

    pub(crate) fn restore_runtime(
        &mut self,
        saved: &[lycoris_engine::world::field_landscape::HeightGrid],
    ) {
        for (grid, saved) in self.grids.iter_mut().zip(saved) {
            grid.world = saved.world;
        }
    }

    pub(crate) fn reset(&mut self) {
        for grid in &mut self.grids {
            grid.world = grid.rest_world;
        }
    }
    pub(crate) fn retained_bytes(&self) -> usize {
        self.grids.capacity() * std::mem::size_of::<Grid>()
            + self.grids.iter().map(|g| g.payload.len()).sum::<usize>()
    }
    pub(crate) fn prepare(
        tree: &Tree<'_>,
        segments: &[Segment<'_>],
        matrices: &[Option<NodeMatrices>],
    ) -> io::Result<Self> {
        let mut grids = Vec::new();
        for (node_index, node) in tree.nodes.iter().enumerate() {
            if !matches!(node.category(), 0 | 2) || node.node_type() != 5 {
                continue;
            }
            let segment = node
                .referenced_segment(segments)?
                .and_then(|index| segments.get(index))
                .ok_or_else(|| io::Error::other("DNAL node has no grid segment"))?;
            dnal::from_segment(segment, MAX_SAMPLES)?;
            let world = matrices
                .get(node_index)
                .and_then(Option::as_ref)
                .map(|matrix| matrix.world)
                .ok_or_else(|| io::Error::other("DNAL node has no world matrix"))?;
            grids.push(Grid {
                node: node_index,
                payload: std::sync::Arc::from(segment.payload()),
                world,
                rest_world: world,
            });
        }
        Ok(Self { grids })
    }

    pub(crate) fn update(&mut self, matrices: &[Option<NodeMatrices>]) -> io::Result<()> {
        for grid in &mut self.grids {
            grid.world = matrices
                .get(grid.node)
                .and_then(Option::as_ref)
                .map(|matrix| matrix.world)
                .ok_or_else(|| io::Error::other("animated DNAL matrix unresolved"))?;
        }
        Ok(())
    }

    pub(crate) fn height(&self, point: [f32; 3], max_distance: f32) -> io::Result<Option<f32>> {
        if !point.into_iter().chain([max_distance]).all(f32::is_finite) {
            return Err(io::Error::other("nonfinite DNAL height query"));
        }
        // USA 0x272F50..0x272FD0: first accepted landscape in handler order.
        // This query does not inspect the object's rendering visibility.
        for grid in &self.grids {
            let inverse = skin::inverse_rotate_matrix(&grid.world);
            let local: [f32; 3] = std::array::from_fn(|row| {
                ((inverse[row][0] * point[0] + inverse[row][1] * point[1])
                    + inverse[row][2] * point[2])
                    + inverse[row][3]
            });
            let Some(height) = local_height(
                &dnal::parse(&grid.payload, MAX_SAMPLES)?,
                local[0],
                local[2],
            )?
            else {
                continue;
            };

            let scale_y = ((grid.world[0][1] * grid.world[0][1]
                + grid.world[1][1] * grid.world[1][1])
                + grid.world[2][1] * grid.world[2][1])
                .sqrt();
            let height = grid.world[1][3] + height * scale_y;
            if max_distance == 0.0 || (point[1] - height).abs() < max_distance {
                return Ok(Some(height));
            }
        }
        Ok(None)
    }
}

/// USA 0x1D8FB4..0x1D93A8: exclusive upper bounds, ordered corner
/// substitution and bilinear interpolation. Host f32, not VU emulation.
fn local_height(grid: &dnal::Grid<'_>, x: f32, z: f32) -> io::Result<Option<f32>> {
    if !x.is_finite() || !z.is_finite() {
        return Err(io::Error::other("nonfinite local DNAL coordinates"));
    }
    if x < grid.min_x as f32
        || x >= grid.max_x as f32
        || z < grid.min_z as f32
        || z >= grid.max_z as f32
    {
        return Ok(None);
    }
    if grid.cell_x <= 0 || grid.cell_z <= 0 {
        return Err(io::Error::other("invalid DNAL cell dimensions"));
    }
    let cell_x = grid.cell_x as f32;
    let cell_z = grid.cell_z as f32;
    let xi = ((x - grid.min_x as f32) / cell_x) as usize;
    let zi = ((z - grid.min_z as f32) / cell_z) as usize;
    let mut h = [
        grid.sample(xi, zi)?,
        grid.sample(xi + 1, zi)?,
        grid.sample(xi, zi + 1)?,
        grid.sample(xi + 1, zi + 1)?,
    ];
    // Each later corner sees substitutions already made to earlier corners.
    for (target, first, second) in [(0, 1, 2), (1, 0, 3), (2, 0, 3), (3, 1, 2)] {
        if h[target] == dnal::NO_SAMPLE {
            h[target] = if h[first] != dnal::NO_SAMPLE {
                h[first]
            } else {
                h[second]
            };
        }
    }
    if h.contains(&dnal::NO_SAMPLE) {
        return Ok(None);
    }
    let fx = x - (grid.min_x as f32 + xi as f32 * cell_x).trunc();
    let fz = z - (grid.min_z as f32 + zi as f32 * cell_z).trunc();
    let numerator = ((h[1] as f32 * (fx * (cell_z - fz))
        + h[0] as f32 * ((cell_x - fx) * (cell_z - fz)))
        + h[2] as f32 * (fz * (cell_x - fx)))
        + h[3] as f32 * (fx * fz);
    Ok(Some(numerator / (cell_x * cell_z)))
}

#[cfg(test)]
#[path = "../tests/unit/dnal_height/tests.rs"]
mod tests;
