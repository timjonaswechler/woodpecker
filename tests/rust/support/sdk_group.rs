//! Explicit L2 test ownership only. The public SDK Session/shutdown are never wrapped.
use super::{OwnedProcess, snapshot_fixtures};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    cell::RefCell,
    io::Read,
    path::{Path, PathBuf},
    time::Duration,
};
use woodpecker::session::{self, Session};

const OWNERS: [&str; 4] = [
    "rust::report_signature",
    "rust::pending_drop",
    "rust::history",
    "rust::local_provider",
];
const PROBES: [&str; 2] = ["--woodpecker-diagnostics", "--woodpecker-process-probe"];

struct Chain {
    selected: Vec<String>,
    cursor: usize,
    session: Option<Session>,
    root: Option<PathBuf>,
    profile: Option<Value>,
    capabilities: Option<Value>,
    process: Option<OwnedProcess>,
    checked_out: bool,
    poisoned: bool,
    commands: Vec<Value>,
    open: std::collections::BTreeSet<u64>,
    accepted_before: usize,
    before: Value,
    ticks_before: u64,
    results: Vec<Value>,
    durable: Vec<(String, PathBuf, Vec<u8>)>,
}
thread_local! {
    static CHAIN: RefCell<Option<Chain>> = const { RefCell::new(None) };
}

fn rust_name(owner: &str) -> String {
    let case = owner.strip_prefix("rust::").unwrap();
    format!("{case}::{case}_contract")
}

/// Called by the existing isolated() gate, including nested original functions.
pub(super) fn worker(name: &str) -> bool {
    let Ok(list) = std::env::var("WOODPECKER_SDK_GROUP") else {
        return false;
    };
    let selected: Vec<String> = serde_json::from_str(&list).expect("Explicit SDK owner list");
    let ordered: Vec<_> = OWNERS
        .iter()
        .filter(|owner| selected.iter().any(|s| s.as_str() == **owner))
        .map(|owner| owner.to_string())
        .collect();
    assert_eq!(
        selected, ordered,
        "Only unique, compatible original owners in contract order"
    );
    assert!(selected.len() >= 2, "Singles do not opt into a chain");
    assert_eq!(
        std::env::var("WOODPECKER_TEST_HEADLESS").as_deref(),
        Ok("1")
    );
    let entry = rust_name(&selected[0]);
    let Ok(worker) = std::env::var("WOODPECKER_CONTRACT_WORKER") else {
        assert_eq!(
            name, entry,
            "Only the first selected original may launch the worker"
        );
        return false;
    };
    assert_eq!(worker, entry);
    let args: Vec<_> = std::env::args().collect();
    assert!(
        args.windows(2)
            .any(|pair| pair == ["--exact", entry.as_str()])
    );
    assert!(args.iter().any(|arg| arg == "--test-threads=1"));
    CHAIN.with_borrow_mut(|slot| {
        let chain = slot.get_or_insert_with(|| {
            let result = PathBuf::from(
                std::env::var_os("WOODPECKER_SDK_GROUP_RESULT").expect("Result path"),
            );
            assert!(
                result.is_absolute() && !result.exists(),
                "Never reuse an old proof"
            );
            assert!(
                !std::env::var("WOODPECKER_SDK_GROUP_TOKEN")
                    .unwrap()
                    .is_empty()
            );
            Chain {
                selected,
                cursor: 0,
                session: None,
                root: None,
                profile: None,
                capabilities: None,
                process: None,
                checked_out: false,
                poisoned: false,
                commands: Vec::new(),
                open: Default::default(),
                accepted_before: 0,
                before: json!([]),
                ticks_before: 0,
                results: Vec::new(),
                durable: Vec::new(),
            }
        });
        assert!(
            !chain.poisoned && !chain.checked_out,
            "Poisoned/unfinished SDK owner"
        );
        assert_eq!(name, rust_name(&chain.selected[chain.cursor]));
    });
    true
}

fn current(chain: &Chain, owner: &str) {
    assert!(
        !chain.poisoned,
        "Poisoned chain; never launch a replacement app"
    );
    assert_eq!(chain.selected[chain.cursor], owner);
}

fn configuration(config: &session::Config) -> Value {
    json!({"launch":super::json(&config.launch), "tick":super::json(&config.tick),
        "startup":super::json(&config.startup), "report":super::json(&config.report)})
}

