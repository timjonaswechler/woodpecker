use super::protocol::Message;
use super::*;
use std::time::{Duration, Instant};

// EOF can precede a natural process exit. Stop work while resolving it, but
// bound the wait for a child that closed a required pipe and remains alive.
const EOF_EXIT_TIMEOUT: Duration = Duration::from_secs(1);

#[cfg(test)]
#[path = "coordinator/tests/test_request_id_exhaustion.rs"]
mod test_request_id_exhaustion;

#[cfg(test)]
pub(super) struct TestControls {
    pub launched: Option<(
        process::Process,
        cap_std::fs::Dir,
        crate::report::Context,
        std::path::PathBuf,
    )>,
    pub next_id: u64,
    pub recorder: Option<recording::Recorder>,
    pub replay: Option<replay::Replay>,
    pub loop_checkpoint: Option<(mpsc::Receiver<()>, mpsc::Sender<()>)>,
}
#[cfg(test)]
impl Default for TestControls {
    fn default() -> Self {
        Self {
            launched: None,
            next_id: 1,
            recorder: None,
            replay: None,
            loop_checkpoint: None,
        }
    }
}

fn launch(
    config: &Config,
    cancel: &Arc<AtomicBool>,
) -> Result<
    (
        process::Process,
        cap_std::fs::Dir,
        crate::report::Context,
        std::path::PathBuf,
    ),
    Error,
> {
    let launch::Resolved {
        project,
        mut command,
        application,
        toolchain,
    } = config.launch.resolve(cancel)?;
    if cancel.load(Ordering::Acquire) {
        return Err(Error::ended());
    }
    let root = if config.artifact_dir.is_absolute() {
        config.artifact_dir.clone()
    } else {
        project.join(&config.artifact_dir)
    };
    if std::fs::symlink_metadata(&root).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(Error::new(
            "invalid_config",
            "artifact root must not be a symlink",
        ));
    }
    std::fs::create_dir_all(&root).map_err(Error::io)?;
    let root = root.canonicalize().map_err(Error::io)?;
    let directory = cap_std::fs::Dir::open_ambient_dir(&root, cap_std::ambient_authority())
        .map_err(Error::io)?;
    super::workspace::prepare(&root, &directory, &mut command)?;
    command
        .env("WOODPECKER_ARTIFACT_DIR", root)
        .env("WOODPECKER_HEADLESS", serde_json::to_string(&config.launch.headless).unwrap())
        .env(
            "WOODPECKER_TRACING_ERRORS",
            if config.report.tracing_errors {
                "1"
            } else {
                "0"
            },
        )
        .env("RUST_BACKTRACE", "1")
        .env(
            "WOODPECKER_TICK_PACE",
            serde_json::to_string(&config.tick.pace).unwrap(),
        )
        .env(
            "WOODPECKER_STARTUP",
            serde_json::to_string(&config.startup).unwrap(),
        )
        .env(
            "WOODPECKER_TICK_CLOCK",
            serde_json::to_string(&config.tick.clock).unwrap(),
        );
    let context = crate::report::Context {
        application,
        toolchain,
        woodpecker_version: env!("CARGO_PKG_VERSION").into(),
        protocol_version: protocol::VERSION,
        capabilities: Capabilities::default(),
        tick: config.tick.clone(),
        platform: crate::report::Platform {
            os: std::env::consts::OS.into(),
            arch: std::env::consts::ARCH.into(),
        },
        commands: Vec::new(),
    };
    Ok((
        process::Process::spawn(command)?,
        directory,
        context,
        project,
    ))
}

