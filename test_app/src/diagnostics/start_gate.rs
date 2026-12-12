//! Bounded explicit pre-Ready gate for the real app, before session::Plugin.
use bevy::prelude::*;

pub(super) fn wait(app: &App, ticks: u64) {
    if !std::env::args().any(|argument| argument == "--woodpecker-pre-ready-gate") {
        return;
    }
    assert!(
        crate::woodpecker::enabled()
            && std::env::args().any(|argument| argument == "--woodpecker-diagnostics"),
        "Explicit controlled startup diagnostic required"
    );
    let root =
        std::path::PathBuf::from(std::env::var_os("WOODPECKER_ARTIFACT_DIR").unwrap()).join("data");
    std::fs::create_dir_all(&root).unwrap();
    let elapsed = app.world().resource::<Time>().elapsed();
    assert_eq!(ticks, 0);
    assert!(elapsed.is_zero());
    std::fs::write(
        root.join("pre-ready-entered.json"),
        serde_json::to_vec(&serde_json::json!({
            "pid":std::process::id(),"ticks":ticks,"elapsed_nanos":elapsed.as_nanos(),
            "session_plugin_installed":app.is_plugin_added::<woodpecker::session::Plugin>(),
        }))
        .unwrap(),
    )
    .unwrap();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !root.join("pre-ready-release").is_file() {
        assert!(
            std::time::Instant::now() < until,
            "Own pre-Ready diagnostic gate expired"
        );
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    std::fs::write(
        root.join("pre-ready-released.json"),
        b"released before plugin install\n",
    )
    .unwrap();
}
