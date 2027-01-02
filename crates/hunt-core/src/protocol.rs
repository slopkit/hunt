//! The Step Host protocol: JSON-RPC 2.0, one JSON object per line over the
//! host's stdin/stdout. See `docs/step-host-protocol.md`.
//!
//! Core -> host methods: `initialize`, `scenario.start`, `step.run`,
//! `scenario.end`, `shutdown`.
//! Host -> core methods: `log` (notification), plus browser, snapshot and stub
//! services added as Hunt grows. Unknown methods get a `-32601` error.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Bumped on any incompatible change. The host refuses other major versions.
pub const PROTOCOL_VERSION: &str = "0.1";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    pub jsonrpc: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<RpcError>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl RpcError {
    pub const INVALID_PARAMS: i64 = -32602;
    pub const METHOD_NOT_FOUND: i64 = -32601;
    pub const INTERNAL: i64 = -32603;
}

impl Message {
    pub fn request(id: u64, method: &str, params: Value) -> Self {
        Message {
            jsonrpc: "2.0".into(),
            id: Some(Value::from(id)),
            method: Some(method.into()),
            params: Some(params),
            result: None,
            error: None,
        }
    }

    pub fn response(id: Value, result: Result<Value, RpcError>) -> Self {
        let (result, error) = match result {
            Ok(v) => (Some(v), None),
            Err(e) => (None, Some(e)),
        };
        Message {
            jsonrpc: "2.0".into(),
            id: Some(id),
            method: None,
            params: None,
            result,
            error,
        }
    }
}

/// `initialize` result: what the host loaded.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeResult {
    pub protocol_version: String,
    pub runtime: String,
    pub definitions: Vec<StepDefinition>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct StepDefinition {
    pub keyword: String,
    pub pattern: String,
    #[serde(default)]
    pub location: Option<String>,
    /// The pattern is a regular expression, not a Cucumber Expression.
    #[serde(default)]
    pub regex: bool,
    /// How many lines it has, from the one in `location`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lines: Option<u64>,
}

/// `step.run` result.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StepResult {
    pub status: StepStatus,
    #[serde(default)]
    pub error: Option<StepError>,
    #[serde(default)]
    pub duration_ms: f64,
    /// Definitions that matched, when the status is `ambiguous`.
    #[serde(default)]
    pub candidates: Vec<String>,
    /// Index into the host's definitions of the one that matched.
    #[serde(default)]
    pub definition: Option<usize>,
    /// What the definition's expression captured.
    #[serde(default)]
    pub arguments: Vec<MatchArgument>,
    /// What the Step returned, when the core asked for it (Explorations).
    #[serde(default)]
    pub value: Option<Value>,
}

/// A captured argument, shaped like Cucumber Messages' `StepMatchArgument`.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MatchArgument {
    pub group: MatchGroup,
    #[serde(default)]
    pub parameter_type_name: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct MatchGroup {
    #[serde(default)]
    pub start: Option<usize>,
    #[serde(default)]
    pub value: Option<String>,
    #[serde(default)]
    pub children: Vec<MatchGroup>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum StepStatus {
    Passed,
    Failed,
    Undefined,
    Ambiguous,
    Skipped,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct StepError {
    pub message: String,
    #[serde(default)]
    pub stack: Option<String>,
}
