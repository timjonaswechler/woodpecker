//! Explicit bounded gates at real correlated readback/encoder/publication points.
use bevy::prelude::*;
use std::{
    io::Write,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use woodpecker::session::Plugin;

pub(super) fn install(app: &mut App) {
    let root =
        std::path::PathBuf::from(std::env::var_os("WOODPECKER_ARTIFACT_DIR").unwrap()).join("data");
    std::fs::create_dir_all(&root).unwrap();
    let journal = Arc::new(Mutex::new(
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(root.join("capture-events.jsonl"))
            .unwrap(),
    ));
    Plugin::observe_captures(app, move |event| {
        let event = serde_json::to_value(event).unwrap();
        {
            let mut journal = journal.lock().unwrap();
            let mut bytes = serde_json::to_vec(&event).unwrap();
            bytes.push(b'\n');
            journal.write_all(&bytes).unwrap();
            journal.flush().unwrap();
        }
        let Ok(bytes) = std::fs::read(root.join("capture-gate.json")) else {
            return;
        };
        let gate: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        if gate["path"] == event["path"]
            && event["phase"] == "terminating"
            && gate["release_on_termination"] == true
        {
            std::fs::write(
                root.join("capture-gate-release"),
                b"release at observed render failure\n",
            )
            .unwrap();
            std::fs::write(
                root.join("capture-fatal-release.json"),
                serde_json::to_vec(&event).unwrap(),
            )
            .unwrap();
            return;
        }
        if gate["path"] != event["path"] || gate["phase"] != event["phase"] {
            return;
        }
        let next = root.join("capture-gate-observed.next");
        std::fs::write(&next, serde_json::to_vec(&event).unwrap()).unwrap();
        std::fs::rename(next, root.join("capture-gate-observed.json")).unwrap();
        // Deliberately longer than the original30s publication deadline to
        // prove that cut. This diagnostic never extends the product deadline.
        let until = Instant::now() + Duration::from_secs(40);
        while !root.join("capture-gate-release").is_file() {
            assert!(Instant::now() < until, "Explicit own capture gate expired");
            std::thread::sleep(Duration::from_millis(1));
        }
    });
}
