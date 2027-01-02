//! Cucumber Messages output: a run as newline-delimited JSON envelopes that
//! Cucumber tooling (HTML reports, `@cucumber/query`, Reporting services)
//! reads. Written in order: `meta`; per Feature file `source`,
//! `gherkinDocument` and its `pickle`s; `stepDefinition`s; `testRunStarted`;
//! per Scenario `testCase`, `testCaseStarted`, its Steps' `testStepStarted` /
//! `testStepFinished`, `testCaseFinished`; and `testRunFinished`.
//!
//! A Scenario's messages are written together once it has finished, in
//! Scenario order whatever the number of workers, so the stream is the same
//! from run to run apart from times.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use gherkin::{Background, Feature, GherkinEnv, Scenario, Step, StepType, Table};
use serde_json::{Value, json};

use crate::protocol::{StepDefinition, StepStatus};
use crate::runner::{ScenarioOutcome, now_ms};
use crate::suite::{ScenarioRun, StepKind, StepRun};

/// The Cucumber Messages protocol version this output follows.
pub const PROTOCOL_VERSION: &str = "35.0.0";

/// Ids of the nodes of one Gherkin document that pickles refer to.
#[derive(Default)]
struct DocIds {
    language: String,
    /// Step id by the line the Step is on.
    steps: HashMap<usize, String>,
    /// Scenario id by line.
    scenarios: HashMap<usize, String>,
    /// Examples table body row id by line.
    rows: HashMap<usize, String>,
    /// Tag nodes `(name, id)` by the line of the node that carries them.
    tags: HashMap<usize, Vec<(String, String)>>,
    /// Line of the Examples whose table has a body row on a line.
    examples_of_row: HashMap<usize, usize>,
    feature_line: usize,
}

pub struct MessageWriter<W: Write> {
    out: W,
    root: PathBuf,
    next_id: u64,
    run_id: String,
    docs: HashMap<String, DocIds>,
    pickles: HashMap<String, (String, Vec<String>)>,
    definitions: Vec<(String, StepDefinition)>,
}

impl<W: Write> MessageWriter<W> {
    /// `root` is the directory URIs are relative to (where `hunt.toml` is).
    pub fn new(out: W, root: &Path) -> Self {
        Self {
            out,
            root: root.to_path_buf(),
            next_id: 0,
            run_id: String::new(),
            docs: HashMap::new(),
            pickles: HashMap::new(),
            definitions: Vec::new(),
        }
    }

    fn id(&mut self) -> String {
        let id = self.next_id;
        self.next_id += 1;
        id.to_string()
    }

    fn emit(&mut self, kind: &str, body: Value) -> Result<()> {
        let mut line = serde_json::to_vec(&json!({ kind: body }))?;
        line.push(b'\n');
        self.out.write_all(&line)?;
        self.out.flush()?;
        Ok(())
    }

