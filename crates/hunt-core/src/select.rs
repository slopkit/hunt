//! Agent selection for CI: which Scenarios a code change can affect.
//!
//! The deterministic part is a pure function ([`decide`]) over the changed
//! files, the latest Step -> file/function [`Index`] and the Scenarios of the
//! checkout. Rules and fallbacks: `docs/ci.md` and the selection ADR.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result};
pub use glob::Pattern;
use serde::{Deserialize, Serialize};

use crate::tags::TagFilter;

/// The latest Step -> code index, as one JSON file (`index.json`).
///
/// ```json
/// { "version": 1, "commit": "abc123",
///   "scenarios": [
///     { "feature": "features/signup.feature", "name": "Signing up",
///       "files": ["src/signup.ts"],
///       "functions": [{ "file": "src/auth.ts", "name": "createUser", "start_line": 10, "end_line": 40 }] } ] }
/// ```
///
/// Paths are relative to the repository root. Line numbers refer to the
/// indexed commit. A function without lines counts as its whole file.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Index {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub commit: Option<String>,
    #[serde(default)]
    pub scenarios: Vec<IndexEntry>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct IndexEntry {
    /// Feature file, relative to the repository root.
    pub feature: String,
    /// Scenario name (every Examples row of an Outline shares it).
    pub name: String,
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default)]
    pub functions: Vec<IndexFunction>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct IndexFunction {
    pub file: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub start_line: Option<u32>,
    #[serde(default)]
    pub end_line: Option<u32>,
}

impl Index {
    /// Reads an index: either the native `index.json` above, or a Mapping
    /// Run's `map.json` (`scenarios[].steps[].coverage`), which is folded into
    /// one entry per Scenario. `None` when the text is neither.
    pub fn parse(text: &str) -> Option<Index> {
        Self::parse_with(text, &BTreeMap::new())
    }

    /// `prefixes` maps a service name to a path prefix put in front of that
    /// service's coverage file paths, for services whose root is not the
    /// repository root (`api` -> `services/api/`).
    pub fn parse_with(text: &str, prefixes: &BTreeMap<String, String>) -> Option<Index> {
        let v: serde_json::Value = serde_json::from_str(text).ok()?;
        let list = v.get("scenarios")?.as_array()?;
        if list.is_empty() {
            return None;
        }
        let from_map = list.iter().any(|s| s.get("steps").is_some());
        if !from_map {
            let idx: Index = serde_json::from_value(v).ok()?;
            return Some(idx);
        }
        let mut idx = Index {
            version: 1,
            commit: v.get("commit").and_then(|c| c.as_str()).map(String::from),
            scenarios: Vec::new(),
        };
        for s in list {
            let id = s.get("id").and_then(|i| i.as_str()).unwrap_or("");
            // `<feature path>:<line>`; the feature path is what Scenarios are matched by.
            let feature = id.rsplit_once(':').map(|(f, _)| f).unwrap_or(id);
            let mut entry = IndexEntry {
                feature: norm(feature),
                name: s.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string(),
                ..IndexEntry::default()
            };
            for step in s.get("steps").and_then(|x| x.as_array()).into_iter().flatten() {
                let Some(cov) = step.get("coverage").and_then(|c| c.as_object()) else { continue };
                for (service, files) in cov {
                    let prefix = prefixes.get(service).map(String::as_str).unwrap_or("");
                    for (file, f) in files.as_object().into_iter().flatten() {
                        let path = norm(&format!("{prefix}{file}"));
                        let fns = f.get("functions").and_then(|x| x.as_array()).cloned().unwrap_or_default();
                        if fns.is_empty() {
                            if !entry.files.contains(&path) {
                                entry.files.push(path);
                            }
                            continue;
                        }
                        for func in fns {
                            entry.functions.push(IndexFunction {
                                file: path.clone(),
                                name: func.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string(),
                                start_line: func.get("line").and_then(|n| n.as_u64()).map(|n| n as u32),
                                end_line: func.get("endLine").and_then(|n| n.as_u64()).map(|n| n as u32),
                            });
                        }
                    }
                }
            }
            idx.scenarios.push(entry);
        }
        Some(idx)
    }
}

