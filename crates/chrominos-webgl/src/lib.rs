//! WebGL 1 and 2 on wgpu (SRS FR-WEBGL-1, ADR-0056).
//!
//! [`glsl`] translates GLSL ES shaders to WGSL; [`Context`] is a WebGL
//! context's GL state machine, drawing with the process's GPU device.
#![allow(missing_docs)]

pub mod consts;
mod context;
mod draw;
pub mod formats;
pub mod glsl;
mod gpu;
mod tex;

pub use context::{Attrs, Context, Value, latin1};
pub use gpu::{Gpu, gpu, setup_time};
pub use tex::DomPixels;
pub use wgpu::naga;