    fn uri(&self, path: &Path) -> String {
        path.strip_prefix(&self.root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/")
    }

    /// Writes everything that comes before the first Scenario: `meta`, the
    /// sources, documents and pickles of `scenarios`, the Step definitions
    /// the Step Host loaded, and `testRunStarted`.
    pub fn start(
        &mut self,
        scenarios: &[ScenarioRun],
        definitions: &[StepDefinition],
        runtime: &str,
    ) -> Result<()> {
        let (rt_name, rt_version) = runtime.split_once(' ').unwrap_or((runtime, ""));
        self.emit(
            "meta",
            json!({
                "protocolVersion": PROTOCOL_VERSION,
                "implementation": { "name": "hunt", "version": env!("CARGO_PKG_VERSION") },
                "runtime": { "name": rt_name, "version": rt_version },
                "os": { "name": std::env::consts::OS },
                "cpu": { "name": std::env::consts::ARCH },
            }),
        )?;

        let mut files: Vec<PathBuf> = Vec::new();
        for s in scenarios {
            let path = PathBuf::from(feature_path(&s.id));
            if !files.contains(&path) {
                files.push(path);
            }
        }
        for path in &files {
            let source = std::fs::read_to_string(path)
                .with_context(|| format!("cannot read {}", path.display()))?;
            let feature = Feature::parse(&source, GherkinEnv::default())
                .with_context(|| format!("cannot parse {}", path.display()))?;
            let uri = self.uri(path);
            self.emit(
                "source",
                json!({ "uri": uri, "data": source, "mediaType": "text/x.cucumber.gherkin+plain" }),
            )?;
            let (document, ids) = self.document(&uri, &source, &feature);
            self.emit("gherkinDocument", document)?;
            self.docs.insert(uri.clone(), ids);
            for s in scenarios.iter().filter(|s| feature_path(&s.id) == path.to_string_lossy()) {
                let (pickle, id, steps) = self.pickle(&uri, s);
                self.emit("pickle", pickle)?;
                self.pickles.insert(s.id.clone(), (id, steps));
            }
        }

        for d in definitions {
            let id = self.id();
            let (file, line, column) = split_location(d.location.as_deref());
            let uri = self.uri(Path::new(&file));
            let source = if d.regex {
                d.pattern.trim_start_matches('/').rsplit_once('/').map_or(d.pattern.as_str(), |(s, _)| s).to_string()
            } else {
                d.pattern.clone()
            };
            self.emit(
                "stepDefinition",
                json!({
                    "id": id,
                    "pattern": {
                        "source": source,
                        "type": if d.regex { "REGULAR_EXPRESSION" } else { "CUCUMBER_EXPRESSION" },
                    },
                    "sourceReference": {
                        "uri": uri,
                        "location": { "line": line, "column": column },
                    },
                }),
            )?;
            self.definitions.push((id, d.clone()));
        }

        self.run_id = self.id();
        let run_id = self.run_id.clone();
        self.emit("testRunStarted", json!({ "id": run_id, "timestamp": timestamp(now_ms()) }))
    }

    /// Writes one finished Scenario.
    pub fn scenario(&mut self, o: &ScenarioOutcome) -> Result<()> {
        let (pickle_id, step_ids) = self
            .pickles
            .get(&o.scenario.id)
            .cloned()
            .with_context(|| format!("no pickle for {}", o.scenario.id))?;
        let case_id = self.id();
        let test_step_ids: Vec<String> = o.steps.iter().map(|_| self.id()).collect();

        let mut test_steps = Vec::new();
        for (i, step) in o.steps.iter().enumerate() {
            let mut ts = json!({ "id": test_step_ids[i], "pickleStepId": step_ids[i] });
            let defs: Vec<&String> = match (step.definition, step.status) {
                (Some(d), _) => self.definitions.get(d).map(|(id, _)| id).into_iter().collect(),
                (None, StepStatus::Ambiguous) => self
                    .definitions
                    .iter()
                    .filter(|(_, d)| {
                        step.candidates.iter().any(|c| {
                            c == format!("{}  {}", d.pattern, d.location.as_deref().unwrap_or("")).trim()
                        })
                    })
                    .map(|(id, _)| id)
                    .collect(),
                _ => Vec::new(),
            };
            if !defs.is_empty() {
                ts["stepDefinitionIds"] = json!(defs);
            }
            if step.definition.is_some() {
                ts["stepMatchArgumentsLists"] = json!([{ "stepMatchArguments": step.arguments.iter().map(|a| {
                    let mut arg = json!({ "group": group(&a.group) });
                    if let Some(n) = &a.parameter_type_name {
                        arg["parameterTypeName"] = json!(n);
                    }
                    arg
                }).collect::<Vec<_>>() }]);
            }
            test_steps.push(ts);
        }
        self.emit(
            "testCase",
            json!({
                "id": case_id,
                "pickleId": pickle_id,
                "testRunStartedId": self.run_id,
                "testSteps": test_steps,
            }),
        )?;

        let started_id = self.id();
        self.emit(
            "testCaseStarted",
            json!({
                "id": started_id,
                "testCaseId": case_id,
                "attempt": 0,
                "workerId": o.worker.to_string(),
                "timestamp": timestamp(o.started_ms),
            }),
        )?;
        for (i, step) in o.steps.iter().enumerate() {
            self.emit(
                "testStepStarted",
                json!({
                    "testCaseStartedId": started_id,
                    "testStepId": test_step_ids[i],
                    "timestamp": timestamp(step.started_ms),
                }),
            )?;
            let mut result = json!({
                "status": status(step.status),
                "duration": duration(step.duration_ms),
            });
            if let Some(e) = &step.error {
                result["message"] = json!(e.stack.as_deref().unwrap_or(&e.message));
                result["exception"] = json!({
                    "type": "Error",
                    "message": e.message,
                    "stackTrace": e.stack,
                });
            }
            self.emit(
                "testStepFinished",
                json!({
                    "testCaseStartedId": started_id,
                    "testStepId": test_step_ids[i],
                    "testStepResult": result,
                    "timestamp": timestamp(step.started_ms + step.duration_ms.round() as u64),
                }),
            )?;
        }
        self.emit(
            "testCaseFinished",
            json!({
                "testCaseStartedId": started_id,
                "willBeRetried": false,
                "timestamp": timestamp(o.started_ms + o.duration_ms.round() as u64),
            }),
        )
    }

    pub fn finish(&mut self, success: bool) -> Result<()> {
        let run_id = self.run_id.clone();
        self.emit(
            "testRunFinished",
            json!({ "success": success, "testRunStartedId": run_id, "timestamp": timestamp(now_ms()) }),
        )
    }

    fn document(&mut self, uri: &str, source: &str, f: &Feature) -> (Value, DocIds) {
        let mut ids = DocIds {
            language: language(source),
            feature_line: f.position.line,
            ..Default::default()
        };
        let mut children = Vec::new();
        if let Some(b) = &f.background {
            children.push(json!({ "background": self.background(b, &mut ids) }));
        }
        for s in &f.scenarios {
            children.push(json!({ "scenario": self.scenario_node(source, s, &mut ids) }));
        }
        for r in &f.rules {
            let mut rc = Vec::new();
            if let Some(b) = &r.background {
                rc.push(json!({ "background": self.background(b, &mut ids) }));
            }
            for s in &r.scenarios {
                rc.push(json!({ "scenario": self.scenario_node(source, s, &mut ids) }));
            }
            let id = self.id();
            let tags = self.tags(source, r.position.line, &r.tags, &mut ids);
            children.push(json!({ "rule": {
                "id": id,
                "location": loc(r.position.line, r.position.col),
                "keyword": r.keyword,
                "name": r.name,
                "description": r.description.clone().unwrap_or_default(),
                "tags": tags,
                "children": rc,
            }}));
        }
        let tags = self.tags(source, f.position.line, &f.tags, &mut ids);
        (
            json!({
                "uri": uri,
                "feature": {
                    "location": loc(f.position.line, f.position.col),
                    "tags": tags,
                    "language": ids.language,
                    "keyword": f.keyword,
                    "name": f.name,
                    "description": f.description.clone().unwrap_or_default(),
                    "children": children,
                },
                "comments": [],
            }),
            ids,
        )
    }

    fn background(&mut self, b: &Background, ids: &mut DocIds) -> Value {
        json!({
            "id": self.id(),
            "location": loc(b.position.line, b.position.col),
            "keyword": b.keyword,
            "name": b.name,
            "description": b.description.clone().unwrap_or_default(),
            "steps": b.steps.iter().map(|s| self.step_node(s, ids)).collect::<Vec<_>>(),
        })
    }

    fn scenario_node(&mut self, source: &str, s: &Scenario, ids: &mut DocIds) -> Value {
        let id = self.id();
        ids.scenarios.insert(s.position.line, id.clone());
        let steps: Vec<Value> = s.steps.iter().map(|st| self.step_node(st, ids)).collect();
        let mut examples = Vec::new();
        for e in &s.examples {
            let tags = self.tags(source, e.position.line, &e.tags, ids);
            let (header, body) = match &e.table {
                Some(t) => {
                    let (h, b) = t.rows.split_first().map_or((None, &[][..]), |(h, b)| (Some(h), b));
                    (h.map(|h| (t.position.line, h)), b)
                }
                None => (None, &[][..]),
            };
            let table_header = header.map(|(line, cells)| {
                json!({ "id": self.id(), "location": loc(line, 0), "cells": cells_json(line, cells) })
            });
            let mut table_body = Vec::new();
            let header_line = header.map_or(0, |h| h.0);
            for (i, row) in body.iter().enumerate() {
                let line = header_line + 1 + i;
                let rid = self.id();
                ids.rows.insert(line, rid.clone());
                ids.examples_of_row.insert(line, e.position.line);
                table_body.push(json!({ "id": rid, "location": loc(line, 0), "cells": cells_json(line, row) }));
            }
            let mut node = json!({
                "id": self.id(),
                "location": loc(e.position.line, e.position.col),
                "keyword": e.keyword,
                "name": e.name.clone().unwrap_or_default(),
                "description": e.description.clone().unwrap_or_default(),
                "tags": tags,
                "tableBody": table_body,
            });
            if let Some(h) = table_header {
                node["tableHeader"] = h;
            }
            examples.push(node);
        }
        let tags = self.tags(source, s.position.line, &s.tags, ids);
        json!({
            "id": id,
            "location": loc(s.position.line, s.position.col),
            "keyword": s.keyword,
            "name": s.name,
            "description": s.description.clone().unwrap_or_default(),
            "steps": steps,
            "examples": examples,
            "tags": tags,
        })
    }

    fn step_node(&mut self, s: &Step, ids: &mut DocIds) -> Value {
        let id = self.id();
        ids.steps.insert(s.position.line, id.clone());
        let mut node = json!({
            "id": id,
            "location": loc(s.position.line, s.position.col),
            "keyword": s.keyword,
            "keywordType": keyword_type(s),
            "text": s.value,
        });
        if let Some(d) = &s.docstring {
            node["docString"] = json!({
                "location": loc(s.position.line + 1, 0),
                "content": trim_newlines(d),
                "delimiter": "\"\"\"",
            });
        }
        if let Some(t) = &s.table {
            node["dataTable"] = data_table(self, t);
        }
        node
    }

    /// Tag nodes for the tags on the lines above `line`. The parser does not
    /// report tag positions, so they are found in the source.
    fn tags(&mut self, source: &str, line: usize, names: &[String], ids: &mut DocIds) -> Vec<Value> {
        let lines: Vec<&str> = source.lines().collect();
        let mut out = Vec::new();
        let mut found: HashMap<&str, usize> = HashMap::new();
        let mut at = line.saturating_sub(1);
        while at >= 1 {
            let text = lines.get(at - 1).map_or("", |l| l.trim());
            if text.starts_with('@') {
                for t in text.split_whitespace().take_while(|t| t.starts_with('@')) {
                    found.entry(t).or_insert(at);
                }
            } else if !text.starts_with('#') && !text.is_empty() {
                break;
            }
            at -= 1;
        }
        for name in names {
            let name = &format!("@{}", name.trim_start_matches('@'));
            let line_of = found.get(name.as_str()).copied().unwrap_or(line);
            let id = self.id();
            ids.tags.entry(line).or_default().push((name.clone(), id.clone()));
            out.push(json!({ "id": id, "location": loc(line_of, 0), "name": name }));
        }
        out
    }

    fn pickle(&mut self, uri: &str, s: &ScenarioRun) -> (Value, String, Vec<String>) {
        let id = self.id();
        let ids = &self.docs[uri];
        let row = ids.rows.get(&s.line).cloned().filter(|_| s.line != s.scenario_line);
        let mut ast: Vec<String> = ids.scenarios.get(&s.scenario_line).cloned().into_iter().collect();
        ast.extend(row.clone());
        let example_line = ids.examples_of_row.get(&s.line).copied();
        let tag_nodes = |name: &str| -> Option<String> {
            let owners = [Some(s.scenario_line), example_line, Some(ids.feature_line)];
            for owner in owners.into_iter().flatten() {
                if let Some(t) = ids.tags.get(&owner).and_then(|ts| ts.iter().find(|(n, _)| n == name)) {
                    return Some(t.1.clone());
                }
            }
            ids.tags.values().flatten().find(|(n, _)| n == name).map(|t| t.1.clone())
        };
        let tags: Vec<Value> = s
            .tags
            .iter()
            .map(|t| {
                let name = format!("@{t}");
                json!({ "name": name, "astNodeId": tag_nodes(&name).unwrap_or_default() })
            })
            .collect();
        let language = ids.language.clone();
        let step_ast: Vec<(Option<String>, &StepRun)> = s
            .steps
            .iter()
            .map(|st| (ids.steps.get(&st.line).cloned(), st))
            .collect();
        let mut step_ids = Vec::new();
        let mut steps = Vec::new();
        for (node, st) in step_ast {
            let step_id = self.id();
            step_ids.push(step_id.clone());
            let mut ast_ids: Vec<String> = node.into_iter().collect();
            ast_ids.extend(row.clone());
            let mut step = json!({
                "id": step_id,
                "text": st.text,
                "type": match st.ty {
                    StepKind::Given => "Context",
                    StepKind::When => "Action",
                    StepKind::Then => "Outcome",
                },
                "astNodeIds": ast_ids,
            });
            if let Some(d) = &st.doc_string {
                step["argument"] = json!({ "docString": { "content": d } });
            } else if let Some(t) = &st.table {
                step["argument"] = json!({ "dataTable": { "rows": t.iter().map(|r| json!({
                    "cells": r.iter().map(|c| json!({ "value": c })).collect::<Vec<_>>(),
                })).collect::<Vec<_>>() } });
            }
            steps.push(step);
        }
        (
            json!({
                "id": id,
                "uri": uri,
                "name": s.name,
                "language": language,
                "steps": steps,
                "tags": tags,
                "astNodeIds": ast,
            }),
            id,
            step_ids,
        )
    }
}

fn data_table<W: Write>(w: &mut MessageWriter<W>, t: &Table) -> Value {
    json!({
        "location": loc(t.position.line, 0),
        "rows": t.rows.iter().enumerate().map(|(i, r)| json!({
            "id": w.id(),
            "location": loc(t.position.line + i, 0),
            "cells": cells_json(t.position.line + i, r),
        })).collect::<Vec<_>>(),
    })
}

fn cells_json(line: usize, cells: &[String]) -> Vec<Value> {
    cells
        .iter()
        .map(|c| json!({ "location": loc(line, 0), "value": c }))
        .collect()
}

/// A `Location`; the column is left out when the parser did not give one.
fn loc(line: usize, column: usize) -> Value {
    if column > 0 {
        json!({ "line": line, "column": column })
    } else {
        json!({ "line": line })
    }
}

fn keyword_type(s: &Step) -> &'static str {
    match s.keyword.trim() {
        "And" | "But" => "Conjunction",
        "*" => "Unknown",
        _ => match s.ty {
            StepType::Given => "Context",
            StepType::When => "Action",
            StepType::Then => "Outcome",
        },
    }
}