/// Do two Feature paths name the same file? Index and checkout may be rooted
/// differently (an absolute CI path, a monorepo subdirectory), so one being a
/// path-component suffix of the other counts.
pub fn same_feature(a: &str, b: &str) -> bool {
    let (a, b) = (norm(a), norm(b));
    a == b || a.ends_with(&format!("/{b}")) || b.ends_with(&format!("/{a}"))
}

/// A changed file and, when known, the changed line ranges of its old version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub path: String,
    /// Inclusive old-side line ranges; `None` when only the file is known
    /// (`--changed-files`) or the file is new or binary.
    pub ranges: Option<Vec<(u32, u32)>>,
}

impl Change {
    pub fn file(path: &str) -> Self {
        Change { path: norm(path), ranges: None }
    }
}

pub fn norm(p: &str) -> String {
    p.trim().trim_start_matches("./").replace('\\', "/")
}

/// Changes from `git diff -U0` output.
pub fn parse_diff(diff: &str) -> Vec<Change> {
    let mut out: Vec<Change> = Vec::new();
    let mut old_new_file = false;
    for line in diff.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            // `a/path b/path`; take the b side.
            let path = rest.rsplit_once(" b/").map(|(_, b)| b).unwrap_or(rest);
            out.push(Change { path: norm(path), ranges: Some(Vec::new()) });
            old_new_file = false;
        } else if line.starts_with("new file mode") {
            old_new_file = true;
            if let Some(c) = out.last_mut() {
                c.ranges = None;
            }
        } else if line.starts_with("Binary files") || line.starts_with("rename from") {
            if let Some(c) = out.last_mut() {
                c.ranges = None;
            }
        } else if line.starts_with("@@ ") && !old_new_file {
            // @@ -a,b +c,d @@
            let Some(old) = line.split_whitespace().nth(1) else { continue };
            let old = old.trim_start_matches('-');
            let (a, b) = old.split_once(',').unwrap_or((old, "1"));
            let (Ok(a), Ok(b)) = (a.parse::<u32>(), b.parse::<u32>()) else { continue };
            // b == 0 is a pure insertion after line a: it touches a and a+1.
            let range = if b == 0 { (a, a + 1) } else { (a, a + b - 1) };
            if let Some(Some(r)) = out.last_mut().map(|c| c.ranges.as_mut()) {
                r.push(range);
            }
        }
    }
    out
}

/// A Scenario of the checkout.
#[derive(Debug, Clone)]
pub struct Candidate {
    pub id: String,
    /// Feature file relative to the repository root.
    pub feature: String,
    pub name: String,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Params {
    /// Scenarios that always run (default `@smoke`).
    pub always: Option<TagFilter>,
    /// Changed files that never affect behaviour (docs and the like).
    pub ignore: Vec<Pattern>,
    /// Changed files that make every Scenario suspect (Step definitions, hunt.toml).
    pub full_on: Vec<Pattern>,
    /// Changed files the index does not know that are tolerated before falling back.
    pub unmapped_threshold: usize,
    /// A file mapped by more than this share of Scenarios is shared code: a change falls back to full.
    pub shared_ratio: f64,
}

impl Default for Params {
    fn default() -> Self {
        Params {
            always: TagFilter::parse("@smoke").ok(),
            ignore: DEFAULT_IGNORE.iter().filter_map(|p| Pattern::new(p).ok()).collect(),
            full_on: Vec::new(),
            unmapped_threshold: 0,
            shared_ratio: 0.5,
        }
    }
}

pub const DEFAULT_IGNORE: &[&str] = &["**/*.md", "docs/**", "LICENSE", ".gitignore", ".gitlab/**"];

/// Below this many Scenarios in the index the shared-file rule does not apply:
/// in a tiny suite every file looks shared.
const SHARED_MIN_SCENARIOS: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Selected,
    Full,
}

