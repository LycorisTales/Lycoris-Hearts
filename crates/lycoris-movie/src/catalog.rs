use lycoris_core::DiskIndex;
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MovieDescriptor {
    pub movie_id: u16,
    pub disk_index: DiskIndex,
    pub width: u16,
    pub height: u16,
    pub scale_x: f32,
    pub scale_y: f32,
    pub table_value_18: u32,
    pub install_decode_callback: bool,
    pub skippable: bool,
}

const MOVIE_COUNT: u16 = 10;

const fn descriptor(movie_id: u16) -> MovieDescriptor {
    MovieDescriptor {
        movie_id,
        disk_index: DiskIndex(movie_id as u32 + 7),
        width: 640,
        height: 448,
        scale_x: 0.9,
        scale_y: 1.0,
        table_value_18: 100,
        install_decode_callback: true,
        skippable: true,
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MovieSelection {
    NoOp,
    File(MovieDescriptor),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MovieIdError {
    pub requested: u16,
    pub count: u16,
}

impl fmt::Display for MovieIdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "movie id {} exceeds installed count {}",
            self.requested, self.count
        )
    }
}

impl std::error::Error for MovieIdError {}

pub const fn resolve_movie(movie_id: u16) -> Result<MovieSelection, MovieIdError> {
    if movie_id == 0 {
        Ok(MovieSelection::NoOp)
    } else if movie_id <= MOVIE_COUNT {
        Ok(MovieSelection::File(descriptor(movie_id)))
    } else {
        Err(MovieIdError {
            requested: movie_id,
            count: MOVIE_COUNT,
        })
    }
}

#[cfg(test)]
#[path = "../tests/unit/catalog/tests.rs"]
mod tests;
