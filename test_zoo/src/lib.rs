//! Standalone Zoo application and its narrow export bootstrap interface.
mod app;
pub mod bootstrap;
mod camera;
pub mod export;
mod ground;

#[cfg(feature = "native")]
pub fn native_reference() -> std::process::ExitCode {
    app::reference::run()
}

pub fn run() -> std::process::ExitCode {
    app::run()
}