fn trim_newlines(d: &str) -> &str {
    let d = d.strip_prefix("\r\n").or_else(|| d.strip_prefix('\n')).unwrap_or(d);
    d.strip_suffix("\r\n").or_else(|| d.strip_suffix('\n')).unwrap_or(d)
}

fn language(source: &str) -> String {
    source
        .lines()
        .map(str::trim)
        .take_while(|l| l.starts_with('#') || l.starts_with('@') || l.is_empty())
        .find_map(|l| l.strip_prefix('#')?.trim().strip_prefix("language:"))
        .map_or_else(|| "en".to_string(), |l| l.trim().to_string())
}

/// The Feature file path inside a Scenario id (`<path>:<line>`).
fn feature_path(id: &str) -> String {
    id.rsplit_once(':').map_or(id, |(p, _)| p).to_string()
}

fn split_location(location: Option<&str>) -> (String, usize, usize) {
    let Some(loc) = location else { return (String::new(), 1, 1) };
    let mut parts = loc.rsplitn(3, ':');
    let column = parts.next().and_then(|c| c.parse().ok()).unwrap_or(1);
    let line = parts.next().and_then(|c| c.parse().ok()).unwrap_or(1);
    (parts.next().unwrap_or("").to_string(), line, column)
}

fn group(g: &crate::protocol::MatchGroup) -> Value {
    let mut out = json!({ "children": g.children.iter().map(group).collect::<Vec<_>>() });
    if let Some(s) = g.start {
        out["start"] = json!(s);
    }
    if let Some(v) = &g.value {
        out["value"] = json!(v);
    }
    out
}

