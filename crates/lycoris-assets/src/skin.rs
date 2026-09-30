use lycoris_formats::physique::InfluenceBlock;
use std::io;

pub type MatrixRows = [[f32; 4]; 4];

pub fn inverse_rotate_matrix(matrix: &MatrixRows) -> MatrixRows {
    let mut result = [[0.; 4]; 4];
    for (row, output) in result.iter_mut().take(3).enumerate() {
        for (column, value) in output.iter_mut().take(3).enumerate() {
            *value = matrix[column][row];
        }
        let mut translation = matrix[0][row] * matrix[0][3];
        translation += matrix[1][row] * matrix[1][3];
        translation += matrix[2][row] * matrix[2][3];
        output[3] = -translation;
    }
    result[3][3] = 1.;
    result
}

/// Resolve the modifier's bone-node table against already evaluated FSS worlds.
pub fn build_palette(
    header: &lycoris_formats::physique::Header<'_>,
    mesh_world: &MatrixRows,
    node_worlds: &[Option<MatrixRows>],
    max_bones: usize,
) -> io::Result<Vec<SkinMatrix>> {
    if header.bone_nodes.len() > max_bones || header.bone_nodes.len() != header.inverse_bind.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "skinning bone count or budget mismatch",
        ));
    }
    let inverse_mesh = inverse_rotate_matrix(mesh_world);
    let mut palette = Vec::new();
    palette
        .try_reserve_exact(header.bone_nodes.len())
        .map_err(io::Error::other)?;
    for (bone, &node) in header.bone_nodes.iter().enumerate() {
        let world = node_worlds
            .get(node as usize)
            .and_then(Option::as_ref)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "skinning bone node out of bounds",
                )
            })?;
        palette.push(SkinMatrix::from_engine_rows(
            &inverse_mesh,
            world,
            &header.inverse_bind_rows(bone)?,
        ));
    }
    Ok(palette)
}

#[derive(Debug, Clone, Copy)]
pub struct SkinMatrix {
    columns: [[f32; 4]; 4],
}

impl SkinMatrix {
    /// MakeBoneMatrix computes three rows at each stage and preserves the bone's
    /// fourth row, then enters TransposeMatrixRight. Inputs are engine memory rows.
    /// The caller must supply the engine's inverse-mesh matrix, not a general inverse.
    pub fn from_engine_rows(
        inverse_mesh: &MatrixRows,
        bone: &MatrixRows,
        inverse_bind: &MatrixRows,
    ) -> Self {
        fn product_rows(left: &MatrixRows, right: &MatrixRows, fourth: [f32; 4]) -> MatrixRows {
            let mut result = [[0.; 4]; 4];
            for (row, output) in result.iter_mut().take(3).enumerate() {
                for (column, value) in output.iter_mut().enumerate() {
                    let mut acc = right[0][column] * left[row][0];
                    acc += right[1][column] * left[row][1];
                    acc += right[2][column] * left[row][2];
                    *value = acc + right[3][column] * left[row][3];
                }
            }
            result[3] = fourth;
            result
        }
        let intermediate = product_rows(bone, inverse_bind, bone[3]);
        let rows = product_rows(inverse_mesh, &intermediate, intermediate[3]);
        let mut columns = [[0.; 4]; 4];
        for (column, output) in columns.iter_mut().enumerate() {
            for (row, value) in output.iter_mut().enumerate() {
                *value = rows[row][column];
            }
        }
        Self { columns }
    }

    fn transform(&self, vector: [f32; 3], position: bool) -> [f32; 3] {
        let mut result = [0.; 3];
        for (lane, output) in result.iter_mut().enumerate() {
            let mut acc = self.columns[0][lane] * vector[0];
            acc += self.columns[1][lane] * vector[1];
            acc += self.columns[2][lane] * vector[2];
            if position {
                acc += self.columns[3][lane];
            }
            *output = acc;
        }
        result
    }
}

#[derive(Debug)]
pub struct Deformed {
    pub positions: Vec<[f32; 3]>,
    pub normals: Option<Vec<[f32; 3]>>,
}

