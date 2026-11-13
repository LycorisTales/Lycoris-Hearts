//! Consolidated integration tests. Keep declarations unconditional and explicit.
//! Cargo/rustfmt follow every module; the guard detects unregistered sources.

#[path = "../../../test-support/suites.rs"]
mod test_support;

mod build_identity;
mod camera;
mod catalog;
mod chain;
mod datacenter;
mod dnal;
mod evd;
mod evd_writer;
mod event_text;
mod fas;
mod filter_texture;
mod fis;
mod fisp;
mod folder_source;
mod font;
mod fps;
mod gs;
mod gs_clut;
mod gs_frame;
mod gs_upload;
mod iso_source;
mod item_names;
mod item_parameters;
mod kods;
mod message_text;
mod model;
mod package;
mod paf;
mod palette_morph;
mod physique;
mod rebuild;
mod rlf;
mod rmf;
mod rmf_writer;
mod rta;
mod sac_arithmetic;
mod sac_decoder;
mod sac_pcm;
mod sac_pcm_window;
mod sac_tail;
mod save;
mod schedule;
mod seqw;
mod slz;
mod source_compare;
mod ssf;
mod texture;
mod texture_order;
mod tgil;
mod topology;
mod vfs;
mod vif;

#[test]
fn all_integration_sources_are_registered() -> std::io::Result<()> {
    test_support::verify(env!("CARGO_MANIFEST_DIR"), "suite.rs", &["robustness.rs"])
}
