//! Supplemental real-app capture/owner combinations; no extra original owner.
use super::*;

fn capture_result<T: DeserializeOwned>(
    session: &mut Session,
    pending: &mut session::Pending<T>,
    until: Instant,
) -> Result<T, Error> {
    loop {
        assert!(
            Instant::now() < until,
            "One absolute capture observation budget; no resubmission"
        );
        if let Some(value) = session.try_receive(pending)? {
            return Ok(value);
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}
fn marker(root: &Path) -> Value {
    let until = Instant::now() + Duration::from_secs(15);
    loop {
        if let Ok(bytes) = fs::read(root.join("data/capture-gate-observed.json")) {
            return serde_json::from_slice(&bytes).unwrap();
        }
        assert!(
            Instant::now() < until,
            "Actual capture phase observation deadline"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}
fn release(root: &Path) {
    fs::write(
        root.join("data/capture-gate-release"),
        b"release original capture\n",
    )
    .unwrap();
}
fn png(bytes: &[u8]) {
    assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
    assert_eq!(
        (
            u32::from_be_bytes(bytes[16..20].try_into().unwrap()),
            u32::from_be_bytes(bytes[20..24].try_into().unwrap())
        ),
        (1440, 900)
    );
    assert_eq!((bytes[24], bytes[25]), (8, 2));
}
fn validate_events(root: &Path, id: u64, path: &str, minimum: usize) -> Vec<Value> {
    let bytes = fs::read_to_string(root.join("data/capture-events.jsonl")).unwrap();
    assert!(bytes.ends_with('\n'));
    let events = bytes
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|value| value["request_id"] == id)
        .collect::<Vec<_>>();
    assert!(events.len() >= minimum && events.len() <= 4);
    let phases = events
        .iter()
        .map(|event| event["phase"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        phases,
        ["readback_queued", "encoding", "staged", "terminating"][..phases.len()]
    );
    for event in &events {
        assert_eq!(event["path"], path);
        assert_eq!(event["world"], events[0]["world"]);
        assert_eq!(event["entity_bits"], events[0]["entity_bits"]);
        assert_eq!(event["target"], events[0]["target"]);
        assert!(event["target"].as_str().unwrap().starts_with("image:"));
    }
    events
}

pub(super) fn run(config: &Path, root: &Path, mode: &str) {
    assert!(matches!(
        mode,
        "capture-stop"
            | "capture-shutdown"
            | "capture-pending-drop"
            | "capture-drop"
            | "capture-deadline"
            | "capture-fatal"
            | "capture-io"
            | "capture-queue"
    ));
    let path = root.join("session");
    let extras = if mode == "capture-fatal" {
        vec!["--woodpecker-capture-gate", "--woodpecker-render-loss-gate"]
    } else {
        vec!["--woodpecker-capture-gate"]
    };
    let mut session = Session::start(configuration(config, &path, &extras)).unwrap();
    let process = process(&path);
    let capabilities = profile(&session);
    let readiness = loaded(&mut session);
    capture(&mut session, "captures/healthy.png");
    let active = "captures/active.png";
    let phase = if matches!(
        mode,
        "capture-deadline" | "capture-fatal" | "capture-io" | "capture-queue"
    ) {
        "staged"
    } else {
        "encoding"
    };
    fs::write(
        path.join("data/capture-gate.json"),
        serde_json::to_vec(
            &json!({"path":active,"phase":phase,"release_on_termination":mode=="capture-fatal"}),
        )
        .unwrap(),
    )
    .unwrap();
    let preserve = matches!(mode, "capture-deadline" | "capture-fatal");
    if preserve {
        fs::write(path.join(active), b"owned previous final").unwrap();
    }
    let mut warp_token = if mode == "capture-stop" {
        Some(
            session
                .send(warp::Start {
                    ticks: 600,
                    pace: Some(warp::Pace::TicksPerSecond { target: 2.0 }),
                })
                .unwrap(),
        )
    } else {
        None
    };
    let mut pending = Some(session.send(screenshot::Capture::new(active)).unwrap());
    let id = pending.as_ref().unwrap().request_id().as_u64();
    let until = Instant::now() + Duration::from_secs(35);
    let gate = marker(&path);
    assert_eq!(gate["request_id"], id);
    assert_eq!(gate["phase"], phase);
    assert!(
        session
            .try_receive(pending.as_mut().unwrap())
            .unwrap()
            .is_none(),
        "Actual phase must precede outcome"
    );
    let mut result = json!({"kind":"capture","mode":mode,"capabilities":capabilities,
        "pids":[process.0],"groups":[process.1],"readiness_ticks":readiness,"request_id":id,"observed":gate});
    if phase == "staged" {
        let files = fs::read_dir(path.join("captures"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                path.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with(".woodpecker-")
            })
            .collect::<Vec<_>>();
        assert_eq!(files.len(), 1, "One actual fully staged original PNG");
        let bytes = fs::read(&files[0]).unwrap();
        png(&bytes);
        fs::write(root.join("staged-observed.png"), bytes).unwrap();
        result["staging_observed"] = json!(true);
    }
    if mode == "capture-drop" {
        // The helper only releases this bounded gate; it owns no Session and
        // cannot substitute an image, outcome or join. The caller really Drops.
        let own = path.clone();
        let releasing = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            release(&own);
        });
        drop(session);
        releasing.join().unwrap();
        gone(process);
        assert_eq!(pending.as_ref().unwrap().request_id().as_u64(), id);
        let files = tree(&path.join("captures"));
        for entry in fs::read_dir(path.join("captures")).unwrap() {
            let p = entry.unwrap().path();
            assert!(!p.file_name().unwrap().to_string_lossy().ends_with(".tmp"));
            png(&fs::read(p).unwrap());
        }
        result["events"] = json!(validate_events(&path, id, active, 2));
        result["capture_outcome"] =
            json!({"kind":"session_dropped","result_unavailable":true,"not_cancellation":true});
        result["final_file_count"] = json!(files.as_object().unwrap().len() - 1);
        result["validated"] = json!(true);
        result["joined"] = json!(true);
        fs::write(
            root.join("sdk-result.json"),
            serde_json::to_vec_pretty(&result).unwrap(),
        )
        .unwrap();
        return;
    }
    if matches!(mode, "capture-shutdown" | "capture-pending-drop") {
        assert!(
            matches!(session.shutdown(),Err(Error::ShutdownBlocked {ref code,..}) if code=="shutdown_commands_pending")
        );
    }
    if mode == "capture-stop" {
        assert!(call(&mut session, warp::Stop {}).was_running);
        let finished = take(&mut session, warp_token.as_mut().unwrap(), 30).unwrap();
        assert_eq!(finished.requested_ticks, 600);
        assert_eq!(finished.outcome, warp::Outcome::Stopped);
        assert!(finished.executed_ticks < 600);
        result["warp"] = serde_json::to_value(finished).unwrap();
    }
    let clocks_at_gate = clocks(&mut session);
    let mut queued = if mode == "capture-queue" {
        Some(
            session
                .send(screenshot::Capture::new("captures/queued.png"))
                .unwrap(),
        )
    } else {
        None
    };
    let mut next_after_rejections = None;
    if mode == "capture-pending-drop" {
        let mut barrier = session.send(warp::Stop {}).unwrap();
        next_after_rejections = Some(barrier.request_id().as_u64() + 1);
        assert!(!take(&mut session, &mut barrier, 30).unwrap().was_running);
        drop(pending.take());
        assert!(
            matches!(session.shutdown(),Err(Error::ShutdownBlocked {ref code,..}) if code=="shutdown_commands_pending")
        );
    }
    if mode == "capture-deadline" {
        std::thread::sleep(Duration::from_millis(31_000));
    }
    let mut primary = None;
    if mode == "capture-fatal" {
        fs::write(path.join("data/render-loss"), b"capture").unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if let Some(session::Event::Ended {
                reason: session::EndReason::RenderFailed { error },
            }) = session.try_receive_event().unwrap()
            {
                primary = Some(error.code);
                break;
            }
            assert!(
                Instant::now() < deadline,
                "Writer-held fatal must remain observable"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }
    if mode == "capture-io" {
        fs::create_dir(path.join(active)).unwrap();
        fs::write(
            path.join(active).join("sentinel"),
            b"own directory sentinel",
        )
        .unwrap();
    }
    release(&path);
    if mode == "capture-pending-drop" {
        loop {
            let history = session.history();
            let completed = history.iter().find(|entry| {
                entry.command == command::Command::Screenshot(screenshot::Capture::new(active))
            });
            if completed.is_some_and(|entry| {
                matches!(entry.outcome, session::history::Outcome::Completed { .. })
            }) {
                break;
            }
            assert!(
                Instant::now() < until,
                "Dropped Pending must still finish without resubmission"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
        png(&fs::read(path.join(active)).unwrap());
        let mut next = session.send(warp::Stop {}).unwrap();
        assert_eq!(Some(next.request_id().as_u64()), next_after_rejections);
        assert!(!take(&mut session, &mut next, 30).unwrap().was_running);
        result["capture_outcome"] = json!({"kind":"abandoned_completed","not_cancellation":true});
    } else {
        let output = capture_result(&mut session, pending.as_mut().unwrap(), until);
        if let Some(ref primary) = primary {
            let error = output.unwrap_err();
            assert_eq!(error.code(), primary);
            result["capture_outcome"] = json!({"kind":"failed","code":error.code()});
        } else if matches!(mode, "capture-deadline" | "capture-io") {
            let error = output.unwrap_err();
            assert_eq!(error.code(), "screenshot_failed");
            result["capture_outcome"] =
                json!({"kind":"failed","code":error.code(),"message":error.message()});
        } else {
            let output = output.unwrap();
            assert_eq!((output.width, output.height), (1440, 900));
            png(&fs::read(path.join(active)).unwrap());
            result["capture_outcome"] = json!({"kind":"completed","output":output});
        }
    }
    if let Some(ref mut queued) = queued {
        let output = capture_result(&mut session, queued, until).unwrap();
        assert_eq!(output.path, "captures/queued.png");
        png(&fs::read(path.join("captures/queued.png")).unwrap());
        let events = validate_events(
            &path,
            queued.request_id().as_u64(),
            "captures/queued.png",
            3,
        );
        assert_ne!(
            events[0]["entity_bits"], gate["entity_bits"],
            "A stale entity generation cannot own B"
        );
        result["queued_events"] = json!(events);
    }
    if primary.is_none() {
        assert_eq!(clocks(&mut session), clocks_at_gate);
        session.shutdown().unwrap();
    }
    drop(session);
    gone(process);
    if primary.is_some() {
        let released: Value = serde_json::from_slice(
            &fs::read(path.join("data/capture-fatal-release.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(released["phase"], "terminating");
        assert_eq!(released["request_id"], id);
    }
    if preserve {
        assert_eq!(
            fs::read(path.join(active)).unwrap(),
            b"owned previous final"
        );
    }
    if mode == "capture-io" {
        assert_eq!(
            fs::read(path.join(active).join("sentinel")).unwrap(),
            b"own directory sentinel"
        );
    }
    for entry in fs::read_dir(path.join("captures")).unwrap() {
        assert!(
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with(".tmp")
        );
    }
    result["events"] = json!(validate_events(&path, id, active, 3));
    result["primary"] = json!(primary);
    result["validated"] = json!(true);
    result["joined"] = json!(true);
    fs::write(
        root.join("sdk-result.json"),
        serde_json::to_vec_pretty(&result).unwrap(),
    )
    .unwrap();
}
