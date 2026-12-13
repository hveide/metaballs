//! The simulations. Each one owns its state and writes blob positions into a
//! `SimOut` every step; none of them knows about rendering.

mod backdrop;
mod cluster;
mod drift;
mod flow;
mod fluid;
mod lava;
pub mod util;

pub use backdrop::Backdrop;

use crate::params::{Params, SimKind};
use crate::pointer::Pointer;

/// World half extents of the view. The short side is always 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
    pub ax: f32,
    pub ay: f32,
}

/// What a simulation hands to the renderer.
#[derive(Clone, Debug, Default)]
pub struct SimOut {
    /// Number of valid entries in `pos` and `heat`.
    pub n: usize,
    /// x, y, z, radius.
    pub pos: Vec<[f32; 4]>,
    /// 0 (cool) to 1 (hot); picks the blob color.
    pub heat: Vec<f32>,
}

impl SimOut {
    pub fn with_capacity(cap: usize) -> SimOut {
        SimOut { n: 0, pos: vec![[0.0; 4]; cap], heat: vec![0.0; cap] }
    }
}

pub trait Sim: Send {
    /// Rebuild from scratch for these parameters and bounds.
    fn reset(&mut self, p: &Params, b: Bounds);
    /// Resolve any initial overlaps before displaying a freshly reset scene.
    fn settle(&mut self, _p: &Params, _b: Bounds) {}
    /// Drop temporary offsets without rewinding time or resetting physics.
    fn clear_interaction(&mut self, _p: &Params, _b: Bounds) {}
    /// Advance by `dt` seconds (already scaled by the speed setting) and update `out()`.
    fn step(&mut self, dt: f32, p: &Params, b: Bounds, pointer: &Pointer);
    fn out(&self) -> &SimOut;
}

pub fn create_sim(kind: SimKind) -> Box<dyn Sim> {
    match kind {
        SimKind::Lava => Box::new(lava::LavaSim::new()),
        SimKind::Drift => Box::new(drift::DriftSim::new()),
        SimKind::Flow => Box::new(flow::FlowSim::new()),
        SimKind::Cluster => Box::new(cluster::ClusterSim::new()),
        SimKind::Fluid => Box::new(fluid::FluidSim::new()),
    }
}