/// Add the common opt-in probe profile only in the explicit group. Original
/// singles (including pending_drop's own probes) keep their exact configurations.
pub fn config(owner: &str, mut requested: session::Config) -> session::Config {
    CHAIN.with_borrow_mut(|slot| {
        let Some(chain) = slot else {
            return requested;
        };
        current(chain, owner);
        assert!(!chain.checked_out);
        let mut original = super::config(requested.artifact_dir.parent().unwrap());
        let base_arguments = original.launch.arguments.clone();
        if owner == "rust::pending_drop" {
            original.launch.arguments.extend(PROBES.map(str::to_string));
        }
        assert_eq!(
            configuration(&requested),
            configuration(&original),
            "Owner requested incompatible SDK profile"
        );
        assert_eq!(
            requested.launch.manifest_path,
            super::root().join("test_app/Cargo.toml")
        );
        assert_eq!(requested.launch.package, "test_app");
        assert_eq!(
            super::json(&requested.launch.target),
            json!({"kind":"binary","name":"test_app"})
        );
        assert_eq!(requested.launch.features, ["automation"]);
        assert_eq!(
            base_arguments,
            [
                "--settings-seed",
                "../tests/settings.json",
                "--start-unfocused",
                "--fixed-window",
                "--scale-factor",
                "1"
            ]
        );
        assert!(requested.launch.no_default_features);
        assert_eq!(
            super::json(&requested.launch.headless),
            serde_json::from_str::<Value>(snapshot_fixtures::M1_METAL_HEADLESS_GEOMETRY).unwrap()
        );
        assert_eq!(
            super::json(&requested.tick),
            json!({"pace":{"kind":"as_fast_as_possible"},
            "clock":{"kind":"fixed","seconds_per_tick":0.016666667}})
        );
        assert_eq!(super::json(&requested.startup), json!({"kind":"manual"}));
        assert_eq!(
            super::json(&requested.report),
            json!({"tracing_errors":false,"output":"reports","provider":{"kind":"local"}})
        );
        // Diagnostics only adds F11/F12 triggers; these owners never send keys.
        // The process probe observes Last without adding ticks or a gameplay reset.
        requested.launch.arguments = base_arguments;
        requested
            .launch
            .arguments
            .extend(PROBES.map(str::to_string));
        requested.artifact_dir = chain
            .root
            .get_or_insert_with(|| requested.artifact_dir.clone())
            .clone();
        requested
    })
}

pub fn history_prefix() -> usize {
    CHAIN.with_borrow(|slot| {
        let Some(chain) = slot else {
            return 0;
        };
        current(chain, "rust::history");
        if chain.selected[..chain.cursor]
            .iter()
            .any(|owner| owner == "rust::pending_drop")
        {
            3
        } else {
            0
        }
    })
}