#[derive(Debug, Clone, Serialize)]
pub struct Decision {
    pub mode: Mode,
    /// Why the run is full, or a one-line account of the selection.
    pub reason: String,
    /// Scenario ids to run, in suite order. Everything when `mode` is full.
    pub selected: Vec<String>,
    /// Of `selected`: those that run because of the always filter.
    pub always: Vec<String>,
    /// Changed file -> the Scenario ids it selected.
    pub by_change: BTreeMap<String, Vec<String>>,
    pub unmapped: Vec<String>,
    pub ignored: Vec<String>,
    /// Scenarios in the checkout that the index has no entry for: they run.
    pub unindexed: Vec<String>,
}

pub fn decide(candidates: &[Candidate], index: Option<&Index>, changes: &[Change], p: &Params) -> Decision {
    let all: Vec<String> = candidates.iter().map(|c| c.id.clone()).collect();
    let always: Vec<String> = candidates
        .iter()
        .filter(|c| p.always.as_ref().is_some_and(|f| f.matches(&c.tags)))
        .map(|c| c.id.clone())
        .collect();
    let mut d = Decision {
        mode: Mode::Selected,
        reason: String::new(),
        selected: Vec::new(),
        always: always.clone(),
        by_change: BTreeMap::new(),
        unmapped: Vec::new(),
        ignored: Vec::new(),
        unindexed: Vec::new(),
    };
    let full = |mut d: Decision, why: String| {
        d.mode = Mode::Full;
        d.reason = why;
        d.selected = all.clone();
        d
    };

    let mut chosen: BTreeSet<String> = always.iter().cloned().collect();
    let mut needs_index = false;
    let mut unmapped_files = Vec::new();

    for ch in changes {
        if let Some(p) = p.full_on.iter().find(|g| g.matches(&ch.path)) {
            return full(d, format!("{} changed (matches full-on {})", ch.path, p.as_str()));
        }
        if p.ignore.iter().any(|g| g.matches(&ch.path)) {
            d.ignored.push(ch.path.clone());
            continue;
        }
        if ch.path.ends_with(".feature") {
            let ids: Vec<String> = candidates.iter().filter(|c| same_feature(&c.feature, &ch.path)).map(|c| c.id.clone()).collect();
            chosen.extend(ids.iter().cloned());
            d.by_change.insert(ch.path.clone(), ids);
            continue;
        }
        needs_index = true;
        let Some(index) = index else { continue };
        let mapping: Vec<&IndexEntry> = index.scenarios.iter().filter(|e| entry_maps(e, &ch.path)).collect();
        if mapping.is_empty() {
            unmapped_files.push(ch.path.clone());
            continue;
        }
        let total = index.scenarios.len();
        if total >= SHARED_MIN_SCENARIOS && (mapping.len() as f64 / total as f64) > p.shared_ratio {
            return full(
                d,
                format!("{} is shared code ({} of {} Scenarios touch it)", ch.path, mapping.len(), total),
            );
        }
        let mut ids = Vec::new();
        for e in mapping.into_iter().filter(|e| entry_hit(e, ch)) {
            ids.extend(candidates.iter().filter(|c| same_feature(&c.feature, &e.feature) && c.name == e.name).map(|c| c.id.clone()));
        }
        chosen.extend(ids.iter().cloned());
        d.by_change.insert(ch.path.clone(), ids);
    }

    if needs_index && index.is_none() {
        return full(d, "no index: cannot map the change to Scenarios".into());
    }
    if unmapped_files.len() > p.unmapped_threshold {
        let shown = unmapped_files.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
        let n = unmapped_files.len();
        d.unmapped = unmapped_files;
        return full(d, format!("{n} changed file(s) not in the index (threshold {}): {shown}", p.unmapped_threshold));
    }
    d.unmapped = unmapped_files;

    // Scenarios the index has never seen are new or renamed: they run.
    if let Some(index) = index {
        for c in candidates {
            if !index.scenarios.iter().any(|e| same_feature(&e.feature, &c.feature) && e.name == c.name) {
                d.unindexed.push(c.id.clone());
                chosen.insert(c.id.clone());
            }
        }
    }

    d.selected = candidates.iter().filter(|c| chosen.contains(&c.id)).map(|c| c.id.clone()).collect();
    d.reason = format!(
        "{} of {} Scenarios: {} always, {} from {} changed file(s), {} not in the index",
        d.selected.len(),
        candidates.len(),
        d.always.len(),
        d.by_change.values().flatten().collect::<BTreeSet<_>>().len(),
        d.by_change.len(),
        d.unindexed.len(),
    );
    d
}

