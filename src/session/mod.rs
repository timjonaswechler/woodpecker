//! Controlled sessions and their optional-in-process Bevy adapter.
mod clock;
#[cfg(feature = "offscreen")]
pub mod headless;
mod input;
mod inspect;
#[cfg(feature = "offscreen")]
mod offscreen;
mod plugin;
mod screenshot;
#[cfg(feature = "offscreen")]
pub use offscreen::OffscreenTarget;
#[cfg(feature = "offscreen")]
pub use screenshot::{CaptureObservation, CapturePhase};
pub mod startup;
mod throughput;
mod window;

include!("host.rs");

pub use input::pointer::ID as VIRTUAL_POINTER_ID;
pub use plugin::{Plugin, WarpProgress, tracing_error_layer};
pub use throughput::ThroughputPlugin;
