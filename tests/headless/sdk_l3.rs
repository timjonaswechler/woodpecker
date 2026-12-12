//! Explicit supplemental real-app SDK proof, not an eleventh original Rust owner.
//! This example links the renderer-free facade to the same public SDK sources.
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use woodpecker::{
    command::{self, input, inspect, screenshot, tick::warp},
    session::{self, Error, Session},
};
use woodpecker_host as woodpecker;

const TICKS: &str = "test_app::woodpecker::SimulationTicks";
const PLAYER: &str = "test_app::player::Player";
const TIME: &str = "bevy_time::time::Time<()>";
const REAL: &str = "test_app::diagnostics::clock::RealSnapshot";
const SETTINGS: &str = "test_app::app::settings::Settings";
const KEYS: &str = "bevy_input::button_input::ButtonInput<bevy_input::keyboard::KeyCode>";

#[derive(Deserialize)]
struct Configuration {
    launch: session::launch::Config,
    tick: command::tick::Config,
    startup: session::startup::Config,
    report: woodpecker::report::Config,
}

fn configuration(path: &Path, output: &Path, arguments: &[&str]) -> session::Config {
    let mut file: Configuration = toml::from_str(&fs::read_to_string(path).unwrap()).unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    file.launch.manifest_path = root.join(file.launch.manifest_path);
    assert!(
        file.launch.executable.as_ref().unwrap().is_file(),
        "Prepared app required"
    );
    assert!(file.launch.no_default_features);
    assert_eq!(
        file.launch.headless,
        Some(session::launch::Headless {
            width: 1440,
            height: 900,
            scale_factor: 1.0
        })
    );
    assert_eq!(
        serde_json::to_value(&file.startup).unwrap(),
        json!({"kind":"manual"})
    );
    file.launch.arguments.extend(
        [
            "--woodpecker-diagnostics",
            "--woodpecker-process-probe",
            "--woodpecker-clock-snapshot",
        ]
        .map(str::to_owned),
    );
    file.launch
        .arguments
        .extend(arguments.iter().map(|argument| (*argument).to_owned()));
    session::Config {
        launch: file.launch,
        tick: file.tick,
        startup: file.startup,
        report: file.report,
        artifact_dir: output.to_owned(),
    }
}

