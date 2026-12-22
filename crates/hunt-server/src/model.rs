//! What the service keeps about a run, derived from an upload.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use hunt_remote::wire::{TapeUpload, Upload};

/// A Tape run as uploaded: its result and the hash of its Recording.
pub type TapeRecord = TapeUpload;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Passed,
    Failed,
    /// No Cucumber Messages were uploaded, so the result is not known.
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StepResult {
    pub text: String,
    /// Gherkin step type: `Context`, `Action` or `Outcome`.
    pub kind: String,
    pub status: String,
    /// How long the Step took, when the messages say.
    #[serde(default)]
    pub duration_ms: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScenarioResult {
    /// `<feature uri>:<line>`
    pub key: String,
    pub name: String,
    pub status: Status,
    pub steps: Vec<StepResult>,
    /// The message of the first failing Step.
    pub error: Option<String>,
    /// The Steps' durations added up, when the messages say.
    #[serde(default)]
    pub duration_ms: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScreenEntry {
    pub scenario_id: String,
    /// The Scenario's name, when the messages say which one it is.
    pub scenario: Option<String>,
    pub step: usize,
    /// Text of the Step that declared the Screen.
    pub step_text: Option<String>,
    pub screen: String,
    pub state: Option<String>,
    pub outcome: Option<String>,
    pub hash: Option<String>,
    pub status: Status,
}

impl ScreenEntry {
    /// `screen` or `screen · state`: the node's identity.
    pub fn key(&self) -> String {
        node_key(&self.screen, self.state.as_deref())
    }
}

/// A Scenario Video.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VideoEntry {
    /// The Scenario's name, when the messages say which one it is.
    pub scenario: Option<String>,
    pub scenario_id: String,
    pub hash: String,
    pub status: Status,
}

pub fn node_key(screen: &str, state: Option<&str>) -> String {
    match state {
        Some(s) => format!("{screen} · {s}"),
        None => screen.to_string(),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunRecord {
    pub id: String,
    pub project: String,
    pub branch: String,
    pub commit: String,
    pub environment: Option<String>,
    pub uploaded_at_ms: u64,
    pub scenarios: Vec<ScenarioResult>,
    pub screens: Vec<ScreenEntry>,
    #[serde(default)]
    pub videos: Vec<VideoEntry>,
    pub has_messages: bool,
    pub has_map: bool,
    /// The Tapes the run played.
    #[serde(default)]
    pub tapes: Vec<TapeRecord>,
}

#[derive(Debug, Default, Clone, Serialize)]
pub struct Totals {
    pub scenarios: usize,
    pub passed: usize,
    pub failed: usize,
    pub screens: usize,
    pub matched: usize,
    pub written: usize,
    pub updated: usize,
    pub mismatch: usize,
    pub unverified: usize,
    pub unrecorded: usize,
    pub tapes: usize,
    pub tapes_failed: usize,
}

impl RunRecord {
    pub fn status(&self) -> Status {
        let tape_failed = self.tapes.iter().any(|t| !t.passed);
        if !self.has_messages {
            return if tape_failed
                || self
                    .screens
                    .iter()
                    .any(|s| s.outcome.as_deref() == Some("mismatch"))
            {
                Status::Failed
            } else if self.tapes.is_empty() {
                Status::Unknown
            } else {
                Status::Passed
            };
        }
        let failed = self.scenarios.iter().any(|s| s.status == Status::Failed)
            || self
                .screens
                .iter()
                .any(|s| s.outcome.as_deref() == Some("mismatch"))
            || tape_failed;
        if failed {
            Status::Failed
        } else {
            Status::Passed
        }
    }

    pub fn totals(&self) -> Totals {
        let mut t = Totals {
            scenarios: self.scenarios.len(),
            screens: self.screens.len(),
            tapes: self.tapes.len(),
            tapes_failed: self.tapes.iter().filter(|t| !t.passed).count(),
            ..Default::default()
        };
        for s in &self.scenarios {
            match s.status {
                Status::Passed => t.passed += 1,
                Status::Failed => t.failed += 1,
                Status::Unknown => {}
            }
        }
        for s in &self.screens {
            match s.outcome.as_deref() {
                Some("matched") => t.matched += 1,
                Some("written") => t.written += 1,
                Some("updated") => t.updated += 1,
                Some("mismatch") => t.mismatch += 1,
                Some("unverified") => t.unverified += 1,
                Some("unrecorded") => t.unrecorded += 1,
                _ => {}
            }
        }
        t
    }
}

pub fn ingest(project: &str, up: &Upload, uploaded_at_ms: u64) -> RunRecord {
    let scenarios = up
        .messages
        .as_deref()
        .map(parse_messages)
        .unwrap_or_default();
    let by_key: HashMap<&str, &ScenarioResult> =
        scenarios.iter().map(|s| (s.key.as_str(), s)).collect();
    let find = |scenario_id: &str| {
        // The id in screens.json is a path ending in the feature's URI.
        by_key.iter().find_map(|(key, s)| {
            let tail = scenario_id.strip_suffix(key)?;
            (tail.is_empty() || tail.ends_with('/')).then_some(*s)
        })
    };
    let screens = up
        .screens
        .iter()
        .map(|s| {
            let sc = find(&s.scenario_id);
            let mismatch = s.outcome.as_deref() == Some("mismatch");
            let status = match sc.map(|x| x.status) {
                _ if mismatch => Status::Failed,
                Some(Status::Failed) => Status::Failed,
                Some(Status::Passed) => Status::Passed,
                _ => Status::Unknown,
            };
            ScreenEntry {
                scenario_id: s.scenario_id.clone(),
                scenario: sc.map(|x| x.name.clone()),
                step: s.step,
                step_text: sc.and_then(|x| x.steps.get(s.step)).map(|x| x.text.clone()),
                screen: s.screen.clone(),
                state: s.state.clone().filter(|x| !x.is_empty()),
                outcome: s.outcome.clone(),
                hash: s.hash.clone(),
                status,
            }
        })
        .collect();
    let videos = up
        .videos
        .iter()
        .map(|v| {
            let sc = find(&v.scenario_id);
            VideoEntry {
                scenario: sc.map(|x| x.name.clone()),
                scenario_id: v.scenario_id.clone(),
                hash: v.hash.clone(),
                status: sc.map_or(Status::Unknown, |x| x.status),
            }
        })
        .collect();
    RunRecord {
        id: up.run_id.clone(),
        project: project.to_string(),
        branch: up.branch.clone(),
        commit: up.commit.clone(),
        environment: up.environment.clone(),
        uploaded_at_ms,
        has_messages: up.messages.is_some(),
        has_map: up.map.is_some(),
        scenarios,
        screens,
        videos,
        tapes: up
            .tapes
            .iter()
            .filter(|t| t.cast.as_deref().is_none_or(hunt_remote::wire::is_hash))
            .cloned()
            .collect(),
    }
}

/// A Cucumber Messages `Duration` (`{seconds, nanos}`) in milliseconds.
fn duration_ms(v: &Value) -> Option<f64> {
    let secs = v
        .get("seconds")
        .and_then(|x| x.as_f64().or_else(|| x.as_str()?.parse().ok()))?;
    let nanos = v.get("nanos").and_then(Value::as_f64).unwrap_or(0.0);
    Some(secs * 1000.0 + nanos / 1e6)
}

/// Scenarios, their Steps and results, from Cucumber Messages (NDJSON).
/// Lines that are not understood are skipped.
pub fn parse_messages(text: &str) -> Vec<ScenarioResult> {
    struct Pickle {
        uri: String,
        name: String,
        line: usize,
        steps: Vec<(String, String, String)>, // id, text, type
    }
    let mut ast_line: HashMap<String, usize> = HashMap::new();
    let mut pickles: Vec<(String, Pickle)> = Vec::new();
    // test case id -> (pickle id, step id -> pickle step id)
    let mut cases: HashMap<String, (String, HashMap<String, String>)> = HashMap::new();
    // started id -> case id; per started: step id -> (status, message)
    let mut started: Vec<(String, String)> = Vec::new();
    let mut results: HashMap<String, HashMap<String, (String, Option<String>, Option<f64>)>> =
        HashMap::new();

    fn collect_ast(v: &Value, out: &mut HashMap<String, usize>) {
        match v {
            Value::Object(m) => {
                if let (Some(id), Some(line)) = (
                    m.get("id").and_then(Value::as_str),
                    m.get("location")
                        .and_then(|l| l.get("line"))
                        .and_then(Value::as_u64),
                ) {
                    out.insert(id.to_string(), line as usize);
                }
                m.values().for_each(|c| collect_ast(c, out));
            }
            Value::Array(a) => a.iter().for_each(|c| collect_ast(c, out)),
            _ => {}
        }
    }

    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let Some((kind, body)) = v.as_object().and_then(|m| m.iter().next()) else {
            continue;
        };
        let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(String::from);
        match kind.as_str() {
            "gherkinDocument" => collect_ast(body, &mut ast_line),
            "pickle" => {
                let ids: Vec<String> = body["astNodeIds"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_str().map(String::from))
                            .collect()
                    })
                    .unwrap_or_default();
                // The last node is the Examples row for an Outline, else the Scenario.
                let line = ids
                    .last()
                    .and_then(|id| ast_line.get(id))
                    .copied()
                    .unwrap_or(0);
                let steps = body["steps"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .map(|st| {
                                (
                                    s(st, "id").unwrap_or_default(),
                                    s(st, "text").unwrap_or_default(),
                                    s(st, "type").unwrap_or_default(),
                                )
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                pickles.push((
                    s(body, "id").unwrap_or_default(),
                    Pickle {
                        uri: s(body, "uri").unwrap_or_default(),
                        name: s(body, "name").unwrap_or_default(),
                        line,
                        steps,
                    },
                ));
            }
            "testCase" => {
                let steps = body["testSteps"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|t| Some((s(t, "id")?, s(t, "pickleStepId")?)))
                            .collect()
                    })
                    .unwrap_or_default();
                cases.insert(
                    s(body, "id").unwrap_or_default(),
                    (s(body, "pickleId").unwrap_or_default(), steps),
                );
            }
            "testCaseStarted" => {
                started.push((
                    s(body, "id").unwrap_or_default(),
                    s(body, "testCaseId").unwrap_or_default(),
                ));
            }
            "testStepFinished" => {
                let r = &body["testStepResult"];
                results
                    .entry(s(body, "testCaseStartedId").unwrap_or_default())
                    .or_default()
                    .insert(
                        s(body, "testStepId").unwrap_or_default(),
                        (
                            s(r, "status").unwrap_or_default(),
                            s(r, "message"),
                            duration_ms(&r["duration"]),
                        ),
                    );
            }
            _ => {}
        }
    }

    // The last attempt of each test case wins.
    let mut last: BTreeMap<String, String> = BTreeMap::new();
    for (started_id, case_id) in &started {
        last.insert(case_id.clone(), started_id.clone());
    }
    let mut out = Vec::new();
    for (pickle_id, p) in &pickles {
        let Some((case_id, (_, step_map))) = cases.iter().find(|(_, (pid, _))| pid == pickle_id)
        else {
            continue;
        };
        let mut steps: Vec<StepResult> = p
            .steps
            .iter()
            .map(|(_, text, kind)| StepResult {
                text: text.clone(),
                kind: kind.clone(),
                status: "SKIPPED".into(),
                duration_ms: None,
            })
            .collect();
        let mut error = None;
        let mut failed = false;
        let mut ran = false;
        if let Some(rs) = last.get(case_id).and_then(|sid| results.get(sid)) {
            ran = true;
            for (test_step, pickle_step) in step_map {
                let Some((status, message, took)) = rs.get(test_step) else {
                    continue;
                };
                if let Some(i) = p.steps.iter().position(|(id, _, _)| id == pickle_step) {
                    steps[i].status = status.clone();
                    steps[i].duration_ms = *took;
                }
                if matches!(status.as_str(), "FAILED" | "AMBIGUOUS" | "UNDEFINED") {
                    failed = true;
                    if error.is_none() {
                        error = message
                            .as_deref()
                            .map(|m| m.lines().next().unwrap_or("").to_string());
                    }
                }
            }
        }
        let took: Vec<f64> = steps.iter().filter_map(|s| s.duration_ms).collect();
        out.push(ScenarioResult {
            key: format!("{}:{}", p.uri, p.line),
            name: p.name.clone(),
            status: if !ran {
                Status::Unknown
            } else if failed {
                Status::Failed
            } else {
                Status::Passed
            },
            steps,
            error,
            duration_ms: (!took.is_empty()).then(|| took.iter().sum()),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use hunt_remote::wire::{ScreenUpload, VideoUpload};

    const MESSAGES: &str = r#"
{"gherkinDocument":{"uri":"features/a.feature","feature":{"children":[{"scenario":{"id":"4","location":{"line":3},"name":"One"}}]}}}
{"pickle":{"astNodeIds":["4"],"id":"8","name":"One","uri":"features/a.feature","steps":[{"id":"9","text":"the app is open","type":"Context"},{"id":"10","text":"I click","type":"Action"}]}}
{"testCase":{"id":"22","pickleId":"8","testSteps":[{"id":"23","pickleStepId":"9"},{"id":"24","pickleStepId":"10"}]}}
{"testCaseStarted":{"id":"27","testCaseId":"22"}}
{"testStepFinished":{"testCaseStartedId":"27","testStepId":"23","testStepResult":{"status":"PASSED","duration":{"seconds":1,"nanos":500000000}}}}
{"testStepFinished":{"testCaseStartedId":"27","testStepId":"24","testStepResult":{"status":"FAILED","message":"boom\nstack"}}}
"#;

    #[test]
    fn reads_scenarios_and_results() {
        let s = parse_messages(MESSAGES);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].key, "features/a.feature:3");
        assert_eq!(s[0].status, Status::Failed);
        assert_eq!(s[0].error.as_deref(), Some("boom"));
        assert_eq!(s[0].steps[1].status, "FAILED");
        assert_eq!(s[0].steps[0].duration_ms, Some(1500.0));
        assert_eq!(s[0].duration_ms, Some(1500.0));
    }

    #[test]
    fn matches_screens_to_scenarios_by_path_suffix() {
        let up = Upload {
            run_id: "r".into(),
            branch: "main".into(),
            commit: "abc".into(),
            environment: None,
            messages: Some(MESSAGES.into()),
            screens: vec![
                ScreenUpload {
                    scenario_id: "/w/features/a.feature:3".into(),
                    step: 1,
                    screen: "home".into(),
                    state: None,
                    outcome: Some("matched".into()),
                    hash: None,
                },
                ScreenUpload {
                    scenario_id: "/w/xfeatures/a.feature:3".into(),
                    step: 1,
                    screen: "other".into(),
                    state: None,
                    outcome: None,
                    hash: None,
                },
            ],
            videos: vec![VideoUpload {
                scenario_id: "/w/features/a.feature:3".into(),
                hash: "h".into(),
            }],
            map: None,
            tapes: vec![],
        };
        let run = ingest("p", &up, 1);
        assert_eq!(run.videos[0].scenario.as_deref(), Some("One"));
        assert_eq!(run.videos[0].status, Status::Failed);
        assert_eq!(run.screens[0].scenario.as_deref(), Some("One"));
        assert_eq!(run.screens[0].step_text.as_deref(), Some("I click"));
        assert_eq!(run.screens[0].status, Status::Failed);
        assert_eq!(run.screens[1].scenario, None);
        assert_eq!(run.status(), Status::Failed);
    }

    #[test]
    fn without_messages_the_result_is_unknown() {
        let up = Upload {
            run_id: "r".into(),
            branch: "b".into(),
            commit: "c".into(),
            environment: None,
            messages: None,
            screens: vec![],
            videos: vec![],
            tapes: vec![],
            map: None,
        };
        assert_eq!(ingest("p", &up, 1).status(), Status::Unknown);
    }
}
