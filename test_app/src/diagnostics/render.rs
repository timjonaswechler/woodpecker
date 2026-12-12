//! Explicit own-device fault gates on technical extraction, including pause.
//! No application schedule, input or clock is advanced by this diagnostic.
use bevy::{
    prelude::*,
    render::{RenderApp, renderer::RenderDevice},
};
use woodpecker::session::Plugin;

pub(super) fn install_gate(app: &mut App) {
    let root = std::path::PathBuf::from(
        std::env::var_os("WOODPECKER_ARTIFACT_DIR").expect("controlled diagnostic root"),
    );
    let data = root.join("data");
    std::fs::create_dir_all(&data).expect("own diagnostic directory");
    let render = app.sub_app_mut(RenderApp);
    let mut extract = render.take_extract();
    let mut fired = false;
    render.set_extract(move |main, render| {
        if !fired && let Ok(phase) = std::fs::read_to_string(data.join("render-loss")) {
            let warp_running = Plugin::warp_progress(main).is_some();
            let capture_pending = Plugin::capture_pending(main);
            let admitted = match phase.as_str() {
                "warp" => warp_running,
                "capture" => capture_pending,
                "pause" => !warp_running && !capture_pending,
                _ => false,
            };
            if admitted {
                std::fs::write(data.join("render-loss-observed.json"), serde_json::to_vec(&serde_json::json!({
                    "phase":phase, "warp_running":warp_running, "capture_pending":capture_pending,
                    "elapsed":main.resource::<Time>().elapsed_secs_f64(),
                })).unwrap()).expect("own diagnostic observation");
                fired = true;
                // Real destruction of this process's logical device only.
                // The ordinary product renderer must observe and report it.
                main.resource::<RenderDevice>().wgpu_device().destroy();
            }
        }
        if let Some(extract) = extract.as_mut() {
            extract(main, render);
        }
    });
}