fn hash_file(path: &Path) -> String {
    assert!(
        std::fs::symlink_metadata(path)
            .unwrap()
            .file_type()
            .is_file(),
        "Regular owned input required: {}",
        path.display()
    );
    let mut hash = Sha256::new();
    let mut file = std::fs::File::open(path).unwrap();
    let mut bytes = [0; 65536];
    loop {
        let count = file.read(&mut bytes).unwrap();
        if count == 0 {
            break;
        }
        hash.update(&bytes[..count]);
    }
    format!("{:x}", hash.finalize())
}
fn hash_tree(path: &Path, hash: &mut Sha256) {
    assert!(
        std::fs::symlink_metadata(path)
            .unwrap()
            .file_type()
            .is_dir(),
        "Source/asset roots must not follow links: {}",
        path.display()
    );
    let mut entries: Vec<_> = std::fs::read_dir(path)
        .unwrap()
        .map(Result::unwrap)
        .collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        assert!(
            !entry.file_type().unwrap().is_symlink(),
            "No foreign asset/source links"
        );
        hash.update(
            entry
                .path()
                .strip_prefix(super::root())
                .unwrap()
                .to_str()
                .unwrap()
                .as_bytes(),
        );
        hash.update([0]);
        if entry.file_type().unwrap().is_dir() {
            hash_tree(&entry.path(), hash);
        } else {
            hash.update(hash_file(&entry.path()).as_bytes());
        }
    }
}
fn profile(config: &session::Config) -> Value {
    let config_file =
        PathBuf::from(std::env::var_os("WOODPECKER_TEST_APP_CONFIG").expect("Named L2 config"));
    let binary = PathBuf::from(
        std::env::var_os("WOODPECKER_TEST_APP").expect("Prepared app binary; no Cargo fallback"),
    );
    assert!(binary.is_absolute());
    assert_eq!(config.launch.executable.as_ref(), Some(&binary));
    let mut inputs = Sha256::new();
    for file in ["Cargo.lock", "test_app/Cargo.toml", "tests/settings.json"] {
        inputs.update(file.as_bytes());
        inputs.update(hash_file(&super::root().join(file)).as_bytes());
    }
    for tree in ["test_app/src", "test_app/asset"] {
        hash_tree(&super::root().join(tree), &mut inputs);
    }
    let mut value = configuration(config);
    let map = value.as_object_mut().unwrap();
    map.insert("name".into(), json!("sdk-l2-metal-m1"));
    map.insert("config_sha256".into(), json!(hash_file(&config_file)));
    map.insert("binary_sha256".into(), json!(hash_file(&binary)));
    map.insert(
        "inputs_sha256".into(),
        json!(format!("{:x}", inputs.finalize())),
    );
    // Compare environment identity without writing credentials/environment values to proof.
    let mut environment = Sha256::new();
    let sorted: std::collections::BTreeMap<_, _> = std::env::vars_os().collect();
    for (key, value) in sorted {
        environment.update(key.as_encoded_bytes());
        environment.update([0]);
        environment.update(value.as_encoded_bytes());
        environment.update([0]);
    }
    map.insert(
        "environment_sha256".into(),
        json!(format!("{:x}", environment.finalize())),
    );
    value
}
fn durable_bytes(files: &[(String, PathBuf, Vec<u8>)]) {
    for (owner, file, bytes) in files {
        assert!(
            std::fs::symlink_metadata(file)
                .unwrap()
                .file_type()
                .is_file(),
            "Durable file replaced by non-regular entry for {owner}: {}",
            file.display()
        );
        assert_eq!(
            &std::fs::read(file).unwrap(),
            bytes,
            "Durable bytes changed for {owner}: {}",
            file.display()
        );
    }
}
fn ticks(root: &Path) -> u64 {
    match std::fs::read(root.join("simulation-ticks.json")) {
        Ok(bytes) => serde_json::from_slice::<Value>(&bytes).unwrap()["ticks"]
            .as_u64()
            .unwrap(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => 0,
        Err(error) => panic!("Counter observation failed: {error}"),
    }
}
fn quiescent(session: &mut Session) {
    assert_eq!(
        super::json(session.capabilities()),
        serde_json::from_str::<Value>(snapshot_fixtures::M1_METAL_HEADLESS_CAPABILITIES).unwrap()
    );
    assert!(
        session
            .history()
            .iter()
            .all(|entry| matches!(entry.outcome, session::history::Outcome::Completed { .. })),
        "Unfinished/failed history prevents reuse"
    );
    assert!(
        matches!(session.try_receive_event(), Ok(None)),
        "Unexpected event/end prevents reuse"
    );
}

pub fn start(owner: &str, config: session::Config) -> Session {
    CHAIN.with_borrow_mut(|slot| {
        let Some(chain) = slot else {
            return Session::start(config).unwrap();
        };
        current(chain, owner);
        assert!(!chain.checked_out);
        chain.checked_out = true; // Any panic leaves the chain unusable.
        assert_eq!(&config.artifact_dir, chain.root.as_ref().unwrap());
        durable_bytes(&chain.durable);
        assert!(chain.open.is_empty(), "Unsettled requests prevent acquire");
        chain.accepted_before = chain.commands.len();
        let observed = profile(&config);
        let mut session = if chain.cursor == 0 {
            assert!(chain.session.is_none());
            chain.profile = Some(observed.clone());
            let mut session = Session::start(config).unwrap();
            quiescent(&mut session);
            chain.capabilities = Some(super::json(session.capabilities()));
            assert!(
                session.history().is_empty(),
                "First selected owner starts fresh"
            );
            chain.process = Some(super::owned_process(chain.root.as_ref().unwrap()));
            assert_eq!(
                ticks(chain.root.as_ref().unwrap()),
                0,
                "No hidden readiness ticks"
            );
            session
        } else {
            assert_eq!(
                chain.profile.as_ref().unwrap(),
                &observed,
                "Config/clock/provider/assets/binary changed"
            );
            chain
                .session
                .take()
                .expect("No replacement app after missing shared owner")
        };
        quiescent(&mut session);
        assert_eq!(
            super::json(&session.history()),
            chain.before,
            "History/cursor changed between owners"
        );
        let root = chain.root.as_ref().unwrap();
        assert_eq!(
            ticks(root),
            chain.ticks_before,
            "Unexpected work between owners"
        );
        let probe: Value =
            serde_json::from_slice(&std::fs::read(root.join("process-probe.json")).unwrap())
                .unwrap();
        assert_eq!(
            probe["pid"].as_i64().unwrap(),
            i64::from(chain.process.as_ref().unwrap().pid)
        );
        session
    })
}

/// Observe actual public Pending handles; no send/receive/shutdown result is fabricated.
pub fn track<T>(pending: &session::Pending<T>) {
    CHAIN.with_borrow_mut(|slot| {
        let Some(chain) = slot else {
            return;
        };
        assert!(!chain.poisoned && chain.checked_out);
        let id = pending.request_id().as_u64();
        assert_eq!(
            id,
            chain.commands.len() as u64 + 1,
            "Untracked command or cursor contamination"
        );
        assert!(chain.open.insert(id));
        chain.commands.push(super::json(pending.command()));
    });
}
pub fn settled(id: u64) {
    CHAIN.with_borrow_mut(|slot| {
        let Some(chain) = slot else {
            return;
        };
        assert!(
            chain.checked_out && !chain.poisoned && chain.open.remove(&id),
            "Unowned/already settled Pending"
        );
    });
}

/// These are the same originals registered by libtest, not copied bodies or a
/// second hidden test. Only the selected tail is called; a single has no tail.
fn next(owner: &str) {
    match owner {
        "rust::report_signature" => (crate::report_signature::SHARED_ORIGINAL)(),
        "rust::pending_drop" => (crate::pending_drop::SHARED_ORIGINAL)(),
        "rust::history" => (crate::history::SHARED_ORIGINAL)(),
        "rust::local_provider" => (crate::local_provider::SHARED_ORIGINAL)(),
        _ => panic!("Unknown SDK original"),
    }
}

/// Explicitly defer early owners' terminal assertions. This helper does NOT
/// intercept Session::shutdown, return fake Ended, or pretend a join happened.
/// local_provider itself owns real shutdown before its post-shutdown publishes.
pub fn finish(
    owner: &str,
    mut session: Session,
    artifact: &Path,
    durable: Vec<(PathBuf, Vec<u8>)>,
) {
    let grouped = CHAIN.with_borrow(|slot| slot.is_some());
    if !grouped {
        if owner != "rust::local_provider" {
            session.shutdown().unwrap();
            super::ended(&mut session);
        }
        drop(session); // Public Drop joins the actual SDK coordinator and process readers.
        for (file, bytes) in durable {
            assert_eq!(std::fs::read(file).unwrap(), bytes);
        }
        return;
    }
    let final_owner = CHAIN.with_borrow(|slot| {
        let chain = slot.as_ref().unwrap();
        current(chain, owner);
        assert!(chain.checked_out);
        chain.cursor + 1 == chain.selected.len()
    });
    if owner == "rust::local_provider" {
        assert!(final_owner);
    } else {
        quiescent(&mut session);
    }
    // Re-read the exact launch inputs after the body's work, before reuse/join.
    let mut expected = super::config(artifact);
    expected.launch.arguments.extend(PROBES.map(str::to_string));
    expected.artifact_dir =
        CHAIN.with_borrow(|slot| slot.as_ref().unwrap().root.as_ref().unwrap().clone());
    let observed = profile(&expected);
    CHAIN.with_borrow(|slot| {
        assert_eq!(slot.as_ref().unwrap().profile.as_ref().unwrap(), &observed)
    });
    if final_owner && owner != "rust::local_provider" {
        session.shutdown().unwrap();
        super::ended(&mut session);
    }
    let after = super::json(&session.history());
    let next_owner = CHAIN.with_borrow_mut(|slot| {
        let chain = slot.as_mut().unwrap();
        let root = chain.root.as_ref().unwrap();
        durable_bytes(&chain.durable);
        assert!(
            chain.open.is_empty(),
            "Pending/evicted/dropped work must really settle before reuse"
        );
        let body_commands = match owner {
            "rust::report_signature" | "rust::local_provider" => 0,
            "rust::pending_drop" => 3,
            "rust::history" => 58,
            _ => unreachable!(),
        };
        assert_eq!(chain.commands.len() - chain.accepted_before, body_commands);
        let mut expected_commands = chain.commands.clone();
        if final_owner {
            expected_commands.push(json!({"command":"shutdown","arguments":{}}));
        }
        let tail = expected_commands.len().saturating_sub(50);
        let actual_commands: Vec<_> = after
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["command"].clone())
            .collect();
        assert_eq!(
            actual_commands,
            expected_commands[tail..],
            "Unexpected input/pace/recording/replay/work at handoff"
        );
        let after_ticks = ticks(root);
        assert!(
            after_ticks >= chain.ticks_before,
            "Never reset the clock/history"
        );
        // Closed-form handoff expectations catch unsolicited commands/recording/input/replay.
        if !final_owner {
            let expected_length = match owner {
                "rust::report_signature" => 0,
                "rust::pending_drop" => 3,
                "rust::history" => 50,
                _ => unreachable!(),
            };
            assert_eq!(after.as_array().unwrap().len(), expected_length);
        }
        chain
            .results
            .push(json!({"owner":owner,"body_executed":true,"joined":false,
            "app_pid":chain.process.as_ref().unwrap().pid,"artifact_dir":root,
            "artifacts":[artifact],"history_before":chain.before,"history_after":after,
            "ticks_before":chain.ticks_before,"ticks_after":after_ticks,
            "terminal_assertion":"deferred_to_actual_shared_shutdown"}));
        chain.before = after;
        chain.ticks_before = after_ticks;
        chain.durable.extend(
            durable
                .into_iter()
                .map(|(file, bytes)| (owner.to_string(), file, bytes)),
        );
        chain.checked_out = false;
        if final_owner {
            None
        } else {
            chain.cursor += 1;
            Some(chain.selected[chain.cursor].clone())
        }
    });
    if let Some(owner) = next_owner {
        CHAIN.with_borrow_mut(|slot| slot.as_mut().unwrap().session = Some(session));
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| next(&owner)));
        if let Err(error) = outcome {
            CHAIN.with_borrow_mut(|slot| {
                let chain = slot.as_mut().unwrap();
                chain.poisoned = true;
                drop(chain.session.take());
            });
            std::panic::resume_unwind(error);
        }
        return;
    }
    drop(session); // Only now has the real coordinator/process/reader owner joined.
    CHAIN.with_borrow_mut(|slot| {
        let chain = slot.as_mut().unwrap();
        super::wait_gone(chain.process.as_ref().unwrap(), Duration::from_secs(15));
        durable_bytes(&chain.durable);
        for result in &mut chain.results { result["joined"] = json!(true); }
        assert_eq!(chain.results.len(), chain.selected.len());
        let proof = json!({"schema":1,"token":std::env::var("WOODPECKER_SDK_GROUP_TOKEN").unwrap(),
            "selected":chain.selected,"joined":true,
            "harness_pid":std::env::var("WOODPECKER_SDK_GROUP_HARNESS_PID").unwrap().parse::<u32>().unwrap(),
            "worker_pid":std::process::id(),"app_pid":chain.process.as_ref().unwrap().pid,
            "process_group":chain.process.as_ref().unwrap().group,"artifact_dir":chain.root,
            "capabilities":chain.capabilities,"profile":chain.profile,"results":chain.results});
        let destination = PathBuf::from(std::env::var_os("WOODPECKER_SDK_GROUP_RESULT").unwrap());
        let temporary = destination.with_extension("preparing");
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&temporary).unwrap();
        file.write_all(&serde_json::to_vec_pretty(&proof).unwrap()).unwrap();
        file.sync_all().unwrap();
        assert!(!destination.exists());
        std::fs::rename(temporary, &destination).unwrap();
        // Keep the exhausted holder: no accidental later acquire can restart it.
        chain.poisoned = true;
    });
}