/// Prepare an entire modifier's paired FPS records with an aggregate vertex limit.
pub fn deform_meshes(
    header: &lycoris_formats::physique::Header<'_>,
    palette: &[SkinMatrix],
    meshes: &[lycoris_formats::model::Mesh],
    max_vertices: usize,
    max_influences: usize,
) -> io::Result<Vec<Deformed>> {
    if meshes.len() != header.block_count {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "physique/FPS record count mismatch",
        ));
    }
    let blocks = header.influence_blocks(max_vertices, max_influences)?;
    let mut result = Vec::new();
    result
        .try_reserve_exact(meshes.len())
        .map_err(io::Error::other)?;
    let mut remaining = max_vertices;
    for (block, mesh) in blocks.iter().zip(meshes) {
        let deformed = deform_block(
            block,
            palette,
            &mesh.geometry.positions,
            mesh.geometry.normals.as_deref(),
            remaining,
        )?;
        remaining -= deformed.positions.len();
        result.push(deformed);
    }
    Ok(result)
}

/// [`deform_meshes`] writing each result back over the vertices it was
/// computed from.
///
/// Every output vertex is a function of the **input vertex of the same index**
/// and nothing else — `deform_block`'s accumulator reads `positions[vertex]`
/// and `normals[vertex]` for each influence of that vertex and never a
/// neighbour — so writing the result back in place is the same arithmetic in
/// the same order, and the two functions produce identical vertices. What it
/// avoids is a second copy of every position and normal per record per tick,
/// which is what a per-tick content rewrite pays for otherwise.
///
/// The checks, their order and their messages are `deform_meshes`' own. A
/// failure part way through leaves the meshes before it deformed: the caller
/// discards the whole preparation on an error, and this states that it must.
pub fn deform_meshes_in_place(
    header: &lycoris_formats::physique::Header<'_>,
    palette: &[SkinMatrix],
    meshes: &mut [lycoris_formats::model::Mesh],
    max_vertices: usize,
    max_influences: usize,
) -> io::Result<()> {
    if meshes.len() != header.block_count {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "physique/FPS record count mismatch",
        ));
    }
    let blocks = header.influence_blocks(max_vertices, max_influences)?;
    let mut remaining = max_vertices;
    for (block, mesh) in blocks.iter().zip(meshes) {
        let geometry = &mut mesh.geometry;
        let (positions, normals) = (&mut geometry.positions, &mut geometry.normals);
        deform_block_in_place(block, palette, positions, normals.as_mut(), remaining)?;
        remaining -= positions.len();
    }
    Ok(())
}

/// [`deform_block`] writing its result back over its input.
pub fn deform_block_in_place(
    block: &InfluenceBlock<'_>,
    palette: &[SkinMatrix],
    positions: &mut [[f32; 3]],
    mut normals: Option<&mut Vec<[f32; 3]>>,
    max_vertices: usize,
) -> io::Result<()> {
    if positions.len() > max_vertices
        || positions.len() != block.vertices.len()
        || normals
            .as_ref()
            .is_some_and(|values| values.len() != positions.len())
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "skinning vertex count or budget mismatch",
        ));
    }
    let slots = block.bone_slots(palette.len())?;
    for (vertex, range) in block.vertices.iter().enumerate() {
        let position = *positions
            .get(vertex)
            .ok_or_else(|| io::Error::other("skinning vertex index out of range"))?;
        let source_normal = match normals.as_ref() {
            Some(values) => Some(
                *values
                    .get(vertex)
                    .ok_or_else(|| io::Error::other("skinning normal index out of range"))?,
            ),
            None => None,
        };
        let mut out_position = [0.; 3];
        let mut out_normal = [0.; 3];
        for (influence, index) in range.clone().enumerate() {
            let matrix = slots
                .get(index)
                .and_then(|&slot| palette.get(slot))
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        "skinning palette range mismatch",
                    )
                })?;
            let weight = block.effective_weight(vertex, influence)?;
            let transformed = matrix.transform(position, true);
            let normal = source_normal.map(|value| matrix.transform(value, false));
            for lane in 0..3 {
                // Start with the first product, matching the VU accumulator.
                if influence == 0 {
                    out_position[lane] = if range.len() == 1 {
                        transformed[lane]
                    } else {
                        transformed[lane] * weight
                    };
                    if let Some(value) = normal {
                        out_normal[lane] = if range.len() == 1 {
                            value[lane]
                        } else {
                            value[lane] * weight
                        };
                    }
                } else {
                    out_position[lane] += transformed[lane] * weight;
                    if let Some(value) = normal {
                        out_normal[lane] += value[lane] * weight;
                    }
                }
            }
        }
        if let Some(slot) = positions.get_mut(vertex) {
            *slot = out_position;
        }
        if let Some(slot) = normals.as_mut().and_then(|values| values.get_mut(vertex)) {
            *slot = out_normal;
        }
    }
    Ok(())
}