/// Does the entry list this file at all (file or function level)?
fn entry_maps(e: &IndexEntry, path: &str) -> bool {
    e.files.iter().any(|f| norm(f) == path) || e.functions.iter().any(|f| norm(&f.file) == path)
}

/// Does the change touch what the entry recorded? With function line ranges
/// on both sides, only an overlap counts; otherwise the file is enough.
fn entry_hit(e: &IndexEntry, ch: &Change) -> bool {
    let fns: Vec<&IndexFunction> = e.functions.iter().filter(|f| norm(&f.file) == ch.path).collect();
    let listed_whole = e.files.iter().any(|f| norm(f) == ch.path);
    let Some(ranges) = &ch.ranges else { return true };
    if listed_whole || fns.is_empty() || fns.iter().any(|f| f.start_line.is_none()) {
        return true;
    }
    if ranges.is_empty() {
        return true; // mode change only, say: be safe
    }
    fns.iter().any(|f| {
        let (s, e) = (f.start_line.unwrap_or(0), f.end_line.or(f.start_line).unwrap_or(u32::MAX));
        ranges.iter().any(|&(a, b)| a <= e && b >= s)
    })
}

/// The agent hook's answer: ids to add and to remove from the selection.
#[derive(Debug, Default, Deserialize)]
pub struct AgentAnswer {
    #[serde(default)]
    pub add: Vec<String>,
    #[serde(default)]
    pub remove: Vec<String>,
}

/// Applies an agent's answer. Scenarios in the always set cannot be removed;
/// unknown ids are ignored. Returns what was changed, for the log.
pub fn apply_agent(d: &mut Decision, candidates: &[Candidate], answer: &AgentAnswer) -> (usize, usize) {
    if d.mode == Mode::Full {
        return (0, 0);
    }
    let known: BTreeSet<&str> = candidates.iter().map(|c| c.id.as_str()).collect();
    let mut set: BTreeSet<String> = d.selected.iter().cloned().collect();
    let mut added = 0;
    let mut removed = 0;
    for id in &answer.add {
        if known.contains(id.as_str()) && set.insert(id.clone()) {
            added += 1;
        }
    }
    for id in &answer.remove {
        if !d.always.contains(id) && set.remove(id) {
            removed += 1;
        }
    }
    d.selected = candidates.iter().filter(|c| set.contains(&c.id)).map(|c| c.id.clone()).collect();
    (added, removed)
}

