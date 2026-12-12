//! Application-owned diagnostics on the existing offscreen capture lifetime.
use bevy::prelude::*;
use serde::Serialize;
use std::sync::Arc;

/// Actual service/encoder observation point; this is not a command outcome or join.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CapturePhase {
    ReadbackQueued,
    Encoding,
    Staged,
    /// Observed render failure: the app is draining its owned encoder before
    /// announcing RenderFailed to a host that may immediately kill the process.
    Terminating,
}

/// Read-only correlation carried by the original accepted capture.
/// Entity bits include its Bevy generation; target/path/world remain pinned.
#[derive(Clone, Debug, Serialize)]
pub struct CaptureObservation {
    pub phase: CapturePhase,
    pub request_id: u64,
    pub entity_bits: u64,
    pub world: String,
    pub target: String,
    pub path: String,
}

#[derive(Resource, Clone)]
pub(super) struct Observer {
    pub(super) world: String,
    callback: Arc<dyn Fn(CaptureObservation) + Send + Sync>,
}
impl Observer {
    pub(super) fn new(
        world: &World,
        callback: impl Fn(CaptureObservation) + Send + Sync + 'static,
    ) -> Self {
        Self {
            world: format!("{:?}", world.id()),
            callback: Arc::new(callback),
        }
    }
    pub(super) fn notify(&self, mut observation: CaptureObservation, phase: CapturePhase) {
        observation.phase = phase;
        (self.callback)(observation);
    }
}

pub(super) fn install(
    app: &mut App,
    callback: impl Fn(CaptureObservation) + Send + Sync + 'static,
) {
    assert!(
        app.world()
            .contains_resource::<crate::session::OffscreenTarget>(),
        "Capture diagnostics require explicit application-owned OffscreenTarget"
    );
    app.insert_resource(Observer::new(app.world(), callback));
}
