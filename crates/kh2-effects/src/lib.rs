//! KH2 particle effects: PAX/DPX/DPD/PDT readers and the ppp interpreter.
//!
//! [`Pax::from_bar`] reads the effect table of an `.a.fm` archive; each DPX
//! effect names a [`Pdt`] inside a [`Dpd`]. An [`Instance`] runs one PDT tick
//! by tick and reports draw requests instead of rendering; model programs
//! (the weapon trail) report finished vertex lists ([`ModelDraw`]).

pub mod bundle;
pub mod caster;
pub mod dpd;
mod emit;
pub mod hit;
pub mod math;
pub mod model;
mod model_draw;
mod particles;
pub mod pax;
pub mod pdt;
#[cfg(test)]
mod program_tests;
mod programs;
mod read;
pub mod render;
pub mod rng;
pub mod screen;
pub mod shape;
mod shipoly;
mod shp_tail;
mod table;
#[cfg(test)]
mod testutil;
pub mod texture_pool;
pub mod trail;
pub mod vm;

pub use dpd::{Dpd, Shape, ShapeFrame, Sprite, Tex0, Texture, Vsf};
pub use emit::Birth;
pub use model::{Model, Poly, PrimGroup};
pub use pax::{Dpx, DpxEffect, Pax, PaxElement};
pub use pdt::{Entry, Item, Pdt, PdtHeader, Record};
pub use programs::{monochrome, pack_colour};
pub use render::{
    AlphaMode, Blend, DrawGroup, ModelDraw, TextureRef, Topology, Vertex, alpha_unit,
};
pub use rng::Rng;
pub use screen::{FrameSource, ScreenDraw, ScreenVertex};
pub use shape::{ShapeDraw, ShapeQuad, ShapeVertex};
pub use texture_pool::{Image, TexturePool};
pub use trail::{Locus, TrailRecord, locus_point};
pub use vm::{
    DpdAssets, DrawRequest, Frames, Group, Instance, Part, PartId, Scene, Slot, Unported, has_slot,
    program_name,
};

/// A data or layout problem found while reading or running effect data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error(String);

impl Error {
    pub fn new(msg: impl Into<String>) -> Self {
        Self(msg.into())
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}
