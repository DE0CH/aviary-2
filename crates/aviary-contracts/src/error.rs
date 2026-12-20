use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Structured failure classification required across all five Aviary 2 roles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum FailureCategory {
    Infrastructure,
    ModelProvider,
    PolicyRefusal,
    AgentTool,
}

/// Uniform fail-fast error envelope returned by all Aviary 2 HTTP endpoints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ErrorEnvelope {
    pub category: FailureCategory,
    pub code: String,
    pub message: String,
    pub correlation_id: String,
    pub retryable: bool,
}

impl ErrorEnvelope {
    pub fn new(
        category: FailureCategory,
        code: impl Into<String>,
        message: impl Into<String>,
        correlation_id: impl Into<String>,
        retryable: bool,
    ) -> Self {
        Self {
            category,
            code: code.into(),
            message: message.into(),
            correlation_id: correlation_id.into(),
            retryable,
        }
    }
}
