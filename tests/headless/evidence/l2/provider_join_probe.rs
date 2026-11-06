// Supplemental real-SDK I/O fault. Same original owners, not replacement assertions.
#[path = "../../tests/rust/support/mod.rs"]
mod original_support;
mod support {
    pub use crate::original_support::*;
    pub fn sdk_finish(
        owner: &str,
        session: woodpecker::session::Session,
        artifact: &std::path::Path,
        durable: Vec<(std::path::PathBuf, Vec<u8>)>,
    ) {
        crate::original_support::sdk_finish(owner, session, artifact, durable);
        if owner == "rust::local_provider" {
            // The genuine SDK Drop/Join has returned before this owned I/O fault.
            std::fs::write(artifact.join("outside/late-after-join"), b"unexpected late file").unwrap();
        }
    }
}
#[path = "../../tests/rust/test_report_signature.rs"]
mod report_signature;
#[path = "../../tests/rust/test_pending_drop.rs"]
mod pending_drop;
#[path = "../../tests/rust/test_history.rs"]
mod history;
#[path = "../../tests/rust/test_local_provider.rs"]
mod local_provider;
