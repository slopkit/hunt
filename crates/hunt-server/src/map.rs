//! The Experience Map: Screens grouped with their Screen States, and the
//! paths between them, built from the runs on the main branch.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::Serialize;
use serde_json::Value;

use crate::model::{RunRecord, ScreenEntry, Status, node_key};

/// How many of the newest runs on the branch the map is built from. A run
/// with `--tags` only touches some Screens, so one run is not enough.
pub const MAX_RUNS: usize = 50;

#[derive(Debug, Clone, Serialize)]
pub struct ExperienceMap {
    pub project: String,
    pub branch: String,
    /// The runs the map was built from, newest first.
    pub runs: Vec<String>,
    pub screens: Vec<ScreenNode>,
    pub edges: Vec<Edge>,
    /// The run whose `map.json` (a Mapping Run) annotated the map, if any.
    pub coverage_from: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScreenNode {
    pub name: String,
    pub states: Vec<StateNode>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StateNode {
    pub state: Option<String>,
    pub key: String,
    /// The latest screenshot, under `/media/<hash>`.
    pub screenshot: Option<String>,
    pub status: Status,
    pub outcome: Option<String>,
    pub run: String,
    pub commit: String,
    pub seen_at_ms: u64,
    pub scenarios: Vec<String>,
    /// Function Coverage from a Mapping Run, as that run's `map.json` has it.
    pub coverage: Option<Value>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Edge {
    pub from: String,
    pub to: String,
    /// What the user did between the two Screens (the Action Steps).
    pub label: String,
    pub scenarios: Vec<String>,
    /// In how many of the runs the path was taken.
    pub runs: usize,
    pub status: Status,
    pub coverage: Option<Value>,
}

/// Screens of one Scenario in the order they were reached.
fn paths(run: &RunRecord) -> Vec<Vec<&ScreenEntry>> {
    let mut by: BTreeMap<&str, Vec<&ScreenEntry>> = BTreeMap::new();
    for s in &run.screens {
        by.entry(&s.scenario_id).or_default().push(s);
    }
    by.into_values()
        .map(|mut v| {
            v.sort_by_key(|s| s.step);
            v
        })
        .collect()
}

/// What happened between two Screens: the Action Steps after the first and up
/// to the second, else the second's Step.
fn edge_label(run: &RunRecord, a: &ScreenEntry, b: &ScreenEntry) -> String {
    let steps = run
        .scenarios
        .iter()
        .find(|sc| sc.name.as_str() == a.scenario.as_deref().unwrap_or("\0"))
        .map(|sc| &sc.steps);
    let Some(steps) = steps else {
        return String::new();
    };
    let between = steps
        .get(a.step + 1..=b.step.min(steps.len().saturating_sub(1)))
        .unwrap_or(&[]);
    let actions: Vec<&str> = between
        .iter()
        .filter(|s| s.kind == "Action")
        .map(|s| s.text.as_str())
        .collect();
    if actions.is_empty() {
        between.last().map(|s| s.text.clone()).unwrap_or_default()
    } else {
        actions.join(", ")
    }
}

pub fn build(
    project: &str,
    branch: &str,
    runs: &[Arc<RunRecord>],
    mapping: impl Fn(&RunRecord) -> Option<Value>,
) -> ExperienceMap {
    let used: Vec<&Arc<RunRecord>> = runs
        .iter()
        .filter(|r| r.branch == branch)
        .take(MAX_RUNS)
        .collect();
    let mut nodes: BTreeMap<String, (String, StateNode)> = BTreeMap::new();
    let mut edges: BTreeMap<(String, String, String), Edge> = BTreeMap::new();

    for run in &used {
        let mut edge_seen = std::collections::BTreeSet::new();
        for path in paths(run) {
            for s in &path {
                nodes.entry(s.key()).or_insert_with(|| {
                    let scenarios: Vec<String> = run
                        .screens
                        .iter()
                        .filter(|o| o.key() == s.key())
                        .filter_map(|o| o.scenario.clone())
                        .collect::<std::collections::BTreeSet<_>>()
                        .into_iter()
                        .collect();
                    (
                        s.screen.clone(),
                        StateNode {
                            state: s.state.clone(),
                            key: s.key(),
                            screenshot: s.hash.clone(),
                            status: s.status,
                            outcome: s.outcome.clone(),
                            run: run.id.clone(),
                            commit: run.commit.clone(),
                            seen_at_ms: run.uploaded_at_ms,
                            scenarios,
                            coverage: None,
                        },
                    )
                });
            }
            for w in path.windows(2) {
                let (a, b) = (w[0], w[1]);
                if a.key() == b.key() {
                    continue;
                }
                let k = (a.key(), b.key(), edge_label(run, a, b));
                let e = edges.entry(k.clone()).or_insert_with(|| Edge {
                    from: k.0.clone(),
                    to: k.1.clone(),
                    label: k.2.clone(),
                    scenarios: vec![],
                    runs: 0,
                    status: b.status,
                    coverage: None,
                });
                if edge_seen.insert(k) {
                    e.runs += 1;
                }
                if e.runs == 1 {
                    e.status = b.status; // from the newest run that took it
                }
                if let Some(n) = &b.scenario {
                    if !e.scenarios.contains(n) {
                        e.scenarios.push(n.clone());
                    }
                }
            }
        }
    }

    // Function Coverage from the newest Mapping Run's map.json, if any.
    let coverage_from = used.iter().find(|r| r.has_map).map(|r| r.id.clone());
    if let Some(map) = used.iter().find(|r| r.has_map).and_then(|r| mapping(r)) {
        annotate(&map, &mut nodes, &mut edges);
    }

    let mut screens: BTreeMap<String, ScreenNode> = BTreeMap::new();
    for (name, state) in nodes.into_values() {
        screens
            .entry(name.clone())
            .or_insert_with(|| ScreenNode {
                name,
                states: vec![],
            })
            .states
            .push(state);
    }
    for s in screens.values_mut() {
        s.states.sort_by(|a, b| a.state.cmp(&b.state));
    }
    ExperienceMap {
        project: project.to_string(),
        branch: branch.to_string(),
        runs: used.iter().map(|r| r.id.clone()).collect(),
        screens: screens.into_values().collect(),
        edges: edges.into_values().collect(),
        coverage_from,
    }
}

/// `"screen"`, `"screen · state"` or `{screen, state}` as a node key.
fn node_ref(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Object(m) => {
            let screen = m.get("screen").and_then(Value::as_str)?;
            Some(node_key(
                screen,
                m.get("state")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty()),
            ))
        }
        _ => None,
    }
}

fn covered(part: &Value) -> Option<&Value> {
    part.get("coverage").or_else(|| part.get("services"))
}

/// Reads coverage off a Mapping Run's `map.json` without depending on more of
/// its shape than `nodes[].{screen,state|id,services}` and
/// `edges[].{from,to,services}`. Maps of Hunt before 0.8 have the functions
/// themselves there, as `coverage`. Anything else is ignored.
fn annotate(
    map: &Value,
    nodes: &mut BTreeMap<String, (String, StateNode)>,
    edges: &mut BTreeMap<(String, String, String), Edge>,
) {
    for n in map
        .get("nodes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let key = node_ref(n).or_else(|| n.get("id").and_then(Value::as_str).map(String::from));
        if let (Some(key), Some(cov)) = (key, covered(n)) {
            if let Some((_, node)) = nodes.get_mut(&key) {
                node.coverage = Some(cov.clone());
            }
        }
    }
    for e in map
        .get("edges")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let (Some(from), Some(to), Some(cov)) = (
            e.get("from").and_then(node_ref),
            e.get("to").and_then(node_ref),
            covered(e),
        ) else {
            continue;
        };
        for ((f, t, _), edge) in edges.iter_mut() {
            if *f == from && *t == to {
                edge.coverage = Some(cov.clone());
            }
        }
    }
}