pub(super) fn run(
    config: Config,
    input: mpsc::Receiver<Operation>,
    shared: Arc<Shared>,
    cancel: Arc<AtomicBool>,
    ready: mpsc::Sender<Result<Capabilities, Error>>,
    #[cfg(test)] mut controls: Option<TestControls>,
) {
    // A lost coordinator must wake receivers even when unwinding bypasses the normal end path.
    struct EndOnDrop(Arc<Shared>);
    impl Drop for EndOnDrop {
        fn drop(&mut self) {
            self.0.state.lock().unwrap_or_else(|e| e.into_inner()).ended = true;
            self.0.changed.notify_all();
        }
    }
    let _end = EndOnDrop(shared.clone());
    #[cfg(test)]
    let result = match controls.as_mut().and_then(|c| c.launched.take()) {
        Some(launched) => Ok(launched),
        None => launch(&config, &cancel),
    };
    #[cfg(not(test))]
    let result = launch(&config, &cancel);
    let (mut process, root, context, project) = match result {
        Ok(process) => process,
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    shared.state.lock().unwrap().project_dir = Some(project.clone());
    let mut observation = observation::Observation::new(
        shared.clone(),
        ready.clone(),
        context,
        config.report.tracing_errors,
    );
    let mut active = BTreeMap::<u64, Command>::new();
    let mut next = 1u64;
    #[cfg(test)]
    if let Some(controls) = &controls {
        next = controls.next_id;
    }
    let mut shutdown: Option<Outcome> = None;
    let mut stopping = false;
    let mut reason = None;
    let mut closed = 0;
    let mut exit_status = None;
    let mut eof: Option<(&'static str, Instant)> = None;
    let mut intentional_cleanup = false;
    let replay_root = match root.try_clone() {
        Ok(root) => Arc::new(root),
        Err(error) => {
            let _ = ready.send(Err(Error::io(error)));
            return;
        }
    };
    shared.state.lock().unwrap().report_destination = Some(Arc::new(
        crate::report::Destination::new(replay_root.clone(), config.report.clone(), project),
    ));
    #[cfg(test)]
    let mut replay = controls
        .as_mut()
        .and_then(|c| c.replay.take())
        .unwrap_or_else(|| replay::Replay::new(replay_root, config.tick.clock.clone()));
    #[cfg(not(test))]
    let mut replay = replay::Replay::new(replay_root, config.tick.clock.clone());
    #[cfg(test)]
    let mut recorder = controls
        .as_mut()
        .and_then(|c| c.recorder.take())
        .unwrap_or_else(|| recording::Recorder::new(root, config.tick.clock.clone()));
    #[cfg(not(test))]
    let mut recorder = recording::Recorder::new(root, config.tick.clock.clone());
    let mut deferred = VecDeque::<(u64, Command)>::new();
    let mut startup_pending = config.startup.enabled();
    let mut startup_started: Option<Instant> = None;
    loop {
        recording_notices(&shared, &mut reason, recorder.poll());
        if cancel.load(Ordering::Acquire) {
            break;
        }
        for _ in 0..128 {
            let Ok(event) = process.events.try_recv() else {
                break;
            };
            match event {
                process::Event::Diagnostic(bytes) => {
                    if let Err(error) = observation.bytes(&bytes, &mut reason) {
                        let _ = ready.send(Err(error));
                        return;
                    }
                }
                process::Event::Closed(channel) => {
                    closed += 1;
                    if channel == "stderr"
                        && let Err(error) = observation.finish(&mut reason)
                    {
                        let _ = ready.send(Err(error));
                        return;
                    }
                    // Keep the first channel/deadline; a second EOF must not
                    // extend the window. Responses and diagnostics still drain.
                    eof.get_or_insert_with(|| (channel, Instant::now() + EOF_EXIT_TIMEOUT));
                }
                process::Event::Failed(channel, message) => {
                    reason.get_or_insert(EndReason::TransportFailed {
                        channel: channel.into(),
                        message,
                    });
                }
                process::Event::Line(line) => {
                    let decoded = serde_json::from_str::<Message>(&line);
                    if let Ok(Message::RenderFailed { error }) = &decoded {
                        if !observation.wire_ready() {
                            let _ = ready.send(Err(Error::new("invalid_ready", "render failure preceded Ready")));
                            return;
                        }
                        if !observation.offscreen() {
                            push_event(&shared, &mut reason, Event::ProtocolError { code: "unexpected_render_failure".into(), message: "render failure requires the offscreen capability".into() });
                            continue;
                        }
                        if !observation.initialized() {
                            let _ = ready.send(Err(Error::from(error.clone())));
                        }
                        for (id, _) in std::mem::take(&mut active).into_iter().chain(deferred.drain(..)) {
                            if id != u64::MAX {
                                let outcome = Err(Error::from(error.clone()));
                                recorder.terminal(id, &outcome);
                                replay.terminal(id, &outcome);
                                complete(&shared, id, outcome);
                            }
                        }
                        reason.get_or_insert(EndReason::RenderFailed { error: error.clone() });
                        continue;
                    }
                    if matches!(
                        &decoded,
                        Ok(Message::EngineReady { .. } | Message::StartupFailed { .. })
                    ) {
                        if observation.wire_ready() && startup_pending {
                            startup_pending = false;
                            match decoded.unwrap() {
                                Message::EngineReady { ticks } => {
                                    push_event(&shared, &mut reason, Event::EngineReady { ticks })
                                }
                                Message::StartupFailed { ticks, error } => {
                                    if !observation.initialized() {
                                        let _ = ready.send(Err(Error::from(error.clone())));
                                    }
                                    push_event(
                                        &shared,
                                        &mut reason,
                                        Event::StartupFailed {
                                            ticks: Some(ticks),
                                            error: error.clone(),
                                        },
                                    );
                                    reason.get_or_insert(EndReason::TransportFailed {
                                        channel: "startup".into(),
                                        message: format!("{}: {}", error.code, error.message),
                                    });
                                }
                                _ => unreachable!(),
                            }
                        } else if !observation.wire_ready() {
                            let _ = ready.send(Err(Error::new(
                                "invalid_ready",
                                "startup status preceded SessionReady",
                            )));
                            return;
                        } else {
                            push_event(&shared, &mut reason, Event::ProtocolError { code: "unexpected_startup_status".into(), message: "startup status requires SessionReady and an unfinished engine startup".into() });
                        }
                        continue;
                    }
                    if !observation.initialized() {
                        match decoded {
                            Ok(Message::Ready {
                                version: protocol::VERSION,
                                capabilities,
                            }) => {
                                if config.tick.clock.duration().is_some()
                                    && !capabilities.fixed_clock
                                {
                                    let _ = ready.send(Err(Error::new(
                                        "unsupported_feature",
                                        "application bridge does not support the requested fixed tick clock",
                                    )));
                                    return;
                                }
                                if config.startup.enabled() && !capabilities.engine_startup {
                                    let _ = ready.send(Err(Error::new("unsupported_feature", "application bridge does not support the requested engine startup")));
                                    return;
                                }
                                if capabilities.headless != config.launch.headless
                                    || match &config.launch.headless {
                                        Some(requested) => !capabilities.offscreen
                                            || !capabilities.render_profile.as_ref().is_some_and(|profile| profile.acknowledges(requested)),
                                        None => capabilities.render_profile.is_some(),
                                    }
                                {
                                    let _ = ready.send(Err(Error::new("unsupported_feature", "application did not acknowledge the requested headless viewport")));
                                    return;
                                }
                                startup_started = Some(Instant::now());
                                if let Err(error) = observation.ready(capabilities) {
                                    let _ = ready.send(Err(error));
                                    return;
                                }
                            }
                            Ok(Message::Ready { .. }) => {
                                let _ = ready.send(Err(Error::new(
                                    "unsupported_protocol_version",
                                    "expected v3",
                                )));
                                return;
                            }
                            _ => {
                                let _ = ready.send(Err(Error::new("invalid_ready", line)));
                                return;
                            }
                        }
                        continue;
                    }
                    let id = decoded.as_ref().ok().and_then(Message::id).or_else(|| {
                        serde_json::from_str::<serde_json::Value>(&line)
                            .ok()
                            .and_then(|v| v["request_id"].as_u64())
                    });
                    if let Some((id, command)) =
                        id.and_then(|id| active.remove(&id).map(|c| (id, c)))
                    {
                        let outcome = match decoded {
                            Ok(Message::Completed {
                                command: name,
                                output,
                                ..
                            }) if name == command.name() && command.validate_output(&output) => {
                                Ok(output)
                            }
                            Ok(Message::Rejected {
                                command: name,
                                error,
                                ..
                            }) if name == command.name() => Err(if error.code.starts_with("render_") {
                                Error::from(error)
                            } else {
                                Error::Rejected { code: error.code, message: error.message }
                            }),
                            Ok(Message::ProtocolError { error, .. }) => Err(Error::Protocol {
                                code: error.code,
                                message: error.message,
                            }),
                            _ => Err(Error::new(
                                "invalid_response",
                                "response does not match the accepted command",
                            )),
                        };
                        if id == u64::MAX {
                            shutdown = Some(outcome);
                        } else {
                            recorder.terminal(id, &outcome);
                            replay.terminal(id, &outcome);
                            complete(&shared, id, outcome);
                        }
                    } else {
                        let (code, message) = match decoded {
                            Ok(Message::Ready { .. }) => {
                                ("unexpected_ready".into(), "additional Ready ignored".into())
                            }
                            Ok(Message::ProtocolError { error, .. }) => (error.code, error.message),
                            _ => (
                                "invalid_response".into(),
                                "response has no open request".into(),
                            ),
                        };
                        push_event(&shared, &mut reason, Event::ProtocolError { code, message });
                    }
                }
            }
        }
        if startup_pending
            && let startup::Config::Engine {
                timeout_seconds, ..
            } = config.startup
            && startup_started
                .is_some_and(|started| started.elapsed().as_secs() > u64::from(timeout_seconds))
        {
            startup_pending = false;
            let error = protocol::Diagnostic::new(
                "startup_timeout",
                "application did not finish technical startup before its deadline",
            );
            if !observation.initialized() {
                let _ = ready.send(Err(Error::from(error.clone())));
            }
            push_event(
                &shared,
                &mut reason,
                Event::StartupFailed { ticks: None, error },
            );
            reason.get_or_insert(EndReason::TransportFailed {
                channel: "startup".into(),
                message: "technical startup deadline exceeded".into(),
            });
        }
        if stopping && shutdown.as_ref().is_some_and(Result::is_err) {
            break;
        }
        if let Some((channel, deadline)) = eof
            && Instant::now() >= deadline
            && exit_status.is_none()
            && process.child.try_wait().ok().flatten().is_none()
        {
            reason.get_or_insert(EndReason::TransportClosed {
                channel: channel.into(),
            });
            // Commit to transport cleanup here. A natural exit between this
            // decision and terminate() must not add a ProcessExit failure.
            intentional_cleanup = true;
        }
        if reason.is_some() && exit_status.is_none() {
            intentional_cleanup |= process.child.try_wait().ok().flatten().is_none();
            process.terminate();
        }
        match exit_status.map_or_else(|| process.child.try_wait(), |status| Ok(Some(status))) {
            Ok(Some(status)) => {
                if exit_status.is_none() {
                    // Descendants may still hold the pipes after the direct child exits.
                    process.terminate();
                    exit_status = Some(status);
                }
                if closed < 2 {
                    std::thread::sleep(Duration::from_millis(2));
                    continue;
                }
                observation.exit(
                    status.to_string(),
                    stopping || intentional_cleanup,
                    &mut reason,
                );
                if stopping && status.success() && shutdown.as_ref().is_some_and(Result::is_ok) {
                    break;
                }
                reason.get_or_insert(EndReason::ProcessExit {
                    status: status.to_string(),
                });
                break;
            }
            Err(e) => {
                reason = Some(EndReason::TransportFailed {
                    channel: "process".into(),
                    message: e.to_string(),
                });
                break;
            }
            _ => {}
        }
        if reason.is_some() {
            break;
        }
        if eof.is_some() {
            // Refuse without allocating IDs/history. Do not send deferred or
            // replay commands into a closing transport. Cancellation and pipe
            // draining remain serviced by the ordinary coordinator loop.
            for _ in 0..64 {
                let Ok(Operation::Send(_, response)) = input.try_recv() else {
                    break;
                };
                let _ = response.send(Err(Error::ended()));
            }
        } else if observation.initialized() {
            // File transitions hold execution, not acceptance or pipe/event progress.
            if !recorder.transitioning() {
                for _ in 0..64 {
                    let Some((id, command)) = deferred.pop_front() else {
                        break;
                    };
                    if let Err(error) =
                        send_game(&process, &mut active, &mut recorder, &shared, id, command)
                    {
                        reason = Some(error);
                        break;
                    }
                }
            }
            if reason.is_some() {
                continue;
            }
            for (id, outcome) in replay.poll(recorder.transitioning()) {
                complete(&shared, id, outcome);
            }
            for _ in 0..64 {
                let Ok(Operation::Send(command, response)) = input.try_recv() else {
                    break;
                };
                // Observe completed loads before the next external command, including Stop.
                for (id, outcome) in replay.poll(recorder.transitioning()) {
                    complete(&shared, id, outcome);
                }
                if startup_pending
                    && !matches!(
                        command,
                        Command::Shutdown(_)
                            | Command::Stop(_)
                            | Command::ReplayStop(_)
                            | Command::RecordingStop(_)
                            | Command::Inspect(_)
                    )
                {
                    let _ = response.send(Err(Error::new(
                        "startup_in_progress",
                        "wait for EngineReady before controlling or recording the simulation",
                    )));
                    continue;
                }
                let is_shutdown = matches!(command, Command::Shutdown(_));
                let id = if stopping {
                    Err(Error::ended())
                } else if is_shutdown
                    && (!active.is_empty()
                        || !deferred.is_empty()
                        || recorder.transitioning()
                        || replay.busy())
                {
                    Err(Error::new(
                        "shutdown_commands_pending",
                        "commands are still pending",
                    ))
                } else if is_shutdown && recorder.busy() {
                    Err(Error::new(
                        "shutdown_recording_active",
                        "stop recording before shutdown",
                    ))
                } else if is_shutdown {
                    stopping = true;
                    Ok(u64::MAX)
                } else if next == u64::MAX {
                    Err(Error::new(
                        "request_id_exhausted",
                        "normal request IDs exhausted",
                    ))
                } else {
                    let id = next;
                    next += 1;
                    Ok(id)
                };
                match id {
                    Err(e) => {
                        let _ = response.send(Err(e));
                    }
                    Ok(id) => {
                        accepted(&shared, id, &command, false);
                        let _ = response.send(Ok(id));
                        if matches!(command, Command::ReplayStart(_) | Command::ReplayStop(_)) {
                            replay.control(id, &command);
                            continue;
                        }
                        if replay.busy() {
                            complete(
                                &shared,
                                id,
                                Err(Error::new(
                                    "replay_in_progress",
                                    "only replay.stop is allowed during replay",
                                )),
                            );
                            continue;
                        }
                        if matches!(
                            command,
                            Command::RecordingStart(_) | Command::RecordingStop(_)
                        ) {
                            if let Err(error) = recorder.control(
                                id,
                                &command,
                                !active.is_empty() || !deferred.is_empty(),
                            ) {
                                complete(&shared, id, Err(error));
                            }
                            continue;
                        }
                        if recorder.transitioning() || !deferred.is_empty() {
                            deferred.push_back((id, command));
                            continue;
                        }
                        if let Err(error) =
                            send_game(&process, &mut active, &mut recorder, &shared, id, command)
                        {
                            reason = Some(error);
                            break;
                        }
                    }
                }
            }
            // External Stop gets priority over freeing another batch from the plan.
            if reason.is_none() && !recorder.transitioning() && deferred.is_empty() {
                for _ in 0..64 {
                    let earlier = active.keys().any(|id| !replay.owns(*id));
                    let Some(command) = replay.next(earlier) else {
                        break;
                    };
                    if next == u64::MAX {
                        replay.submission_failed(Error::RequestIdExhausted);
                        break;
                    }
                    let id = next;
                    next += 1;
                    accepted(&shared, id, &command, true);
                    replay.submitted(id, &command);
                    if let Err(error) =
                        send_game(&process, &mut active, &mut recorder, &shared, id, command)
                    {
                        replay.terminal(id, &Err(Error::io("game stdin writer disconnected")));
                        reason = Some(error);
                        break;
                    }
                }
            }
        }
        #[cfg(test)]
        if let Some((requests, acks)) = controls.as_ref().and_then(|c| c.loop_checkpoint.as_ref()) {
            while requests.try_recv().is_ok() {
                let _ = acks.send(());
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let _ = observation.finish(&mut reason);
    if !observation.initialized() {
        let error = if cancel.load(Ordering::Acquire) {
            Error::ended()
        } else {
            Error::new(
                "launch",
                format!(
                    "game ended before Ready; reason={reason:?}; status={exit_status:?}: {}",
                    observation.diagnostics()
                ),
            )
        };
        let _ = ready.send(Err(error));
    }
    drop(process);
    let error = match &reason {
        Some(EndReason::TransportFailed { message, .. }) => Error::io(message),
        Some(EndReason::RenderFailed { error }) => Error::from(error.clone()),
        _ => Error::Ended,
    };
    for (id, outcome) in replay.end(error) {
        complete(&shared, id, outcome);
    }
    recording_notices(&shared, &mut reason, recorder.end(&cancel));
    if stopping {
        let result = if reason.is_some() || cancel.load(Ordering::Acquire) {
            Err(Error::ended())
        } else {
            shutdown.unwrap_or_else(|| Err(Error::ended()))
        };
        complete(&shared, u64::MAX, result);
    }
    let mut state = shared.state.lock().unwrap();
    if let Some(reason) = reason {
        state.events.push_back(Event::Ended { reason });
    }
    state.ended = true;
    shared.changed.notify_all();
}

fn accepted(shared: &Shared, id: u64, command: &Command, internal: bool) {
    let mut state = shared.state.lock().unwrap();
    if state.history.len() == 50 {
        state.history.pop_front();
    }
    state.history.push_back((
        id,
        history::Entry {
            command: command.clone(),
            outcome: history::Outcome::Unanswered,
        },
    ));
    // Internal commands have normal IDs/history but no Pending consumer.
    if internal {
        state.abandoned.insert(id);
    }
}

fn send_game(
    process: &process::Process,
    active: &mut BTreeMap<u64, Command>,
    recorder: &mut recording::Recorder,
    shared: &Shared,
    id: u64,
    command: Command,
) -> Result<(), EndReason> {
    recorder.record(id, &command);
    active.insert(id, command.clone());
    if process
        .writer
        .as_ref()
        .unwrap()
        .send(protocol::encode(id, &command))
        .is_err()
    {
        active.remove(&id);
        if id != u64::MAX {
            let outcome = Err(Error::io("game stdin writer disconnected"));
            recorder.terminal(id, &outcome);
            complete(shared, id, outcome);
        }
        return Err(EndReason::TransportClosed {
            channel: "stdin".into(),
        });
    }
    Ok(())
}

fn complete(shared: &Shared, id: u64, result: Outcome) {
    let mut state = shared.state.lock().unwrap();
    if let Some((_, entry)) = state.history.iter_mut().find(|(key, _)| *key == id) {
        entry.outcome = match &result {
            Ok(output) => history::Outcome::Completed {
                output: output.clone(),
            },
            Err(Error::Ended) => history::Outcome::Unanswered,
            Err(Error::Render { code, message }) => history::Outcome::RenderFailed { code: code.clone(), message: message.clone() },
            Err(Error::Protocol { code, message }) => history::Outcome::ProtocolFailed {
                code: code.clone(),
                message: message.clone(),
            },
            Err(Error::Io { message }) => history::Outcome::IoFailed {
                message: message.clone(),
            },
            Err(e) => history::Outcome::Rejected {
                code: e.code().into(),
                message: e.message().into(),
            },
        };
    }
    if !state.abandoned.remove(&id) {
        state.results.insert(id, result);
    }
    shared.changed.notify_all();
}

fn recording_notices(
    shared: &Shared,
    reason: &mut Option<EndReason>,
    notices: Vec<recording::Notice>,
) {
    for notice in notices {
        match notice {
            recording::Notice::Complete { id, outcome } => complete(shared, id, outcome),
            recording::Notice::Event(value) => push_event(shared, reason, value),
        }
    }
}

pub(super) fn push_event(shared: &Shared, reason: &mut Option<EndReason>, value: Event) {
    let mut state = shared.state.lock().unwrap();
    if state.events.len() < 256 {
        state.events.push_back(value);
    } else if let Some(EndReason::EventQueueOverflow { dropped_events, .. }) = reason {
        *dropped_events += 1;
    } else if reason.is_none() {
        *reason = Some(EndReason::EventQueueOverflow {
            capacity: 256,
            dropped_events: 1,
        });
    }
    shared.changed.notify_all();
}
