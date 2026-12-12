//! Shared command codec and JSONL game envelopes. This build implements only the slice.
use crate::command::Command;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const VERSION: u32 = 3;

/// Requested and acknowledged image geometry. Dimensions are physical pixels;
/// input coordinates and UI layout use dimensions divided by `scale_factor`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Headless {
    pub width: u32,
    pub height: u32,
    pub scale_factor: f32,
}

/// Actual headless device and final image descriptor. This is admission
/// metadata, not a promise that future frames or the physical device are healthy.
/// Strings keep the host/CLI codec independent of renderer and window backends.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RenderProfile {
    pub backend: String,
    pub device_type: String,
    pub adapter: String,
    pub format: String,
    pub width: u32,
    pub height: u32,
    pub scale_factor: f32,
    pub sample_count: u32,
    pub ui: bool,
}

impl RenderProfile {
    pub(crate) fn acknowledges(&self, requested: &Headless) -> bool {
        self.backend == "metal"
            && matches!(self.device_type.as_str(), "integrated_gpu" | "discrete_gpu")
            && !self.adapter.is_empty()
            && self.format == "rgba8_unorm_srgb"
            && self.width == requested.width
            && self.height == requested.height
            && self.scale_factor == requested.scale_factor
            && self.sample_count == 1
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Capabilities {
    pub screenshot: bool,
    /// Opt-in image capture and RenderFailed transport; absent for native sessions.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub offscreen: bool,
    /// Confirmed logical viewport; absent for native and image-capture-only apps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headless: Option<Headless>,
    /// Actual device/target admission metadata, only for explicit headless mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub render_profile: Option<Box<RenderProfile>>,
    /// The bridge accepted this session's requested fixed Bevy clock.
    /// Omitted for application time, preserving the existing Ready envelope.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fixed_clock: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub engine_startup: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Diagnostic {
    pub code: String,
    pub message: String,
}

impl Diagnostic {
    pub fn new(code: &str, message: impl ToString) -> Self {
        Self {
            code: code.into(),
            message: message.to_string(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum Message {
    RenderFailed {
        error: Diagnostic,
    },
    EngineReady {
        ticks: u64,
    },
    StartupFailed {
        ticks: u64,
        error: Diagnostic,
    },
    Ready {
        version: u32,
        capabilities: Capabilities,
    },
    Completed {
        request_id: u64,
        command: String,
        output: Value,
    },
    Rejected {
        request_id: u64,
        command: String,
        error: Diagnostic,
    },
    ProtocolError {
        request_id: Option<u64>,
        error: Diagnostic,
    },
}

impl Message {
    pub fn id(&self) -> Option<u64> {
        match self {
            Self::Completed { request_id, .. } | Self::Rejected { request_id, .. } => {
                Some(*request_id)
            }
            Self::ProtocolError { request_id, .. } => *request_id,
            Self::Ready { .. }
            | Self::EngineReady { .. }
            | Self::StartupFailed { .. }
            | Self::RenderFailed { .. } => None,
        }
    }
}

// Explicit fields avoid serde flatten's incompatibility with deny_unknown_fields.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    request_id: u64,
    command: String,
    arguments: Box<serde_json::value::RawValue>,
}

pub fn encode(id: u64, command: &Command) -> String {
    let mut value = serde_json::to_value(command).expect("command serialization");
    value["request_id"] = id.into();
    value.to_string()
}

pub fn decode(line: &str) -> Result<(u64, Command), Message> {
    let envelope: Envelope =
        serde_json::from_str(line).map_err(|error| Message::ProtocolError {
            request_id: serde_json::from_str::<Value>(line)
                .ok()
                .and_then(|v| v["request_id"].as_u64()),
            error: Diagnostic::new("malformed_request", error),
        })?;
    let raw_command = format!(
        "{{\"command\":{},\"arguments\":{}}}",
        serde_json::to_string(&envelope.command).unwrap(),
        envelope.arguments
    );
    let command = serde_json::from_str(&raw_command).map_err(|error| Message::Rejected {
        request_id: envelope.request_id,
        command: envelope.command,
        error: Diagnostic::new("invalid_arguments", error),
    })?;
    Ok((envelope.request_id, command))
}

#[cfg(test)]
#[path = "tests/test_render_protocol.rs"]
mod test_render_protocol;

pub fn completed(id: u64, command: &str, output: impl Serialize) -> Message {
    Message::Completed {
        request_id: id,
        command: command.into(),
        output: serde_json::to_value(output).expect("output serialization"),
    }
}