/// Parses an agent command's stdout: JSON `{"add":[..],"remove":[..]}`.
pub fn parse_agent_answer(stdout: &str) -> Result<AgentAnswer> {
    serde_json::from_str(stdout.trim()).context("the agent command must print JSON {\"add\":[ids],\"remove\":[ids]}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cand(feature: &str, name: &str, line: usize, tags: &[&str]) -> Candidate {
        Candidate {
            id: format!("{feature}:{line}"),
            feature: feature.into(),
            name: name.into(),
            tags: tags.iter().map(|s| s.to_string()).collect(),
        }
    }
    fn entry(feature: &str, name: &str, files: &[&str]) -> IndexEntry {
        IndexEntry { feature: feature.into(), name: name.into(), files: files.iter().map(|s| s.to_string()).collect(), functions: vec![] }
    }
    fn suite() -> Vec<Candidate> {
        vec![
            cand("f/a.feature", "smoke", 3, &["smoke"]),
            cand("f/a.feature", "signup", 9, &[]),
            cand("f/b.feature", "billing", 3, &[]),
            cand("f/c.feature", "search", 3, &[]),
            cand("f/c.feature", "profile", 9, &[]),
        ]
    }
    fn index() -> Index {
        Index {
            version: 1,
            commit: None,
            scenarios: vec![
                entry("f/a.feature", "smoke", &["src/app.ts"]),
                entry("f/a.feature", "signup", &["src/signup.ts", "src/app.ts"]),
                entry("f/b.feature", "billing", &["src/billing.ts"]),
                entry("f/c.feature", "search", &["src/search.ts"]),
                entry("f/c.feature", "profile", &["src/profile.ts"]),
            ],
        }
    }
    fn ids(d: &Decision) -> Vec<&str> {
        d.selected.iter().map(String::as_str).collect()
    }

    #[test]
    fn selects_mapped_scenarios_plus_smoke() {
        let d = decide(&suite(), Some(&index()), &[Change::file("src/billing.ts")], &Params::default());
        assert_eq!(d.mode, Mode::Selected);
        assert_eq!(ids(&d), ["f/a.feature:3", "f/b.feature:3"]);
    }

    #[test]
    fn no_changes_runs_smoke_only() {
        let d = decide(&suite(), Some(&index()), &[], &Params::default());
        assert_eq!(ids(&d), ["f/a.feature:3"]);
    }

    #[test]
    fn no_index_falls_back_to_full_only_when_code_changed() {
        let d = decide(&suite(), None, &[Change::file("src/billing.ts")], &Params::default());
        assert_eq!(d.mode, Mode::Full);
        assert_eq!(d.selected.len(), 5);
        assert!(d.reason.contains("no index"));
        let d = decide(&suite(), None, &[Change::file("README.md")], &Params::default());
        assert_eq!(d.mode, Mode::Selected);
        assert_eq!(ids(&d), ["f/a.feature:3"]);
    }

    #[test]
    fn unmapped_file_falls_back_beyond_threshold() {
        let ch = [Change::file("src/billing.ts"), Change::file("src/new.ts")];
        let d = decide(&suite(), Some(&index()), &ch, &Params::default());
        assert_eq!(d.mode, Mode::Full);
        assert_eq!(d.unmapped, ["src/new.ts"]);
        let p = Params { unmapped_threshold: 1, ..Params::default() };
        let d = decide(&suite(), Some(&index()), &ch, &p);
        assert_eq!(d.mode, Mode::Selected);
        assert_eq!(ids(&d), ["f/a.feature:3", "f/b.feature:3"]);
    }

    #[test]
    fn shared_file_falls_back() {
        // src/app.ts is in 2 of 5 (<= 0.5): fine. Raise it to 3 of 5.
        let d = decide(&suite(), Some(&index()), &[Change::file("src/app.ts")], &Params::default());
        assert_eq!(d.mode, Mode::Selected);
        let mut idx = index();
        idx.scenarios[2].files.push("src/app.ts".into());
        let d = decide(&suite(), Some(&idx), &[Change::file("src/app.ts")], &Params::default());
        assert_eq!(d.mode, Mode::Full);
        assert!(d.reason.contains("shared"));
        let p = Params { shared_ratio: 1.0, ..Params::default() };
        assert_eq!(decide(&suite(), Some(&idx), &[Change::file("src/app.ts")], &p).mode, Mode::Selected);
    }

    #[test]
    fn full_on_pattern_and_ignore() {
        let p = Params { full_on: vec![Pattern::new("steps/**").unwrap()], ..Params::default() };
        let d = decide(&suite(), Some(&index()), &[Change::file("steps/login.ts")], &p);
        assert_eq!(d.mode, Mode::Full);
        let d = decide(&suite(), Some(&index()), &[Change::file("docs/x.txt"), Change::file("a/b/README.md")], &Params::default());
        assert_eq!(d.ignored.len(), 2);
        assert_eq!(ids(&d), ["f/a.feature:3"]);
    }

    #[test]
    fn changed_feature_selects_its_scenarios_and_new_scenarios_run() {
        let d = decide(&suite(), Some(&index()), &[Change::file("f/c.feature")], &Params::default());
        assert_eq!(ids(&d), ["f/a.feature:3", "f/c.feature:3", "f/c.feature:9"]);
        let mut s = suite();
        s.push(cand("f/d.feature", "brand new", 3, &[]));
        let d = decide(&s, Some(&index()), &[], &Params::default());
        assert_eq!(ids(&d), ["f/a.feature:3", "f/d.feature:3"]);
        assert_eq!(d.unindexed, ["f/d.feature:3"]);
    }

    #[test]
    fn function_ranges_narrow_the_selection() {
        let mut idx = index();
        let f = |s, e| IndexFunction { file: "src/util.ts".into(), name: "f".into(), start_line: Some(s), end_line: Some(e) };
        idx.scenarios[2].functions.push(f(1, 10));
        idx.scenarios[3].functions.push(f(20, 30));
        let hit = |a, b| Change { path: "src/util.ts".into(), ranges: Some(vec![(a, b)]) };
        let d = decide(&suite(), Some(&idx), &[hit(25, 25)], &Params::default());
        assert_eq!(ids(&d), ["f/a.feature:3", "f/c.feature:3"]);
        let d = decide(&suite(), Some(&idx), &[hit(11, 19)], &Params::default());
        assert_eq!(ids(&d), ["f/a.feature:3"]);
        // Without ranges (changed-files list) the whole file counts.
        let d = decide(&suite(), Some(&idx), &[Change::file("src/util.ts")], &Params::default());
        assert_eq!(ids(&d), ["f/a.feature:3", "f/b.feature:3", "f/c.feature:3"]);
    }

    #[test]
    fn parses_git_diff() {
        let diff = "diff --git a/src/a.ts b/src/a.ts\nindex 1..2 100644\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -10,2 +10,3 @@ fn\n@@ -30 +31,0 @@\n\
diff --git a/src/new.ts b/src/new.ts\nnew file mode 100644\n--- /dev/null\n+++ b/src/new.ts\n@@ -0,0 +1,5 @@\n\
diff --git a/x b/x\n@@ -5,0 +6,2 @@\n";
        let c = parse_diff(diff);
        assert_eq!(c.len(), 3);
        assert_eq!(c[0].ranges, Some(vec![(10, 11), (30, 30)]));
        assert_eq!(c[1].path, "src/new.ts");
        assert_eq!(c[1].ranges, None);
        assert_eq!(c[2].ranges, Some(vec![(5, 6)]));
    }

    #[test]
    fn agent_answer_cannot_drop_smoke() {
        let s = suite();
        let mut d = decide(&s, Some(&index()), &[Change::file("src/billing.ts")], &Params::default());
        let ans = parse_agent_answer(r#"{"add":["f/c.feature:9","nope"],"remove":["f/a.feature:3","f/b.feature:3"]}"#).unwrap();
        assert_eq!(apply_agent(&mut d, &s, &ans), (1, 1));
        assert_eq!(ids(&d), ["f/a.feature:3", "f/c.feature:9"]);
    }

    #[test]
    fn reads_a_mapping_runs_map_json() {
        let map = r#"{"version":1,"scenarios":[{"id":"/ci/features/a.feature:3","name":"smoke","steps":[
          {"coverage":{"api":{"src/app.rs":{"granularity":"function","functions":[{"name":"f","line":10,"endLine":20}]},
                            "src/web.js":{"granularity":"script"}}}}]}]}"#;
        let mut pre = BTreeMap::new();
        pre.insert("api".to_string(), "svc/".to_string());
        let i = Index::parse_with(map, &pre).unwrap();
        assert_eq!(i.scenarios[0].functions[0].file, "svc/src/app.rs");
        assert_eq!(i.scenarios[0].functions[0].end_line, Some(20));
        assert_eq!(i.scenarios[0].files, ["svc/src/web.js"]);
        assert!(same_feature(&i.scenarios[0].feature, "features/a.feature"));
        assert!(!same_feature("xfeatures/a.feature", "features/a.feature"));
    }

    #[test]
    fn index_parse_rejects_other_json() {
        assert!(Index::parse(r#"{"nodes":[]}"#).is_none());
        assert!(Index::parse(r#"{"scenarios":[{"feature":"a","name":"b"}]}"#).is_some());
    }
}
