//! Everything about the wallpaper that does not touch a GPU or a window:
//! parameters and presets, pointer input, the simulations, and the per-frame
//! scene description a renderer draws.
//!
//! The presets come from the lab (`lab/src/presets.js`), exported to
//! `assets/presets.json` by `node lab/tools/export-presets.mjs`.

pub mod params;
pub mod pointer;
pub mod scene;
pub mod sims;

pub use params::{presets, ColorMode, EngineKind, Params, PointerMode, SimKind, State};
pub use pointer::Pointer;
pub use scene::{Derived, Frame, Scene};
