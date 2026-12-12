//! Export configuration is validated before application plugins or filesystem effects.
pub mod renderer;
pub mod root;
use serde::Serialize;
use std::path::PathBuf;

pub const SHOT_SECONDS: u64 = 30;
pub const CLEANUP_SECONDS: u64 = 10;
pub const UPDATE_LIMIT: usize = 10000;

/// One first-shot clock and monotonic export-update guard. No phase resets.
pub struct Budget {
    started: std::time::Instant,
    updates: usize,
}
impl Budget {
    pub fn started_at(started: std::time::Instant) -> Self {
        Self {
            started,
            updates: 0,
        }
    }
    pub fn check(&self) -> Result<(), Failure> {
        if self.started.elapsed() >= std::time::Duration::from_secs(SHOT_SECONDS)
            || self.updates >= UPDATE_LIMIT
        {
            Err(Failure::new(
                "zoo_bootstrap_timeout",
                "absolute first-shot deadline or global update guard",
            ))
        } else {
            Ok(())
        }
    }
    pub fn before_update(&mut self) -> Result<(), Failure> {
        self.updates = self
            .updates
            .checked_add(1)
            .ok_or_else(|| Failure::new("zoo_bootstrap_timeout", "update counter exhausted"))?;
        self.check()
    }
    pub fn updates(&self) -> usize {
        self.updates
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Failure {
    pub code: &'static str,
    pub detail: String,
}
impl Failure {
    pub fn new(code: &'static str, detail: impl ToString) -> Self {
        Self {
            code,
            detail: detail.to_string(),
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    NativeViewer,
    NativeExport,
    HeadlessExport,
}
#[derive(Debug)]
pub struct Options {
    pub mode: Mode,
    pub root: Option<PathBuf>,
    pub adapter: String,
    pub device_type: String,
}
impl Options {
    pub fn parse(arguments: &[String]) -> Result<Self, Failure> {
        let bad = |detail: &str| Failure::new("zoo_invalid_arguments", detail);
        let mut mode = None;
        let mut root = None;
        let mut adapter = None;
        let mut device_type = None;
        let mut appkit = false;
        let mut args = arguments.iter();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--zoo-native-viewer" | "--zoo-capture" | "--zoo-headless-export" => {
                    if mode.is_some() {
                        return Err(bad("conflicting or duplicate selector"));
                    }
                    mode = Some(match arg.as_str() {
                        "--zoo-capture" => Mode::NativeExport,
                        "--zoo-headless-export" => Mode::HeadlessExport,
                        _ => Mode::NativeViewer,
                    });
                    if mode != Some(Mode::NativeViewer) {
                        let value = args
                            .next()
                            .filter(|s| !s.is_empty() && !s.starts_with('-'))
                            .ok_or_else(|| bad("missing export root"))?;
                        root = Some(PathBuf::from(value));
                    }
                }
                "--zoo-adapter" | "--zoo-device-type" => {
                    let slot = if arg == "--zoo-adapter" {
                        &mut adapter
                    } else {
                        &mut device_type
                    };
                    if slot.is_some() {
                        return Err(bad("duplicate selector value"));
                    }
                    *slot = Some(
                        args.next()
                            .filter(|s| !s.is_empty() && !s.starts_with('-'))
                            .ok_or_else(|| bad("missing selector value"))?
                            .clone(),
                    );
                }
                "-NSAppSleepDisabled" if !appkit => {
                    if args.next().map(String::as_str) != Some("YES") {
                        return Err(bad("invalid AppKit argument"));
                    }
                    appkit = true;
                }
                _ => return Err(bad("unknown option")),
            }
        }
        let mode = mode.unwrap_or(Mode::NativeViewer);
        if mode != Mode::HeadlessExport && (adapter.is_some() || device_type.is_some()) {
            return Err(bad("GPU selectors require headless export"));
        }
        if mode == Mode::HeadlessExport && appkit {
            return Err(bad("native AppKit argument in headless mode"));
        }
        let device_type = device_type.unwrap_or_else(|| "integrated_gpu".into());
        if !matches!(device_type.as_str(), "integrated_gpu" | "discrete_gpu") {
            return Err(bad("hardware device type required"));
        }
        Ok(Self {
            mode,
            root,
            adapter: adapter.unwrap_or_else(|| "Apple M1 Pro".into()),
            device_type,
        })
    }
}