fn take<T: DeserializeOwned>(
    session: &mut Session,
    pending: &mut session::Pending<T>,
    seconds: u64,
) -> Result<T, Error> {
    let until = Instant::now() + Duration::from_secs(seconds);
    loop {
        if let Some(value) = session.try_receive(pending)? {
            return Ok(value);
        }
        assert!(
            Instant::now() < until,
            "Accepted SDK outcome unconfirmed; no resubmission"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}
fn call<C: command::Request>(s: &mut Session, command: C) -> C::Output {
    let mut pending = s.send(command).unwrap();
    take(s, &mut pending, 30).unwrap()
}
fn query(path: &str) -> inspect::Command {
    inspect::Command::Resources {
        selector: inspect::Selector::Type {
            type_path: path.into(),
        },
        projection: inspect::Projection::Value {},
    }
}
fn value(output: inspect::Output, path: &str) -> Value {
    let [
        inspect::Item::Resource {
            result:
                inspect::Result::Value {
                    type_path,
                    value: inspect::Value::Readable { value },
                },
        },
    ] = output.items.as_slice()
    else {
        panic!(
            "Expected readable resource {path}: {}",
            serde_json::to_string(&output).unwrap()
        );
    };
    assert_eq!(type_path, path);
    value.clone()
}
fn resource(s: &mut Session, path: &str) -> Value {
    value(call(s, query(path)), path)
}
fn warp(s: &mut Session, ticks: u64) {
    let result = call(s, warp::Start { ticks, pace: None });
    assert_eq!(
        (
            result.requested_ticks,
            result.executed_ticks,
            result.outcome
        ),
        (ticks, ticks, warp::Outcome::Completed)
    );
}
fn loaded(s: &mut Session) -> u64 {
    let until = Instant::now() + Duration::from_secs(10);
    for ticks in 0..=120 {
        assert!(
            Instant::now() < until,
            "Original explicit readiness <=120 ticks/10s"
        );
        match resource(s, "test_app::level::LevelLoad").as_str() {
            Some("Ready") => return ticks,
            Some("Loading") if ticks < 120 => warp(s, 1),
            value => panic!("Actual scene did not load under its original budget: {value:?}"),
        }
    }
    unreachable!()
}
fn clocks(s: &mut Session) -> Value {
    json!({"ticks":resource(s,TICKS),"time":resource(s,TIME),"real":resource(s,REAL),
        "virtual":resource(s,"bevy_time::time::Time<bevy_time::virt::Virtual>"),
        "fixed":resource(s,"bevy_time::time::Time<bevy_time::fixed::Fixed>")})
}
fn profile(s: &Session) -> Value {
    let caps = serde_json::to_value(s.capabilities()).unwrap();
    assert_eq!(
        caps["headless"],
        json!({"width":1440,"height":900,"scale_factor":1.0})
    );
    assert_eq!(
        caps["render_profile"],
        json!({"backend":"metal","device_type":"integrated_gpu",
        "adapter":"Apple M1 Pro","format":"rgba8_unorm_srgb","width":1440,"height":900,
        "scale_factor":1.0,"sample_count":1,"ui":true})
    );
    caps
}
fn capture(s: &mut Session, path: &str) {
    let mut pending = s.send(screenshot::Capture::new(path)).unwrap();
    let output = take(s, &mut pending, 35).unwrap();
    assert_eq!(
        (output.width, output.height, output.overwritten),
        (1440, 900, false)
    );
}
fn process(root: &Path) -> (i32, i32) {
    let until = Instant::now() + Duration::from_secs(15);
    let bytes = loop {
        if let Ok(bytes) = fs::read(root.join("process-probe.json")) {
            break bytes;
        }
        assert!(Instant::now() < until, "Actual app PID probe");
        std::thread::sleep(Duration::from_millis(5));
    };
    let id: Value = serde_json::from_slice(&bytes).unwrap();
    let pid = i32::try_from(id["pid"].as_i64().unwrap()).unwrap();
    assert!(pid > 1);
    let mut current = pid;
    for _ in 0..16 {
        let result = std::process::Command::new("ps")
            .args(["-p", &current.to_string(), "-o", "ppid=", "-o", "command="])
            .output()
            .unwrap();
        assert!(result.status.success());
        let text = String::from_utf8(result.stdout).unwrap();
        let mut words = text.split_whitespace();
        let parent: i32 = words.next().unwrap().parse().unwrap();
        if current == pid {
            assert!(words.collect::<Vec<_>>().join(" ").contains("test_app"));
        }
        if parent == std::process::id() as i32 {
            // SAFETY: existence/group queries only on this verified live descendant.
            let group = unsafe { libc::getpgid(pid) };
            assert!(group > 1 && group != unsafe { libc::getpgrp() });
            return (pid, group);
        }
        current = parent;
    }
    panic!("PID was not a descendant of this SDK owner")
}
fn gone((pid, group): (i32, i32)) {
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        // SAFETY: signal zero is only an existence query; never kill a foreign/reused identity.
        let p = unsafe { libc::kill(pid, 0) } == -1
            && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
        let g = unsafe { libc::kill(-group, 0) } == -1
            && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
        if p && g {
            return;
        }
        assert!(
            Instant::now() < until,
            "Actual app/group disappearance unconfirmed"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}
fn tree(root: &Path) -> Value {
    fn visit(root: &Path, path: &Path, files: &mut serde_json::Map<String, Value>) {
        let metadata = fs::symlink_metadata(path).unwrap();
        let key = path
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .to_string();
        if metadata.file_type().is_symlink() {
            files.insert(key, json!({"symlink":fs::read_link(path).unwrap()}));
        } else if metadata.is_file() {
            files.insert(key, json!({"bytes":fs::read(path).unwrap()}));
        } else {
            assert!(
                metadata.is_dir(),
                "No FIFO/special file may enter a durable snapshot"
            );
            files.insert(key, json!({"directory":true}));
            let mut paths = fs::read_dir(path)
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .collect::<Vec<_>>();
            paths.sort();
            for path in paths {
                visit(root, &path, files);
            }
        }
    }
    let mut files = serde_json::Map::new();
    if root.exists() || root.is_symlink() {
        visit(root, root, &mut files);
    }
    Value::Object(files)
}

fn isolation(config: &Path, root: &Path, phase: &str) {
    assert!(matches!(phase, "warp" | "capture" | "pause"));
    let ar = root.join("a");
    let br = root.join("b");
    let mut a = Session::start(configuration(
        config,
        &ar,
        &["--woodpecker-render-loss-gate"],
    ))
    .unwrap();
    let mut b = Session::start(configuration(
        config,
        &br,
        &["--woodpecker-render-loss-gate"],
    ))
    .unwrap();
    let pa = process(&ar);
    let pb = process(&br);
    assert_ne!(pa.0, pb.0);
    assert_ne!(pa.1, pb.1);
    let ca = profile(&a);
    let cb = profile(&b);
    assert_eq!(ca, cb);
    // Genuine fresh nulltick Sessions, equal request numbers, different outputs,
    // and foreign-Pending rejection at the public SDK seam.
    let mut qa = a.send(query(SETTINGS)).unwrap();
    let mut qb = b.send(query(TICKS)).unwrap();
    assert_eq!(qa.request_id(), qb.request_id());
    let collision = qa.request_id().as_u64();
    assert!(matches!(
        b.try_receive(&mut qa),
        Err(Error::InvalidPending { .. })
    ));
    assert!(matches!(
        a.try_receive(&mut qb),
        Err(Error::InvalidPending { .. })
    ));
    assert_eq!(
        value(take(&mut b, &mut qb, 30).unwrap(), TICKS),
        json!({"ticks":0})
    );
    assert_eq!(
        value(take(&mut a, &mut qa, 30).unwrap(), SETTINGS)["player_name"],
        "Woodpecker-Abnahme"
    );
    assert!(matches!(
        a.try_receive(&mut qa),
        Err(Error::InvalidPending { .. })
    ));
    assert_eq!(resource(&mut a, TICKS), json!({"ticks":0}));
    let ready_a = loaded(&mut a);
    let ready_b = loaded(&mut b);
    capture(&mut a, "isolation/healthy.png");
    capture(&mut b, "isolation/healthy.png");
    let frozen_a = tree(&ar.join("isolation"));
    let before = clocks(&mut b);
    let player = resource(&mut b, PLAYER);
    let settings = resource(&mut b, SETTINGS);
    let workspace_b = tree(&br.join("workspace"));
    let input: input::keyboard::Press =
        serde_json::from_value(json!({"key":"arrow_right"})).unwrap();
    call(&mut b, input);
    assert_eq!(resource(&mut b, KEYS)["pressed"], json!([]));
    let history_before = serde_json::to_value(b.history()).unwrap();
    let mut pending_warp = None;
    let mut pending_capture = None;
    fs::write(ar.join("data/render-loss"), phase).unwrap();
    match phase {
        "warp" => {
            pending_warp = Some(
                a.send(warp::Start {
                    ticks: 600,
                    pace: Some(warp::Pace::TicksPerSecond { target: 2.0 }),
                })
                .unwrap(),
            );
        }
        "capture" => {
            pending_capture = Some(
                a.send(screenshot::Capture::new("isolation/must-not-publish.png"))
                    .unwrap(),
            );
        }
        _ => {}
    }
    let until = Instant::now() + Duration::from_secs(15);
    let mut events = Vec::new();
    let primary = loop {
        if let Some(event) = a.try_receive_event().unwrap() {
            let terminal = match &event {
                session::Event::Ended {
                    reason: session::EndReason::RenderFailed { error },
                } => Some(error.code.clone()),
                session::Event::Ended { reason } => panic!("Wrong terminal reason: {reason:?}"),
                _ => None,
            };
            events.push(serde_json::to_value(&event).unwrap());
            if let Some(code) = terminal {
                break code;
            }
        }
        assert!(
            Instant::now() < until,
            "A device loss must independently terminate its SDK Session"
        );
        std::thread::sleep(Duration::from_millis(5));
    };
    assert!(matches!(
        primary.as_str(),
        "render_device_lost" | "render_panicked"
    ));
    if let Some(mut pending) = pending_warp {
        let error = take(&mut a, &mut pending, 30).unwrap_err();
        assert_eq!(error.code(), primary);
    }
    if let Some(mut pending) = pending_capture {
        let error = take(&mut a, &mut pending, 35).unwrap_err();
        assert!(error.code() == primary || error.code() == "screenshot_failed");
    }
    assert_eq!(serde_json::to_value(a.capabilities()).unwrap(), ca);
    assert!(matches!(a.send(warp::Stop {}), Err(Error::Ended)));
    assert!(!ar.join("isolation/must-not-publish.png").exists());
    assert_eq!(tree(&ar.join("isolation")), frozen_a);
    assert_eq!(clocks(&mut b), before);
    assert_eq!(resource(&mut b, PLAYER), player);
    assert_eq!(resource(&mut b, SETTINGS), settings);
    assert_eq!(tree(&br.join("workspace")), workspace_b);
    assert_eq!(resource(&mut b, KEYS)["pressed"], json!([]));
    capture(&mut b, "isolation/after-a-loss.png");
    assert_eq!(
        fs::read(br.join("isolation/healthy.png")).unwrap(),
        fs::read(br.join("isolation/after-a-loss.png")).unwrap()
    );
    assert_eq!(clocks(&mut b), before);
    warp(&mut b, 1);
    assert_ne!(resource(&mut b, PLAYER)["position"], player["position"]);
    assert_eq!(resource(&mut b, KEYS)["pressed"], json!(["ArrowRight"]));
    capture(&mut b, "isolation/after-own-input.png");
    assert_ne!(
        fs::read(br.join("isolation/healthy.png")).unwrap(),
        fs::read(br.join("isolation/after-own-input.png")).unwrap()
    );
    let input: input::keyboard::Release =
        serde_json::from_value(json!({"key":"arrow_right"})).unwrap();
    call(&mut b, input);
    warp(&mut b, 1);
    assert_eq!(
        resource(&mut b, TICKS)["ticks"].as_u64(),
        Some(before["ticks"]["ticks"].as_u64().unwrap() + 2)
    );
    let mut last = b.send(warp::Stop {}).unwrap();
    let last_b_id = last.request_id().as_u64();
    assert!(last_b_id > collision);
    assert!(!take(&mut b, &mut last, 30).unwrap().was_running);
    let after_history = serde_json::to_value(b.history()).unwrap();
    assert!(
        after_history
            .as_array()
            .unwrap()
            .iter()
            .all(|entry| entry["outcome"]["status"] == "completed")
    );
    assert_eq!(
        b.history().last().unwrap().command,
        command::Command::Stop(warp::Stop {})
    );
    let a_history = serde_json::to_value(a.history()).unwrap();
    assert_eq!(serde_json::to_value(b.capabilities()).unwrap(), cb);
    assert!(
        matches!(b.try_receive_event(), Ok(None)),
        "A must not signal/terminate B"
    );
    let frozen_b = tree(&br.join("isolation"));
    b.shutdown().unwrap();
    // SDK shutdown response is not a physical join. Drop actually joins the
    // coordinator; independent process/group queries follow it.
    drop(a);
    drop(b);
    gone(pa);
    gone(pb);
    assert_eq!(tree(&ar.join("isolation")), frozen_a);
    assert_eq!(tree(&br.join("isolation")), frozen_b);
    let observed: Value =
        serde_json::from_slice(&fs::read(ar.join("data/render-loss-observed.json")).unwrap())
            .unwrap();
    assert_eq!(observed["phase"], phase);
    assert_eq!(observed["warp_running"], phase == "warp");
    assert_eq!(observed["capture_pending"], phase == "capture");
    fs::write(
        root.join("sdk-result.json"),
        serde_json::to_vec_pretty(&json!({"validated":true,"joined":true,
        "phase":phase,"pids":[pa.0,pb.0],"groups":[pa.1,pb.1],"capabilities":[ca,cb],
        "collision":collision,"readiness_ticks":[ready_a,ready_b],"primary":primary,
        "observed":observed,"events":events,"b_before":before,"b_history_before":history_before,
        "last_b_id":last_b_id,"a_history":a_history,"b_history":after_history}))
        .unwrap(),
    )
    .unwrap();
}

fn asset_state(session: &mut Session) -> Value {
    json!({"player":resource(session,PLAYER),"view":resource(session,"test_app::player::camera::ViewState"),
        "settings":resource(session,SETTINGS),"keys":resource(session,KEYS),
        "flow":resource(session,"test_app::app::flow::GameFlow")})
}

fn assets(config: &Path, root: &Path, loss: bool, kind: &str) {
    const PROBE: &str = "test_app::diagnostics::assets::Snapshot";
    let path = root.join("session");
    let mut session = Session::start(configuration(
        config,
        &path,
        &[
            "--woodpecker-asset-probe",
            "--woodpecker-asset-kind",
            kind,
            "--woodpecker-clock",
            "paused",
        ],
    ))
    .unwrap();
    let process = process(&path);
    let capabilities = profile(&session);
    let readiness = loaded(&mut session);
    capture(&mut session, "assets/baseline.png");
    let before = resource(&mut session, PROBE);
    fs::write(
        root.join("asset-before.json"),
        serde_json::to_vec_pretty(&before).unwrap(),
    )
    .unwrap();
    if kind == "gizmo" {
        assert_eq!(
            before["target_path"],
            "test_app::player::model::update_model/default-circle"
        );
    } else if kind == "shader" {
        assert!(
            before["target_path"]
                .as_str()
                .unwrap()
                .ends_with("/render/pbr.wesl")
        );
    } else if kind == "image" {
        assert!(
            before["target_path"]
                .as_str()
                .unwrap()
                .starts_with("ui/stations/board")
        );
    } else {
        assert_eq!(
            before["target_path"],
            "meshes/environment/courtyard.gltf#Material1"
        );
    }
    assert!(before["target_entity_references"].as_u64().unwrap() > 0);
    assert_eq!(before["generation"], 0);
    let state = asset_state(&mut session);
    let mut observations = Vec::new();
    let mut generation = 0;
    for (operation, ticks) in [64, 512].into_iter().enumerate() {
        if loss && operation > 0 {
            break;
        }
        generation += ticks;
        fs::write(path.join("data/asset-command.json"),serde_json::to_vec(&json!({
            "operation":operation+1,"asset":kind,"ticks":ticks,"generation":generation,"drop":loss})).unwrap()).unwrap();
        let clock_before = clocks(&mut session);
        warp(&mut session, ticks);
        capture(&mut session, &format!("assets/changed-{generation}.png"));
        let snapshot = resource(&mut session, PROBE);
        assert_eq!(snapshot["target_id"], before["target_id"]);
        assert_eq!(snapshot["generation"], generation);
        assert_eq!(snapshot["remaining"], 0);
        assert_eq!(snapshot["app_version"], generation);
        assert_eq!(
            asset_state(&mut session),
            state,
            "No unrelated game/input/camera state may change"
        );
        let clock_after = clocks(&mut session);
        assert_eq!(
            clock_after["ticks"]["ticks"].as_u64(),
            Some(clock_before["ticks"]["ticks"].as_u64().unwrap() + ticks)
        );
        assert_eq!(clock_after["virtual"], clock_before["virtual"]);
        assert_eq!(clock_after["fixed"], clock_before["fixed"]);
        assert_eq!(clock_after["time"], clock_before["time"]);
        let real_before =
            (clock_before["real"]["elapsed"].as_f64().unwrap() * 1_000_000_000.).round() as u64;
        let real_after =
            (clock_after["real"]["elapsed"].as_f64().unwrap() * 1_000_000_000.).round() as u64;
        assert_eq!(real_after - real_before, ticks * 16_666_667);
        let app_events = snapshot["app_target_events"].as_array().unwrap();
        if kind == "gizmo" {
            assert!(app_events.iter().any(|value| value == "modified"));
        } else {
            assert!(
                app_events.iter().any(|value| value == "removed")
                    && app_events.iter().any(|value| value == "added")
            );
        }
        let reader_oracle = snapshot["render_version"].as_u64() == Some(generation)
            && snapshot["render_target_events"]
                .as_array()
                .unwrap()
                .iter()
                .any(|value| {
                    value
                        == if kind == "gizmo" {
                            "modified"
                        } else {
                            "removed"
                        }
                });
        assert_eq!(
            reader_oracle, !loss,
            "Independent render reader must detect deliberate stream loss"
        );
        if loss {
            assert_eq!(snapshot["dropped_generation"], generation);
        }
        let bytes = fs::read(path.join(format!("assets/changed-{generation}.png"))).unwrap();
        for index in 0..4 {
            let name = format!("assets/idle-{generation}-{index}.png");
            capture(&mut session, &name);
            assert_eq!(
                fs::read(path.join(name)).unwrap(),
                bytes,
                "Idle image pixels changed"
            );
            assert_eq!(clocks(&mut session), clock_after);
            assert_eq!(
                resource(&mut session, PROBE),
                snapshot,
                "Idle asset reader/cursor changed"
            );
            assert_eq!(asset_state(&mut session), state);
        }
        observations.push(
            json!({"ticks":ticks,"generation":generation,"snapshot":snapshot,
            "clocks":clock_after,"reader_oracle":reader_oracle}),
        );
    }
    let final_files = tree(&path.join("assets"));
    session.shutdown().unwrap();
    drop(session);
    gone(process);
    assert_eq!(
        tree(&path.join("assets")),
        final_files,
        "Bytes/file set changed after actual SDK/app join"
    );
    fs::write(root.join("sdk-result.json"),serde_json::to_vec_pretty(&json!({"validated":true,"joined":true,
        "kind":"assets","asset_kind":kind,"loss":loss,"pids":[process.0],"groups":[process.1],"capabilities":capabilities,
        "readiness_ticks":readiness,"before":before,"observations":observations})).unwrap()).unwrap();
}

#[path = "sdk_capture.rs"]
mod capture_proofs;

fn main() {
    assert_eq!(
        std::env::var("WOODPECKER_TEST_RENDERED").as_deref(),
        Ok("1"),
        "Explicit real Metal permission required"
    );
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    assert_eq!(args.len(), 3, "headless-l3-sdk CONFIG OUTPUT PHASE");
    let config = PathBuf::from(&args[0]);
    let root = PathBuf::from(&args[1]);
    assert!(config.is_absolute() && root.is_absolute() && !root.exists() && !root.is_symlink());
    fs::create_dir_all(&root).unwrap();
    match args[2].as_str() {
        "assets" => assets(&config, &root, false, "material"),
        "assets-mesh" => assets(&config, &root, false, "mesh"),
        "assets-image" => assets(&config, &root, false, "image"),
        "assets-shader" => assets(&config, &root, false, "shader"),
        "assets-gizmo" => assets(&config, &root, false, "gizmo"),
        "asset-loss" => assets(&config, &root, true, "material"),
        phase if phase.starts_with("capture-") => capture_proofs::run(&config, &root, phase),
        phase => isolation(&config, &root, phase),
    }
}
