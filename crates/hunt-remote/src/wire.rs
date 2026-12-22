//! What a client sends to `PUT /p/{project}/runs/{id}`.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Upload {
    pub run_id: String,
    pub branch: String,
    pub commit: String,
    /// Which Environment the run was against, if the client knows.
    #[serde(default)]
    pub environment: Option<String>,
    /// Cucumber Messages (NDJSON text) of the run. Without them the service
    /// knows which Screens were reached but not which Scenarios passed.
    #[serde(default)]
    pub messages: Option<String>,
    /// One entry per Screen a Step declared (`screens.json`).
    #[serde(default)]
    pub screens: Vec<ScreenUpload>,
    /// Scenario Videos, sent before the run to `/videos/<hash>`.
    #[serde(default)]
    pub videos: Vec<VideoUpload>,
    /// A Mapping Run's `map.json`, kept as it came. Optional.
    #[serde(default)]
    pub map: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScreenUpload {
    /// `<feature file>:<line>` as in `screens.json`.
    pub scenario_id: String,
    /// Index of the Step (in its Scenario) that declared the Screen.
    pub step: usize,
    pub screen: String,
    #[serde(default)]
    pub state: Option<String>,
    /// How the screenshot compared with the Baseline (`matched`, `written`,
    /// `updated`, `mismatch`, `unverified`, `unrecorded`).
    #[serde(default)]
    pub outcome: Option<String>,
    /// `sha256` of the screenshot, which is stored under `/media/<hash>`.
    #[serde(default)]
    pub hash: Option<String>,
}

/// A Scenario Video. `videos.json` in a run's artifacts
/// is a list of these; the files themselves are only on the service.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VideoUpload {
    /// `<feature file>:<line>` as in `screens.json`.
    pub scenario_id: String,
    /// `sha256` of the MP4, which is stored under `/videos/<hash>`.
    pub hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Receipt {
    pub run_id: String,
    pub run_url: String,
    pub overview_svg: String,
    pub overview_png: String,
    pub map_url: String,
}

/// Valid content hash: 64 lowercase hex digits.
pub fn is_hash(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Valid project name or run id: safe as a single path segment.
pub fn is_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && !s.starts_with('.')
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
}
