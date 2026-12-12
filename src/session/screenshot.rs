use super::protocol::{Diagnostic, Message};
use bevy::prelude::*;

#[cfg(feature = "screenshot")]
mod capture;
#[cfg(feature = "screenshot")]
mod destination;
#[cfg(feature = "offscreen")]
mod observation;
#[cfg(feature = "offscreen")]
pub use observation::{CaptureObservation, CapturePhase};

#[cfg(feature = "offscreen")]
pub(super) fn observe(
    app: &mut App,
    observer: impl Fn(CaptureObservation) + Send + Sync + 'static,
) {
    observation::install(app, observer);
}

pub(super) fn install(app: &mut App, root: &std::path::Path) {
    #[cfg(feature = "screenshot")]
    capture::install(app, root);
    #[cfg(not(feature = "screenshot"))]
    let _ = (app, root);
}

#[cfg(feature = "offscreen")]
pub(super) fn finish(world: &mut World) -> Vec<Message> {
    capture::finish(world)
}

pub(super) fn available(world: &World) -> bool {
    #[cfg(feature = "offscreen")]
    if world
        .get_resource::<super::offscreen::Status>()
        .is_some_and(|s| s.error().is_some())
    {
        return false;
    }
    #[cfg(feature = "screenshot")]
    return world.contains_resource::<capture::Service>();
    #[cfg(not(feature = "screenshot"))]
    {
        let _ = world;
        false
    }
}

pub(super) fn pending_any(world: &World) -> bool {
    #[cfg(feature = "screenshot")]
    return world
        .get_resource::<capture::Service>()
        .is_some_and(|s| s.pending_any());
    #[cfg(not(feature = "screenshot"))]
    {
        let _ = world;
        false
    }
}

pub(super) fn pending(world: &World, id: u64) -> bool {
    #[cfg(feature = "screenshot")]
    return world
        .get_resource::<capture::Service>()
        .is_some_and(|s| s.pending(id));
    #[cfg(not(feature = "screenshot"))]
    {
        let _ = (world, id);
        false
    }
}

pub(super) fn start(world: &mut World, id: u64, path: String) -> Result<(), Diagnostic> {
    validate(&path)?;
    #[cfg(feature = "screenshot")]
    {
        if available(world) && super::plugin::render_waiting(world) {
            #[cfg(feature = "offscreen")]
            if world.contains_resource::<super::offscreen::OffscreenTarget>() {
                return Err(Diagnostic::new(
                    "render_initial_tick_required",
                    "offscreen capture requires one explicit initialization tick",
                ));
            }
            return Err(Diagnostic::new(
                "screenshot_window_unavailable",
                "primary window has no rendered surface before the first explicit tick",
            ));
        }
        capture::start(world, id, path)
    }
    #[cfg(not(feature = "screenshot"))]
    {
        let _ = (world, id);
        Err(Diagnostic::new(
            "screenshot_unavailable",
            "enable the screenshot feature in the application",
        ))
    }
}

pub(super) fn poll(world: &mut World) -> Vec<Message> {
    #[cfg(feature = "screenshot")]
    return capture::poll(world);
    #[cfg(not(feature = "screenshot"))]
    {
        let _ = world;
        Vec::new()
    }
}

fn validate(path: &str) -> Result<(), Diagnostic> {
    if path.is_empty()
        || !path.ends_with(".png")
        || path.contains(['\\', '\0'])
        || path.as_bytes().get(1) == Some(&b':')
        || path.split('/').any(|part| matches!(part, "" | "." | ".."))
    {
        return Err(Diagnostic::new(
            "invalid_screenshot_path",
            "expected a normalized relative .png path",
        ));
    }
    Ok(())
}