fn status(s: StepStatus) -> &'static str {
    match s {
        StepStatus::Passed => "PASSED",
        StepStatus::Failed => "FAILED",
        StepStatus::Undefined => "UNDEFINED",
        StepStatus::Ambiguous => "AMBIGUOUS",
        StepStatus::Skipped => "SKIPPED",
    }
}

fn timestamp(ms: u64) -> Value {
    json!({ "seconds": ms / 1000, "nanos": (ms % 1000) * 1_000_000 })
}

fn duration(ms: f64) -> Value {
    let nanos = (ms.max(0.0) * 1_000_000.0) as u64;
    json!({ "seconds": nanos / 1_000_000_000, "nanos": nanos % 1_000_000_000 })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{MatchArgument, MatchGroup, StepError};
    use crate::runner::{ScenarioOutcome, StepOutcome};
    use crate::suite::load_str;

    const SRC: &str = "@t\nFeature: F\n  Background:\n    Given a\n\n  @s\n  Scenario: S\n    When b\n    Then c\n";

    #[test]
    fn splits_locations_and_languages() {
        assert_eq!(split_location(Some("/a/b.ts:12:3")), ("/a/b.ts".into(), 12, 3));
        assert_eq!(split_location(None).1, 1);
        assert_eq!(language("# language: de\nFeature: x"), "de");
        assert_eq!(language("Feature: x"), "en");
        assert_eq!(duration(1500.0)["seconds"], 1);
        assert_eq!(timestamp(2_500)["nanos"], 500_000_000);
    }

    #[test]
    fn writes_a_whole_run() {
        let dir = std::env::temp_dir().join(format!("hunt-msg-{}", crate::trace::random_hex(4)));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("f.feature");
        std::fs::write(&path, SRC).unwrap();
        let scenarios = load_str(&path, SRC).unwrap().scenarios;
        let step = |i: usize, status| StepOutcome {
            step: scenarios[0].steps[i].clone(),
            traceparent: None,
            status,
            error: (status == StepStatus::Failed).then(|| StepError { message: "boom".into(), stack: None }),
            started_ms: 1000,
            duration_ms: 5.0,
            candidates: vec![],
            definition: Some(0),
            arguments: vec![MatchArgument {
                group: MatchGroup { start: Some(0), value: Some("a".into()), children: vec![] },
                parameter_type_name: Some("word".into()),
            }],
            value: None,
        };
        let outcome = ScenarioOutcome {
            scenario: scenarios[0].clone(),
            trace_id: String::new(),
            steps: vec![step(0, StepStatus::Passed), step(1, StepStatus::Failed), step(2, StepStatus::Skipped)],
            hook_error: None,
            logs: vec![],
            started_ms: 1000,
            duration_ms: 10.0,
            worker: 1,
        };
        let defs = vec![StepDefinition {
            keyword: "Given".into(),
            pattern: "a".into(),
            location: Some(format!("{}/steps.ts:3:1", dir.display())),
            regex: false,
            lines: None,
        }];
        let mut out = Vec::new();
        {
            let mut w = MessageWriter::new(&mut out, &dir);
            w.start(&scenarios, &defs, "node 24").unwrap();
            w.scenario(&outcome).unwrap();
            w.finish(false).unwrap();
        }
        let kinds: Vec<String> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap().as_object().unwrap().keys().next().unwrap().clone())
            .collect();
        assert_eq!(
            kinds,
            [
                "meta", "source", "gherkinDocument", "pickle", "stepDefinition", "testRunStarted", "testCase",
                "testCaseStarted", "testStepStarted", "testStepFinished", "testStepStarted", "testStepFinished",
                "testStepStarted", "testStepFinished", "testCaseFinished", "testRunFinished"
            ]
        );
    }
}