/// A short label for a coverage value.
pub fn coverage_label(v: &Value) -> String {
    match v {
        Value::Number(n) => n.to_string(),
        Value::Array(a) => format!("{} functions", a.len()),
        // A Mapping Run's coverage: service -> file -> { functions: [...] }.
        Value::Object(m)
            if !m.is_empty()
                && m.values().all(|files| {
                    files.as_object().is_some_and(|f| {
                        f.values()
                            .all(|c| c.get("functions").is_some_and(Value::is_array))
                    })
                }) =>
        {
            m.iter()
                .map(|(service, files)| {
                    let files = files.as_object().unwrap();
                    let n: usize = files
                        .values()
                        .filter_map(|c| c["functions"].as_array())
                        .map(Vec::len)
                        .sum();
                    format!("{service}: {n} functions in {} files", files.len())
                })
                .collect::<Vec<_>>()
                .join("; ")
        }
        Value::Object(m)
            if !m.is_empty()
                && m.values()
                    .all(|t| t.get("files").is_some_and(Value::is_u64)) =>
        {
            let service = |(name, t): (&String, &Value)| {
                format!(
                    "{name}: {} functions in {} files",
                    t["functions"], t["files"]
                )
            };
            m.iter().map(service).collect::<Vec<_>>().join("; ")
        }
        Value::Object(m) => {
            if let Some(a) = m.get("functions").and_then(Value::as_array) {
                format!("{} functions", a.len())
            } else if let Some(n) = m.get("functions").and_then(Value::as_u64) {
                format!("{n} functions")
            } else {
                let s = v.to_string();
                if s.len() > 60 {
                    format!("{}...", &s[..57])
                } else {
                    s
                }
            }
        }
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ScenarioResult, StepResult};

    fn entry(
        step: usize,
        screen: &str,
        state: Option<&str>,
        hash: &str,
        outcome: &str,
    ) -> ScreenEntry {
        ScreenEntry {
            scenario_id: "f:1".into(),
            scenario: Some("S".into()),
            step,
            step_text: None,
            screen: screen.into(),
            state: state.map(String::from),
            outcome: Some(outcome.into()),
            hash: Some(hash.into()),
            status: Status::Passed,
        }
    }

    fn run(
        id: &str,
        at: u64,
        branch: &str,
        screens: Vec<ScreenEntry>,
        has_map: bool,
    ) -> Arc<RunRecord> {
        let st = |t: &str, k: &str| StepResult {
            text: t.into(),
            kind: k.into(),
            status: "PASSED".into(),
            duration_ms: None,
        };
        Arc::new(RunRecord {
            id: id.into(),
            project: "p".into(),
            branch: branch.into(),
            commit: "c".into(),
            environment: None,
            uploaded_at_ms: at,
            scenarios: vec![ScenarioResult {
                key: "f:1".into(),
                name: "S".into(),
                status: Status::Passed,
                error: None,
                duration_ms: None,
                steps: vec![
                    st("open", "Context"),
                    st("see a", "Outcome"),
                    st("click go", "Action"),
                    st("see b", "Outcome"),
                ],
            }],
            screens,
            videos: vec![],
            tapes: vec![],
            has_messages: true,
            has_map,
        })
    }

    #[test]
    fn groups_states_takes_latest_and_links_screens() {
        let old = run(
            "old",
            1,
            "main",
            vec![
                entry(1, "a", None, "h1", "written"),
                entry(3, "b", Some("done"), "h2", "written"),
            ],
            false,
        );
        let new = run(
            "new",
            2,
            "main",
            vec![entry(1, "a", None, "h3", "updated")],
            false,
        );
        let other = run(
            "feat",
            3,
            "feature",
            vec![entry(1, "z", None, "h9", "written")],
            false,
        );
        let runs = vec![other, new, old]; // newest upload first, as the store gives them
        let m = build("p", "main", &runs, |_| None);
        assert_eq!(m.runs, ["new", "old"]);
        let names: Vec<_> = m.screens.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(
            names,
            ["a", "b"],
            "feature branch Screens are not on the map"
        );
        assert_eq!(
            m.screens[0].states[0].screenshot.as_deref(),
            Some("h3"),
            "latest screenshot wins"
        );
        assert_eq!(m.edges.len(), 1);
        assert_eq!(
            (m.edges[0].from.as_str(), m.edges[0].to.as_str()),
            ("a", "b · done")
        );
        assert_eq!(m.edges[0].label, "click go");
    }

    #[test]
    fn coverage_from_a_mapping_run_is_optional_and_tolerant() {
        let r = run(
            "r",
            1,
            "main",
            vec![
                entry(1, "a", None, "h1", "matched"),
                entry(3, "b", None, "h2", "matched"),
            ],
            true,
        );
        let none = build("p", "main", std::slice::from_ref(&r), |_| None);
        assert!(none.screens[0].states[0].coverage.is_none());
        let junk = build("p", "main", std::slice::from_ref(&r), |_| {
            Some(serde_json::json!("not an object"))
        });
        assert!(junk.screens[0].states[0].coverage.is_none());
        let map = serde_json::json!({
            "nodes": [{"screen": "a", "coverage": {"functions": ["f", "g"]}}, {"id": "b", "coverage": 7}, {"screen": "gone", "coverage": 1}],
            "edges": [{"from": "a", "to": {"screen": "b"}, "coverage": 3}]
        });
        let m = build("p", "main", std::slice::from_ref(&r), |_| Some(map.clone()));
        assert_eq!(
            coverage_label(m.screens[0].states[0].coverage.as_ref().unwrap()),
            "2 functions"
        );
        assert_eq!(
            coverage_label(m.screens[1].states[0].coverage.as_ref().unwrap()),
            "7"
        );
        assert_eq!(m.edges[0].coverage, Some(serde_json::json!(3)));
        assert_eq!(m.coverage_from.as_deref(), Some("r"));
        let totals = serde_json::json!({"nodes": [{"screen": "a", "services": {"browser": {"files": 3, "functions": 7, "whole_files": 1}}}]});
        let m = build("p", "main", std::slice::from_ref(&r), |_| {
            Some(totals.clone())
        });
        let label = coverage_label(m.screens[0].states[0].coverage.as_ref().unwrap());
        assert_eq!(label, "browser: 7 functions in 3 files");
    }

    #[test]
    fn labels_service_file_coverage_from_hunt_run_map() {
        let c = serde_json::json!({"api": {"a.rs": {"functions": [{"name": "f"}, {"name": "g"}]}, "b.rs": {"functions": []}}, "web": {"w.ts": {"granularity": "script", "functions": []}}});
        assert_eq!(
            coverage_label(&c),
            "api: 2 functions in 2 files; web: 0 functions in 1 files"
        );
    }
}
