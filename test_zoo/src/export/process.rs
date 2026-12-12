//! Physical CLI process/pipe/group owner. No detached readback or joiner thread.
use super::{clock, probe::Plan};
use crate::bootstrap::{Failure, Options};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    os::{fd::AsRawFd, unix::process::CommandExt},
    process::{Command, Stdio},
    time::Duration,
};
struct OwnedChild {
    child: std::process::Child,
    deadline: std::cell::Cell<u64>,
}
impl std::ops::Deref for OwnedChild {
    type Target = std::process::Child;
    fn deref(&self) -> &Self::Target {
        &self.child
    }
}
impl std::ops::DerefMut for OwnedChild {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.child
    }
}
impl Drop for OwnedChild {
    fn drop(&mut self) {
        let group = self.child.id();
        if self.child.try_wait().ok().flatten().is_some() {
            return;
        }
        let deadline = if self.deadline.get() == 0 {
            clock::now() + 10_000_000_000
        } else {
            self.deadline.get()
        };
        clock::trace(
            "owner_abort",
            json!({"group":group,"deadline_ns":deadline,"forced":true}),
        );
        unsafe {
            libc::kill(-(group as i32), libc::SIGKILL);
        }
        while clock::now() < deadline {
            if self.child.try_wait().ok().flatten().is_some() {
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}
const ROLE: &str = "WOODPECKER_ZOO_WORKER";
pub fn is_worker() -> bool {
    std::env::var_os(ROLE).is_some()
}
pub fn nonblocking(fd: i32) -> Result<(), Failure> {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(Failure::new(
            "zoo_process_io",
            std::io::Error::last_os_error(),
        ));
    }
    Ok(())
}
pub fn worker_start(plan: &Plan) -> Result<u64, Failure> {
    let pid = std::env::var(ROLE).ok().and_then(|s| s.parse::<u32>().ok());
    if pid != Some(unsafe { libc::getppid() } as u32) {
        return Err(Failure::new(
            "zoo_invalid_arguments",
            "internal worker parent mismatch",
        ));
    }
    let mut meta: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(0, &mut meta) } != 0 || meta.st_mode & libc::S_IFMT != libc::S_IFIFO {
        return Err(Failure::new(
            "zoo_invalid_arguments",
            "worker requires owned input pipe",
        ));
    }
    let mut input = Vec::new();
    loop {
        let mut b = [0u8];
        let n = unsafe { libc::read(0, b.as_mut_ptr().cast(), 1) };
        if n != 1 || input.len() > 8192 {
            return Err(Failure::new("zoo_process_io", "invalid worker handshake"));
        }
        if b[0] == b'\n' {
            break;
        }
        input.push(b[0]);
    }
    let v: Value = serde_json::from_slice(&input).map_err(|e| Failure::new("zoo_process_io", e))?;
    if v["indices"] != json!(plan.indices) || v["fault"] != plan.fault || v["parent"] != json!(pid)
    {
        return Err(Failure::new(
            "zoo_process_io",
            "worker plan handshake mismatch",
        ));
    }
    nonblocking(0)?;
    clock::signals()?;
    v["started_ns"]
        .as_u64()
        .ok_or_else(|| Failure::new("zoo_process_io", "missing first-shot origin"))
}
fn alive(group: u32) -> bool {
    (unsafe { libc::kill(-(group as i32), 0) }) == 0
        || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}
fn send_command(
    input: &mut Option<std::process::ChildStdin>,
    deadline: u64,
    error: Option<&Failure>,
) {
    if let Some(mut pipe) = input.take() {
        let _ = writeln!(pipe, "{}", json!({"deadline_ns":deadline,"error":error}));
    }
}
fn drain(reader: &mut impl Read, buffer: &mut Vec<u8>, eof: &mut bool) -> Result<(), Failure> {
    let mut chunk = [0; 16384];
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => {
                *eof = true;
                return Ok(());
            }
            Ok(n) => {
                if buffer.len() + n > 128 * 1024 * 1024 {
                    return Err(Failure::new("zoo_process_io", "owned pipe exceeded128MiB"));
                }
                buffer.extend_from_slice(&chunk[..n]);
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(Failure::new("zoo_process_io", e)),
        }
    }
}
pub fn supervise(options: &Options, plan: &Plan, started: u64) -> Result<(u8, Value), Failure> {
    clock::signals()?;
    let child =
        Command::new(std::env::current_exe().map_err(|e| Failure::new("zoo_process_io", e))?)
            .args(std::env::args_os().skip(1))
            .env(ROLE, std::process::id().to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()
            .map_err(|e| Failure::new("zoo_process_io", e))?;
    let mut child = OwnedChild {
        child,
        deadline: std::cell::Cell::new(0),
    };
    let pid = child.id();
    clock::trace(
        "worker_spawned",
        json!({"pid":pid,"group":pid,"started_ns":started}),
    );
    let mut input = child.stdin.take();
    writeln!(input.as_mut().expect("owned child stdin"),"{}",json!({"parent":std::process::id(),"started_ns":started,"indices":plan.indices,"fault":plan.fault}))
        .map_err(|e|Failure::new("zoo_process_io",e))?;
    let mut stdout = child.stdout.take().expect("owned stdout");
    let mut stderr = child.stderr.take().expect("owned stderr");
    nonblocking(stdout.as_raw_fd())?;
    nonblocking(stderr.as_raw_fd())?;
    let mut out = Vec::new();
    let mut err = Vec::new();
    let mut parsed = 0;
    let mut sent_err = 0;
    let mut out_eof = false;
    let mut err_eof = false;
    let mut status = None;
    let mut result = None;
    let mut worker_primary = None;
    let mut primary = None;
    let mut cleanup_deadline = 0u64;
    let mut shot_deadline = started + 30_000_000_000;
    let mut forced = false;
    let mut claimed = None;
    let mut stages = Vec::new();
    let mut publications = serde_json::Map::new();
    let mut cleanup_error = None;
    let mut terminal_seen = false;
    loop {
        for error in [
            drain(&mut stdout, &mut out, &mut out_eof).err(),
            drain(&mut stderr, &mut err, &mut err_eof).err(),
        ]
        .into_iter()
        .flatten()
        {
            if primary.is_none() {
                primary = Some(error);
            }
        }
        if sent_err < err.len() {
            let _ = std::io::stderr().write_all(&err[sent_err..]);
            sent_err = err.len();
        }
        while let Some(end) = out[parsed..].iter().position(|b| *b == b'\n') {
            let end = parsed + end;
            let line = &out[parsed..end];
            parsed = end + 1;
            if let Ok(v) = serde_json::from_slice::<Value>(line) {
                if let Some(kind) = v["zoo_control"].as_str() {
                    let data = &v["data"];
                    match kind {
                        "closing" => {
                            if !data["error"].is_null() && worker_primary.is_none() {
                                worker_primary = Some(data["error"].clone());
                            }
                            if let Some(d) = data["deadline_ns"].as_u64() {
                                cleanup_deadline = if cleanup_deadline == 0 {
                                    d
                                } else {
                                    cleanup_deadline.min(d)
                                };
                                terminal_seen = true;
                            }
                        }
                        "shot_started" => {
                            if cleanup_deadline == 0 {
                                shot_deadline =
                                    data["deadline_ns"].as_u64().unwrap_or(shot_deadline);
                            }
                        }
                        "root_claimed" => claimed = Some(data.clone()),
                        "stage" => stages.push(data.clone()),
                        "published" => {
                            if let Some(name) = data["ack"]["filename"].as_str() {
                                publications.insert(name.to_owned(), data["ack"].clone());
                            }
                        }
                        _ => {}
                    }
                    println!("{}", v);
                } else if v["zoo_result"] == true {
                    if cleanup_deadline == 0 {
                        cleanup_deadline = clock::now() + 10_000_000_000;
                    }
                    result = Some(v);
                }
            }
        }
        let now = clock::now();
        let sig = clock::SIGNAL.load(std::sync::atomic::Ordering::SeqCst);
        if sig != 0 && primary.is_none() && worker_primary.is_none() {
            primary = Some(Failure::new("zoo_cancelled", format!("signal {sig}")));
        }
        if cleanup_deadline == 0 && (primary.is_some() || sig != 0 || now >= shot_deadline) {
            if primary.is_none() {
                primary = Some(if sig != 0 {
                    Failure::new("zoo_cancelled", format!("signal {sig}"))
                } else {
                    Failure::new(
                        "zoo_capture_timeout",
                        "original shot deadline expired in process owner",
                    )
                });
            }
            cleanup_deadline = now + 10_000_000_000;
            send_command(&mut input, cleanup_deadline, primary.as_ref());
            if status.is_none() {
                unsafe {
                    libc::kill(-(pid as i32), libc::SIGTERM);
                }
            }
        }
        if cleanup_deadline != 0 && input.is_some() {
            send_command(&mut input, cleanup_deadline, primary.as_ref());
        }
        child.deadline.set(cleanup_deadline);
        if status.is_none() {
            status = child
                .try_wait()
                .map_err(|e| Failure::new("zoo_process_io", e))?;
        }
        if status.is_some() && out_eof && err_eof && !alive(pid) {
            break;
        }
        if cleanup_deadline != 0 && now.saturating_add(100_000_000) >= cleanup_deadline && !forced {
            forced = true;
            if status.is_none() {
                unsafe {
                    libc::kill(-(pid as i32), libc::SIGKILL);
                }
            }
            cleanup_error = Some(Failure::new(
                "zoo_cleanup_timeout",
                "physical owner forced own worker/group at shared cleanup deadline",
            ));
        }
        if cleanup_deadline != 0 && now >= cleanup_deadline {
            cleanup_error.get_or_insert_with(|| {
                Failure::new(
                    "zoo_cleanup_timeout",
                    "process/pipes/group not joined within shared budget",
                )
            });
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    drop(input);
    drop(stdout);
    drop(stderr);
    let joined_ns = clock::now();
    let joined = status.is_some();
    let group_absent = !alive(pid);
    let pipes_joined = out_eof && err_eof;
    if result.is_none() && !forced && primary.is_none() && worker_primary.is_none() {
        primary = Some(Failure::new(
            "zoo_child_failed",
            format!("worker ended without result: {status:?}"),
        ));
    }
    let mut report=result.unwrap_or_else(||json!({"zoo_result":true,"phase":"failed","export_status":"incomplete","expected_outputs":67,"published_outputs":publications.len(),"physical_files":publications,"error":worker_primary.or_else(||primary.as_ref().map(|e|json!(e))),"cleanup":{}}));
    if report["error"].is_null()
        && let Some(e) = primary
    {
        report["error"] = json!(e);
    }
    if claimed.is_none() && report.get("root_identity").is_some() {
        claimed = Some(
            json!({"root_identity":report["root_identity"],"tmp_identity":report["tmp_identity"]}),
        );
    }
    let postjoin = if joined && group_absent && pipes_joined {
        if let Some(ids) = claimed {
            match crate::bootstrap::root::publication::inspect(
                options.root.as_deref().expect("export root"),
                &ids,
                &report["physical_files"],
                &stages,
                forced,
                cleanup_deadline,
            ) {
                Ok(v) => v,
                Err(e) => {
                    cleanup_error.get_or_insert(e);
                    json!({"checked":true,"valid":false})
                }
            }
        } else {
            json!({"checked":false,"root_not_claimed":true})
        }
    } else {
        json!({"checked":false,"physical_join_missing":true})
    };
    let child_code = status.and_then(|s| s.code());
    let mut code = report["exit_code"]
        .as_u64()
        .unwrap_or(child_code.unwrap_or(1) as u64) as u8;
    if forced || cleanup_error.is_some() || !joined || !group_absent || !pipes_joined {
        code = 1;
    }
    if child_code != Some(report["exit_code"].as_i64().unwrap_or(i64::from(code)) as i32) && !forced
    {
        code = 1;
    }
    let rejected = matches!(
        report["error"]["code"].as_str(),
        Some(
            "zoo_invalid_arguments"
                | "zoo_invalid_root"
                | "zoo_invalid_build"
                | "zoo_invalid_selector"
                | "zoo_render_override"
                | "zoo_invalid_target"
                | "zoo_invalid_plan"
        )
    );
    if !report["error"].is_null() && (code == 0 || (code == 2 && !rejected)) {
        code = if report["error"]["code"] == "zoo_cancelled" {
            if report["error"]["detail"]
                .as_str()
                .is_some_and(|s| s.contains("signal 15"))
            {
                143
            } else {
                130
            }
        } else {
            1
        };
    }
    report["outer"] = json!({"pid":pid,"group":pid,"child_exit":child_code,"process_joined":joined,"pipes_joined":pipes_joined,"group_absent":group_absent,"forced":forced,"cleanup_deadline_ns":cleanup_deadline,"terminal_seen":terminal_seen,"joined_ns":joined_ns,"error":cleanup_error,"postjoin":postjoin});
    report["exit_code"] = json!(code);
    if code != 0 && report["export_status"] == "complete" {
        report["export_status"] = json!("incomplete");
    }
    Ok((code, report))
}
