//! Fixtures, differential runners and release checks: image comparison under
//! the plan's render tolerances, capture report schemas and gate evaluation.
//! No GPU access; captures are produced by the app and compared here.
pub mod capture;
pub mod console;
pub mod correspondence;
pub mod cpu_comparison;
pub mod gate;
pub mod image;
pub mod mask;
