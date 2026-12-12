//! Zoo-owned serial export protocol. A small plan never claims a full export.
pub(crate) mod clock;
pub mod plan;
pub mod probe;
pub(crate) mod process;
pub mod writer;

use crate::bootstrap::{Failure, SHOT_SECONDS, UPDATE_LIMIT};
use serde::Serialize;
use std::time::{Duration, Instant};

/// Physical capture identity, fixed before readback intake. Metadata is not an
/// image-content oracle: qualification also requires the independent ORACLE_LOCK.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Token {
    pub run: String,
    pub world: String,
    pub generation: u64,
    pub shot: plan::Shot,
    pub capture_entity: String,
    pub target_asset: String,
    pub target_gpu: String,
    pub target_descriptor: serde_json::Value,
    pub scene: serde_json::Value,
    pub cameras: serde_json::Value,
    pub prepared_assets: serde_json::Value,
    pub origin_microseconds: u64,
    pub deadline_seconds: u64,
}

/// One shot lifetime; neither a render phase nor a delivery restarts its clock.
pub struct Deadline {
    origin: Instant,
}
impl Deadline {
    pub fn at(origin: Instant) -> Self {
        Self { origin }
    }
    pub fn check(&self, now: Instant) -> Result<(), Failure> {
        if now.saturating_duration_since(self.origin) >= Duration::from_secs(SHOT_SECONDS) {
            Err(Failure::new(
                "zoo_capture_timeout",
                "original shot deadline expired",
            ))
        } else {
            Ok(())
        }
    }
    pub fn remaining(&self, now: Instant) -> Result<Duration, Failure> {
        self.check(now)?;
        Ok(Duration::from_secs(SHOT_SECONDS) - now.saturating_duration_since(self.origin))
    }
}

/// Correlation and progress are independent of channel ordering. Publication is
/// the only successful transition; CPU pixels alone cannot advance the plan.
pub struct Intake {
    expected: Token,
    deadline: Deadline,
    phase: Phase,
}
#[derive(Debug, PartialEq, Eq)]
enum Phase {
    Readback,
    Encoding,
    Published,
    Terminal,
}
impl Intake {
    pub fn new(token: Token, origin: Instant) -> Result<Self, Failure> {
        token.shot.validate()?;
        if token.deadline_seconds != SHOT_SECONDS
            || token.run.is_empty()
            || token.world.is_empty()
            || token.capture_entity.is_empty()
            || token.target_asset.is_empty()
            || token.target_gpu.is_empty()
        {
            return Err(Failure::new(
                "zoo_capture_correlation",
                "incomplete capture identity",
            ));
        }
        Ok(Self {
            expected: token,
            deadline: Deadline::at(origin),
            phase: Phase::Readback,
        })
    }
    pub fn readback(&mut self, token: &Token, now: Instant) -> Result<(), Failure> {
        self.matches(token, now)?;
        if self.phase != Phase::Readback {
            return Err(Failure::new(
                "zoo_capture_correlation",
                "duplicate or terminal readback",
            ));
        }
        self.phase = Phase::Encoding;
        Ok(())
    }
    pub fn published(&mut self, token: &Token, now: Instant) -> Result<(), Failure> {
        self.matches(token, now)?;
        if self.phase != Phase::Encoding {
            return Err(Failure::new(
                "zoo_capture_correlation",
                "publication without owned encoding",
            ));
        }
        self.phase = Phase::Published;
        Ok(())
    }
    pub fn terminate(&mut self) {
        self.phase = Phase::Terminal;
    }
    pub fn is_published(&self) -> bool {
        self.phase == Phase::Published
    }
    fn matches(&self, token: &Token, now: Instant) -> Result<(), Failure> {
        self.deadline.check(now)?;
        if token != &self.expected {
            return Err(Failure::new(
                "zoo_capture_correlation",
                "stale, foreign or changed token",
            ));
        }
        Ok(())
    }
}

/// Count every production update across the whole run, including pending work.
#[derive(Default)]
pub struct Updates(usize);
impl Updates {
    pub fn before_update(&mut self) -> Result<(), Failure> {
        self.0 = self
            .0
            .checked_add(1)
            .ok_or_else(|| Failure::new("zoo_capture_timeout", "update counter exhausted"))?;
        if self.0 >= UPDATE_LIMIT {
            return Err(Failure::new(
                "zoo_capture_timeout",
                "global update guard reached",
            ));
        }
        Ok(())
    }
    pub fn count(&self) -> usize {
        self.0
    }
}
