//! Normalized runtime token usage from Google Antigravity (`agy acp --stdio`).
use crate::runtime_usage::ProjectionDiagnostics;
use crate::{MAX_TOKEN_COUNT, MeteringError, TokenCounts};
use serde::Serialize;

/// Which ACP v1 record the counters come from.
#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Coverage {
    /// Live mid-turn `usage_update` context telemetry (partial lower bound).
    Progress,
    /// Terminal `session/prompt` result `usage` object (includes subagents/bg tasks).
    PromptResult,
}

/// Disjoint token counters normalized from ACP `PromptResponse.usage`
/// (`input` is fresh non-cached input, `cache_read` and `cache_write` are
/// disjoint, and `reasoning` is a subset of `output`).
#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
pub struct AntigravityUsage {
    pub counts: TokenCounts,
    pub reasoning: Option<u64>,
    pub coverage: Coverage,
    pub turns: u32,
    pub diagnostics: ProjectionDiagnostics,
}

#[derive(Clone, Serialize)]
pub struct RuntimeEvidence {
    version: u8,
    stream_incomplete: bool,
    usage: AntigravityUsage,
}

impl RuntimeEvidence {
    pub fn version(&self) -> u8 {
        self.version
    }
    pub fn stream_incomplete(&self) -> bool {
        self.stream_incomplete
    }
    pub fn usage(&self) -> &AntigravityUsage {
        &self.usage
    }
}

pub(crate) fn normalize(
    mut usage: AntigravityUsage,
) -> Result<(TokenCounts, RuntimeEvidence), MeteringError> {
    if usage.turns > 64 {
        return Err(MeteringError::Capacity);
    }
    for value in [
        &mut usage.counts.input,
        &mut usage.counts.output,
        &mut usage.counts.cache_read,
        &mut usage.counts.cache_write,
    ] {
        if value.is_some_and(|n| n > MAX_TOKEN_COUNT) {
            *value = None;
            usage.diagnostics.invalid = true;
        }
        usage.diagnostics.missing |= value.is_none();
    }
    if usage.reasoning.is_some_and(|n| n > MAX_TOKEN_COUNT) {
        usage.reasoning = None;
        usage.diagnostics.invalid = true;
    }
    usage.counts.display_volume()?;
    Ok((
        usage.counts,
        RuntimeEvidence {
            version: 1,
            stream_incomplete: true,
            usage,
        },
    ))
}