pub fn deform_record_skin_in_place(
    skin: &lycoris_formats::fps::RecordSkin,
    palette: &[SkinMatrix],
    positions: &mut [[f32; 3]],
    mut normals: Option<&mut Vec<[f32; 3]>>,
    max_vertices: usize,
) -> io::Result<()> {
    if positions.len() > max_vertices
        || skin.slots.len() != positions.len()
        || skin.weights.len() != positions.len()
        || normals
            .as_ref()
            .is_some_and(|values| values.len() != positions.len())
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "record skinning vertex count or budget mismatch",
        ));
    }
    for vertex in 0..positions.len() {
        let source = positions[vertex];
        let source_normal = normals.as_ref().map(|values| values[vertex]);
        let mut output = [0.0; 3];
        let mut output_normal = [0.0; 3];
        let mut live = false;
        for influence in 0..2 {
            let weight = skin.weights[vertex][influence];
            if weight <= 0.0 {
                continue;
            }
            let matrix = palette.get(skin.slots[vertex][influence]).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "record skin palette slot out of bounds",
                )
            })?;
            let moved = matrix.transform(source, true);
            let spun = source_normal.map(|normal| matrix.transform(normal, false));
            for lane in 0..3 {
                output[lane] += moved[lane] * weight;
                if let Some(value) = spun {
                    output_normal[lane] += value[lane] * weight;
                }
            }
            live = true;
        }
        // The VU stream can deliberately give a record vertex no influence;
        // that vertex retains its authored input rather than collapsing.
        if live {
            positions[vertex] = output;
            if let Some(slot) = normals.as_mut().and_then(|values| values.get_mut(vertex)) {
                *slot = output_normal;
            }
        }
    }
    Ok(())
}

/// Deform one paired FPS/physique block with ordered authored coefficients.
/// Normals use the same palette without translation or post-normalization.
pub fn deform_block(
    block: &InfluenceBlock<'_>,
    palette: &[SkinMatrix],
    positions: &[[f32; 3]],
    normals: Option<&[[f32; 3]]>,
    max_vertices: usize,
) -> io::Result<Deformed> {
    if positions.len() > max_vertices
        || positions.len() != block.vertices.len()
        || normals.is_some_and(|values| values.len() != positions.len())
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "skinning vertex count or budget mismatch",
        ));
    }
    let slots = block.bone_slots(palette.len())?;
    let mut result = Deformed {
        positions: Vec::new(),
        normals: normals.map(|_| Vec::new()),
    };
    result
        .positions
        .try_reserve_exact(positions.len())
        .map_err(io::Error::other)?;
    if let Some(output) = &mut result.normals {
        output
            .try_reserve_exact(positions.len())
            .map_err(io::Error::other)?;
    }
    for (vertex, (&position, range)) in positions.iter().zip(&block.vertices).enumerate() {
        let mut out_position = [0.; 3];
        let mut out_normal = [0.; 3];
        for (influence, index) in range.clone().enumerate() {
            let matrix = slots
                .get(index)
                .and_then(|&slot| palette.get(slot))
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        "skinning palette range mismatch",
                    )
                })?;
            let weight = block.effective_weight(vertex, influence)?;
            let transformed = matrix.transform(position, true);
            let normal = normals.map(|values| matrix.transform(values[vertex], false));
            for lane in 0..3 {
                // Start with the first product, matching the VU accumulator.
                if influence == 0 {
                    out_position[lane] = if range.len() == 1 {
                        transformed[lane]
                    } else {
                        transformed[lane] * weight
                    };
                    if let Some(value) = normal {
                        out_normal[lane] = if range.len() == 1 {
                            value[lane]
                        } else {
                            value[lane] * weight
                        };
                    }
                } else {
                    out_position[lane] += transformed[lane] * weight;
                    if let Some(value) = normal {
                        out_normal[lane] += value[lane] * weight;
                    }
                }
            }
        }
        result.positions.push(out_position);
        if let Some(output) = &mut result.normals {
            output.push(out_normal);
        }
    }
    Ok(result)
}
