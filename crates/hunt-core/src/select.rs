//! Agent selection for CI: which Scenarios a code change can affect.
//!
//! The deterministic part is a pure function ([`decide`]) over the changed
//! files, the latest Step -> file/function [`Index`] and the Scenarios of the
//! checkout. Rules and fallbacks: `docs/ci.md` and the selection ADR.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;

use anyhow::{Context, Result};
pub use glob::Pattern;
use serde::{Deserialize, Serialize};

pub use crate::change::{Change, norm, parse_diff};
use crate::change::{Hunk, Touch, is_css, mentions};
use crate::symbols::{Sources, Symbols, selectors_at, selectors_of};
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
/// `loaded` has the files whose code outside functions a Scenario used, and
/// `outline` every function that is known, whether a Scenario ran it or not.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Index {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub commit: Option<String>,
    #[serde(default)]
    pub scenarios: Vec<IndexEntry>,
    /// File -> first and last line of its functions.
    #[serde(default)]
    pub outline: BTreeMap<String, BTreeSet<(u32, u32)>>,
    /// What ran before the first Scenario, in a product that serves several of them. All need it.
    #[serde(default)]
    pub startup: IndexEntry,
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
    pub loaded: Vec<String>,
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
            ..Index::default()
        };
        for (service, files) in v
            .get("outline")
            .and_then(|o| o.as_object())
            .into_iter()
            .flatten()
        {
            let prefix = prefixes.get(service).map(String::as_str).unwrap_or("");
            for (file, parts) in files.as_object().into_iter().flatten() {
                let parts: BTreeSet<(u32, u32)> =
                    serde_json::from_value(parts.clone()).unwrap_or_default();
                idx.outline
                    .entry(norm(&format!("{prefix}{file}")))
                    .or_default()
                    .extend(parts);
            }
        }
        for s in list {
            // What a Scenario did not get to, or was not recorded, is not in the map. Such a
            // Scenario is left out, so that every change runs it.
            let passed = s
                .get("status")
                .and_then(|x| x.as_str())
                .is_none_or(|x| x == "passed");
            if !passed || s.get("incomplete").is_some_and(|x| !x.is_null()) {
                continue;
            }
            let id = s.get("id").and_then(|i| i.as_str()).unwrap_or("");
            // `<feature path>:<line>`; the feature path is what Scenarios are matched by.
            let feature = id.rsplit_once(':').map(|(f, _)| f).unwrap_or(id);
            let mut entry = IndexEntry {
                feature: norm(feature),
                name: s
                    .get("name")
                    .and_then(|n| n.as_str())
                    .unwrap_or("")
                    .to_string(),
                ..IndexEntry::default()
            };
            for step in s
                .get("steps")
                .and_then(|x| x.as_array())
                .into_iter()
                .flatten()
            {
                entry.add(step.get("coverage"), prefixes);
            }
            idx.scenarios.push(entry);
        }
        idx.startup.add(v.get("startup"), prefixes);
        Some(idx)
    }
}

impl IndexEntry {
    /// Adds the `coverage` of a map: service, then file.
    fn add(&mut self, coverage: Option<&serde_json::Value>, prefixes: &BTreeMap<String, String>) {
        for (service, files) in coverage.and_then(|c| c.as_object()).into_iter().flatten() {
            let prefix = prefixes.get(service).map(String::as_str).unwrap_or("");
            for (file, f) in files.as_object().into_iter().flatten() {
                let path = norm(&format!("{prefix}{file}"));
                let fns = f
                    .get("functions")
                    .and_then(|x| x.as_array())
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                let whole = fns.is_empty()
                    && f.get("granularity").and_then(|g| g.as_str()) != Some("function");
                let list = if whole {
                    &mut self.files
                } else {
                    &mut self.loaded
                };
                if !list.contains(&path) {
                    list.push(path.clone());
                }
                let line = |f: &serde_json::Value, k: &str| {
                    f.get(k).and_then(|n| n.as_u64()).map(|n| n as u32)
                };
                self.functions.extend(fns.iter().map(|f| {
                    IndexFunction {
                        file: path.clone(),
                        name: f
                            .get("name")
                            .and_then(|n| n.as_str())
                            .unwrap_or("")
                            .to_string(),
                        start_line: line(f, "line"),
                        end_line: line(f, "endLine"),
                    }
                }));
            }
        }
    }
}

/// Do two Feature paths name the same file? Index and checkout may be rooted
/// differently (an absolute CI path, a monorepo subdirectory), so one being a
/// path-component suffix of the other counts.
pub fn same_feature(a: &str, b: &str) -> bool {
    let (a, b) = (norm(a), norm(b));
    a == b || a.ends_with(&format!("/{b}")) || b.ends_with(&format!("/{a}"))
}

/// A Scenario of the checkout.
#[derive(Debug, Clone)]
pub struct Candidate {
    pub id: String,
    /// Feature file relative to the repository root.
    pub feature: String,
    pub name: String,
    pub tags: Vec<String>,
    /// The name that reports know it by: `Feature › Scenario`.
    pub title: String,
    /// Line of its `Scenario:`. `None` when lines of the file do not say which Scenario they are
    /// for, as with a `Rule:` that has a Background of its own.
    pub line: Option<u32>,
}

#[derive(Clone)]
pub struct Params {
    /// Scenarios that always run (default `@smoke`).
    pub always: Option<TagFilter>,
    /// Changed files that never affect behaviour (docs and the like).
    pub ignore: Vec<Pattern>,
    /// Changed files that make every Scenario suspect (hunt.toml).
    pub full_on: Vec<Pattern>,
    /// Files with Step definitions. Outside the definitions that the index knows, a change
    /// makes every Scenario suspect: it may be a hook.
    pub steps: Vec<Pattern>,
    /// Names of classes, ids and functions that the product already has somewhere, out of those
    /// that the change brings. `None`: nobody looked.
    pub known_names: Option<BTreeSet<String>>,
    /// The repository at the indexed commit, to look up who uses a name.
    pub sources: Option<Rc<dyn Sources>>,
    /// Changed files the index does not know that are tolerated before falling back.
    pub unmapped_threshold: usize,
    /// A file mapped by more than this share of Scenarios is shared code: a change falls back to full.
    pub shared_ratio: f64,
}

impl Default for Params {
    fn default() -> Self {
        Params {
            always: TagFilter::parse("@smoke").ok(),
            ignore: DEFAULT_IGNORE
                .iter()
                .filter_map(|p| Pattern::new(p).ok())
                .collect(),
            full_on: Vec::new(),
            steps: Vec::new(),
            known_names: None,
            sources: None,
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

pub fn decide(
    candidates: &[Candidate],
    index: Option<&Index>,
    changes: &[Change],
    p: &Params,
) -> Decision {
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
    let mut code = None;
    let mut unmapped_files = Vec::new();

    for ch in changes {
        if let Some(p) = p.full_on.iter().find(|g| g.matches(&ch.path)) {
            return full(
                d,
                format!("{} changed (matches full-on {})", ch.path, p.as_str()),
            );
        }
        if p.ignore.iter().any(|g| g.matches(&ch.path)) {
            d.ignored.push(ch.path.clone());
            continue;
        }
        if ch.path.ends_with(".feature") {
            let ids = in_feature(candidates, ch);
            chosen.extend(ids.iter().cloned());
            d.by_change.insert(ch.path.clone(), ids);
            continue;
        }
        let steps = p.steps.iter().any(|g| g.matches(&ch.path));
        // What its own text shows to be harmless needs no index.
        let hunks: Option<Vec<&Hunk>> = ch.hunks.as_ref().map(|h| {
            h.iter()
                .filter(|h| !harmless(h, &ch.path, steps, p))
                .collect()
        });
        if ch.hunks.as_ref().is_some_and(|h| !h.is_empty())
            && hunks.as_ref().is_some_and(Vec::is_empty)
        {
            d.by_change.insert(ch.path.clone(), Vec::new());
            continue;
        }
        needs_index = true;
        let Some(index) = index else { continue };
        let code = code.get_or_insert_with(|| Code::of(index, p, changes));
        let hit = code.hit(ch, hunks.as_deref());
        let users = code.users(&ch.path);
        if users.all.is_empty() && !users.starts && matches!(hit, Hit::File(_)) {
            if steps {
                return full(
                    d,
                    format!(
                        "{} changed, and the index does not know which Scenarios use its Steps",
                        ch.path
                    ),
                );
            }
            // What brings a new file into use is a change, too, and that one is looked up.
            if ch.new.is_some() && used_by_change(ch, changes, p) {
                d.by_change.insert(ch.path.clone(), Vec::new());
            } else {
                unmapped_files.push(ch.path.clone());
            }
            continue;
        }
        let total = index.scenarios.len();
        let place =
            |at: Option<u32>| at.map_or(ch.path.clone(), |line| format!("{}:{line}", ch.path));
        let hits: Vec<&IndexEntry> = match hit {
            Hit::Start => {
                return full(
                    d,
                    format!(
                        "the change in {} is in code that the product runs when it starts",
                        ch.path
                    ),
                );
            }
            Hit::File(at) if steps => {
                return full(
                    d,
                    format!("{} changed outside its Step definitions", place(at)),
                );
            }
            Hit::File(at) => {
                let users = &users.all;
                if users.is_empty() {
                    return full(
                        d,
                        format!(
                            "the change in {} is in code that the product runs when it starts",
                            ch.path
                        ),
                    );
                }
                // Nobody knows more than that they have the file.
                if total >= SHARED_MIN_SCENARIOS
                    && (users.len() as f64 / total as f64) > p.shared_ratio
                {
                    return full(
                        d,
                        format!(
                            "nothing says who uses {}, and {} of {} Scenarios have the file",
                            place(at),
                            users.len(),
                            total
                        ),
                    );
                }
                users.iter().map(|i| &index.scenarios[*i]).collect()
            }
            Hit::Of(ids) => ids.into_iter().map(|i| &index.scenarios[i]).collect(),
        };
        let mut ids = Vec::new();
        for e in hits {
            ids.extend(
                candidates
                    .iter()
                    .filter(|c| same_feature(&c.feature, &e.feature) && c.name == e.name)
                    .map(|c| c.id.clone()),
            );
        }
        chosen.extend(ids.iter().cloned());
        d.by_change.insert(ch.path.clone(), ids);
    }

    if needs_index && index.is_none() {
        return full(d, "no index: cannot map the change to Scenarios".into());
    }
    if unmapped_files.len() > p.unmapped_threshold {
        let shown = unmapped_files
            .iter()
            .take(3)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        let n = unmapped_files.len();
        d.unmapped = unmapped_files;
        return full(
            d,
            format!(
                "{n} changed file(s) not in the index (threshold {}): {shown}",
                p.unmapped_threshold
            ),
        );
    }
    d.unmapped = unmapped_files;

    // Scenarios the index has never seen are new or renamed: they run.
    if let Some(index) = index {
        for c in candidates {
            if !index
                .scenarios
                .iter()
                .any(|e| same_feature(&e.feature, &c.feature) && e.name == c.name)
            {
                d.unindexed.push(c.id.clone());
                chosen.insert(c.id.clone());
            }
        }
    }

    d.selected = candidates
        .iter()
        .filter(|c| chosen.contains(&c.id))
        .map(|c| c.id.clone())
        .collect();
    d.reason = format!(
        "{} of {} Scenarios: {} always, {} from {} changed file(s), {} not in the index",
        d.selected.len(),
        candidates.len(),
        d.always.len(),
        d.by_change
            .values()
            .flatten()
            .collect::<BTreeSet<_>>()
            .len(),
        d.by_change.len(),
        d.unindexed.len(),
    );
    d
}

/// A Scenario's tags and comments stand at most this far above it.
const ABOVE: u32 = 4;

/// The Scenarios whose part of a `.feature` file changed.
fn in_feature(candidates: &[Candidate], ch: &Change) -> Vec<String> {
    let here: Vec<&Candidate> = candidates
        .iter()
        .filter(|c| same_feature(&c.feature, &ch.path))
        .collect();
    let all = || here.iter().map(|c| c.id.clone()).collect();
    let lines: Option<BTreeSet<u32>> = here.iter().map(|c| c.line).collect();
    let (Some(lines), Some(changed)) = (lines, ch.new_lines()) else {
        return all();
    };
    if lines
        .first()
        .is_none_or(|first| changed.iter().any(|(a, _)| a + ABOVE < *first))
    {
        return all();
    }
    here.iter()
        .filter(|c| {
            let start = c.line.unwrap_or(0);
            let end = lines
                .range(start + 1..)
                .next()
                .map_or(u32::MAX, |next| next - 1);
            changed.iter().any(|&(a, b)| a <= end && b + ABOVE >= start)
        })
        .map(|c| c.id.clone())
        .collect()
}

/// Whether the text of a hunk shows that no Scenario can see it.
fn harmless(h: &Hunk, path: &str, steps: bool, p: &Params) -> bool {
    if h.changes_nothing(path) || (steps && h.adds_steps_only()) {
        return true;
    }
    // New functions, and rules for classes that nothing had so far. What calls the one or has the
    // other is a change of its own.
    let Some(known) = &p.known_names else {
        return false;
    };
    if h.added_functions(path)
        .is_some_and(|names| names.iter().all(|n| !known.contains(n)))
    {
        return true;
    }
    is_css(path)
        && h.added_rules().is_some_and(|rules| {
            rules
                .iter()
                .all(|names| names.iter().any(|n| !known.contains(n)))
        })
}

/// Whether another change names this new file.
fn used_by_change(new: &Change, changes: &[Change], p: &Params) -> bool {
    let counts = |c: &&Change| c.path != new.path && !p.ignore.iter().any(|g| g.matches(&c.path));
    changes.iter().filter(counts).any(|c| {
        let hunks = c.hunks.iter().flatten().flat_map(|h| &h.added);
        hunks
            .chain(c.new.iter().flatten())
            .any(|line| mentions(line, &new.path))
    })
}

/// Who can see a change in a file.
#[derive(Debug, PartialEq)]
enum Hit {
    /// Everyone that has the file: nobody can say more about this line, or any.
    File(Option<u32>),
    /// Everyone, because the product runs it before the first Scenario.
    Start,
    /// These Scenarios of the index.
    Of(BTreeSet<usize>),
}

/// First and last line of functions, and who ran them.
type Functions = BTreeMap<(u32, u32), BTreeSet<usize>>;

/// Who uses one file.
#[derive(Default)]
struct Users {
    /// Each function that is known, and who ran it.
    functions: Functions,
    /// Those whose use of the file is not known line by line.
    whole: BTreeSet<usize>,
    /// Everyone that has the file.
    all: BTreeSet<usize>,
    /// Whether the product runs something of it before the first Scenario, and what.
    starts: bool,
    at_start: BTreeSet<(u32, u32)>,
}

/// Who runs which code, as the index has it. Scenarios are their places in the index.
struct Code<'a> {
    files: HashMap<String, Users>,
    p: &'a Params,
    nobody: Users,
    everyone: BTreeSet<usize>,
    symbols: Option<Symbols>,
}

impl<'a> Code<'a> {
    fn of(index: &Index, p: &'a Params, changes: &[Change]) -> Self {
        let mut files: HashMap<String, Users> = HashMap::new();
        for (path, parts) in &index.outline {
            files
                .entry(norm(path))
                .or_default()
                .functions
                .extend(parts.iter().map(|f| (*f, BTreeSet::new())));
        }
        for (id, e) in index.scenarios.iter().enumerate() {
            for (path, whole) in e
                .files
                .iter()
                .map(|f| (f, true))
                .chain(e.loaded.iter().map(|f| (f, false)))
            {
                let users = files.entry(norm(path)).or_default();
                users.all.insert(id);
                if whole {
                    users.whole.insert(id);
                }
            }
            for f in &e.functions {
                let users = files.entry(norm(&f.file)).or_default();
                users.all.insert(id);
                match lines_of(f) {
                    Some(at) => users.functions.entry(at).or_default().insert(id),
                    // It can be any of them.
                    None => users.whole.insert(id),
                };
            }
        }
        for path in index.startup.files.iter().chain(&index.startup.loaded) {
            files.entry(norm(path)).or_default().starts = true;
        }
        for f in &index.startup.functions {
            let users = files.entry(norm(&f.file)).or_default();
            users.starts = true;
            if let Some(at) = lines_of(f) {
                users.functions.entry(at).or_default();
                users.at_start.insert(at);
            }
        }
        // A name that only stands where no Scenario comes is used by nobody.
        let any = |list: &[Pattern], path: &str| list.iter().any(|g| g.matches(path));
        let counts = |path: &String| {
            files.contains_key(path) && !any(&p.ignore, path)
                || any(&p.steps, path)
                || changes.iter().any(|c| c.path == *path)
        };
        let symbols = p.sources.as_ref().map(|s| {
            let paths: Vec<String> = s.files().into_iter().filter(counts).collect();
            Symbols::of(&s.texts(&paths))
        });
        Code {
            p,
            nobody: Users::default(),
            everyone: (0..index.scenarios.len()).collect(),
            symbols,
            files,
        }
    }

    fn users(&self, path: &str) -> &Users {
        self.files.get(path).unwrap_or(&self.nobody)
    }

    /// Whether all of a line belongs to what starts and ends on it.
    fn exact(&self, path: &str) -> bool {
        is_css(path) || self.p.steps.iter().any(|g| g.matches(path))
    }

    /// Who runs one of these functions.
    fn runners(&self, path: &str, functions: &BTreeSet<(u32, u32)>) -> Hit {
        let users = self.users(path);
        if functions.iter().any(|f| users.at_start.contains(f)) {
            return Hit::Start;
        }
        let ran = functions
            .iter()
            .filter_map(|f| users.functions.get(f))
            .flatten();
        Hit::Of(ran.chain(&users.whole).copied().collect())
    }

    fn hit(&self, ch: &Change, hunks: Option<&[&Hunk]>) -> Hit {
        let Some(hunks) = hunks.filter(|h| !h.is_empty()) else {
            return Hit::File(None);
        };
        let (path, css) = (ch.path.as_str(), is_css(&ch.path));
        let known = &self.users(path).functions;
        // Whoever can see a line that stands in a known function.
        let runs = |path: &str, line: u32| {
            if line == 0 {
                return Some(self.users(path).all.clone());
            }
            let functions = owners(&self.users(path).functions, line, self.exact(path))?;
            Some(match self.runners(path, &functions.into_iter().collect()) {
                Hit::Of(ids) => ids,
                _ => self.everyone.clone(),
            })
        };
        let mut functions = BTreeSet::new();
        let mut out = BTreeSet::new();
        for h in hunks {
            if css && !h.same_selectors() {
                let Some(found) = self.symbols.as_ref().and_then(|s| {
                    let text = s.text(path)?;
                    let mut rules = Vec::new();
                    for (i, at) in h.at.iter().enumerate() {
                        let (from, to) = match *at {
                            Touch::Lines(a, b) => (a, b),
                            Touch::After(line) => (line + 1, line),
                            Touch::Anywhere => return None,
                        };
                        if to >= from {
                            rules.extend(selectors_at(text, from, to)?);
                        }
                        if i == 0 {
                            rules.extend(selectors_of(text, from, to, &h.added)?);
                        }
                    }
                    s.of_selectors(&rules, &runs)
                }) else {
                    return Hit::File(h.at.first().and_then(|at| match *at {
                        Touch::Lines(line, _) | Touch::After(line) => Some(line),
                        Touch::Anywhere => None,
                    }));
                };
                out.extend(found);
                continue;
            }
            for (i, at) in h.at.iter().enumerate() {
                let (from, to) = match *at {
                    Touch::Anywhere => return Hit::File(None),
                    Touch::After(line) => {
                        if let Some(f) = innermost(known, |(s, e)| s <= line && line < e) {
                            functions.insert(f);
                            continue;
                        }
                        (line + 1, line)
                    }
                    Touch::Lines(a, b) => (a, b),
                };
                let mut outside = to < from;
                for line in from..=to {
                    match owners(known, line, self.exact(path)) {
                        Some(f) => functions.extend(f),
                        None => {
                            outside = true;
                            let Some(ids) = self
                                .symbols
                                .as_ref()
                                .and_then(|s| s.of_line(path, line, &runs))
                            else {
                                return Hit::File(Some(line));
                            };
                            out.extend(ids);
                        }
                    }
                }
                if outside && i == 0 {
                    let Some(ids) = self
                        .symbols
                        .as_ref()
                        .and_then(|s| s.of_added(path, from - 1, &h.added, &runs))
                    else {
                        return Hit::File(Some(from));
                    };
                    out.extend(ids);
                }
            }
        }
        if functions.is_empty() {
            return Hit::Of(out);
        }
        match self.runners(path, &functions) {
            Hit::Of(ids) => out.extend(ids),
            other => return other,
        }
        Hit::Of(out)
    }
}

fn lines_of(f: &IndexFunction) -> Option<(u32, u32)> {
    Some((f.start_line?, f.end_line?))
}

fn innermost(known: &Functions, holds: impl Fn((u32, u32)) -> bool) -> Option<(u32, u32)> {
    known
        .keys()
        .copied()
        .filter(|f| holds(*f))
        .min_by_key(|(s, e)| (e - s, *s))
}

/// The functions that a line belongs to, or `None` for a line outside all of them. The line where
/// a function starts or ends can have code of the one around it, too.
fn owners(known: &Functions, line: u32, exact: bool) -> Option<Vec<(u32, u32)>> {
    let mut around: Vec<(u32, u32)> = known
        .keys()
        .copied()
        .filter(|(s, e)| *s <= line && line <= *e)
        .collect();
    around.sort_by_key(|(s, e)| (e - s, *s));
    let first = *around.first()?;
    if exact {
        return Some(vec![first]);
    }
    let inside = around.iter().position(|(s, e)| *s < line && line < *e);
    match inside {
        Some(at) => around.truncate(at + 1),
        // `const a = b.map((c) => d);` outside all functions: most of the line is not in the arrow.
        None if first.0 == first.1 => return None,
        None => {}
    }
    Some(around)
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
pub fn apply_agent(
    d: &mut Decision,
    candidates: &[Candidate],
    answer: &AgentAnswer,
) -> (usize, usize) {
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
    d.selected = candidates
        .iter()
        .filter(|c| set.contains(&c.id))
        .map(|c| c.id.clone())
        .collect();
    (added, removed)
}

/// Parses an agent command's stdout: JSON `{"add":[..],"remove":[..]}`.
pub fn parse_agent_answer(stdout: &str) -> Result<AgentAnswer> {
    serde_json::from_str(stdout.trim())
        .context("the agent command must print JSON {\"add\":[ids],\"remove\":[ids]}")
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
            title: name.into(),
            line: Some(line as u32),
        }
    }
    fn entry(feature: &str, name: &str, files: &[&str]) -> IndexEntry {
        IndexEntry {
            feature: feature.into(),
            name: name.into(),
            files: files.iter().map(|s| s.to_string()).collect(),
            ..IndexEntry::default()
        }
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
            outline: BTreeMap::new(),
            startup: IndexEntry::default(),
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
        let d = decide(
            &suite(),
            Some(&index()),
            &[Change::file("src/billing.ts")],
            &Params::default(),
        );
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
        let d = decide(
            &suite(),
            None,
            &[Change::file("src/billing.ts")],
            &Params::default(),
        );
        assert_eq!(d.mode, Mode::Full);
        assert_eq!(d.selected.len(), 5);
        assert!(d.reason.contains("no index"));
        let d = decide(
            &suite(),
            None,
            &[Change::file("README.md")],
            &Params::default(),
        );
        assert_eq!(d.mode, Mode::Selected);
        assert_eq!(ids(&d), ["f/a.feature:3"]);
    }

    #[test]
    fn unmapped_file_falls_back_beyond_threshold() {
        let ch = [Change::file("src/billing.ts"), Change::file("src/new.ts")];
        let d = decide(&suite(), Some(&index()), &ch, &Params::default());
        assert_eq!(d.mode, Mode::Full);
        assert_eq!(d.unmapped, ["src/new.ts"]);
        let p = Params {
            unmapped_threshold: 1,
            ..Params::default()
        };
        let d = decide(&suite(), Some(&index()), &ch, &p);
        assert_eq!(d.mode, Mode::Selected);
        assert_eq!(ids(&d), ["f/a.feature:3", "f/b.feature:3"]);
    }

    #[test]
    fn shared_file_falls_back() {
        // src/app.ts is in 2 of 5 (<= 0.5): fine. Raise it to 3 of 5.
        let d = decide(
            &suite(),
            Some(&index()),
            &[Change::file("src/app.ts")],
            &Params::default(),
        );
        assert_eq!(d.mode, Mode::Selected);
        let mut idx = index();
        idx.scenarios[2].files.push("src/app.ts".into());
        let d = decide(
            &suite(),
            Some(&idx),
            &[Change::file("src/app.ts")],
            &Params::default(),
        );
        assert_eq!(d.mode, Mode::Full);
        assert!(d.reason.contains("Scenarios have the file"));
        let p = Params {
            shared_ratio: 1.0,
            ..Params::default()
        };
        assert_eq!(
            decide(&suite(), Some(&idx), &[Change::file("src/app.ts")], &p).mode,
            Mode::Selected
        );
    }

    #[test]
    fn full_on_pattern_and_ignore() {
        let p = Params {
            full_on: vec![Pattern::new("steps/**").unwrap()],
            ..Params::default()
        };
        let d = decide(
            &suite(),
            Some(&index()),
            &[Change::file("steps/login.ts")],
            &p,
        );
        assert_eq!(d.mode, Mode::Full);
        let d = decide(
            &suite(),
            Some(&index()),
            &[Change::file("docs/x.txt"), Change::file("a/b/README.md")],
            &Params::default(),
        );
        assert_eq!(d.ignored.len(), 2);
        assert_eq!(ids(&d), ["f/a.feature:3"]);
    }

    #[test]
    fn changed_feature_selects_its_scenarios_and_new_scenarios_run() {
        let d = decide(
            &suite(),
            Some(&index()),
            &[Change::file("f/c.feature")],
            &Params::default(),
        );
        assert_eq!(ids(&d), ["f/a.feature:3", "f/c.feature:3", "f/c.feature:9"]);
        let mut s = suite();
        s.push(cand("f/d.feature", "brand new", 3, &[]));
        let d = decide(&s, Some(&index()), &[], &Params::default());
        assert_eq!(ids(&d), ["f/a.feature:3", "f/d.feature:3"]);
        assert_eq!(d.unindexed, ["f/d.feature:3"]);
    }

    /// A change of one file, from its hunks: `-10,2 +10` and the lines with their signs.
    fn diff(path: &str, hunks: &[(&str, &str)]) -> Change {
        let body: String = hunks
            .iter()
            .map(|(at, lines)| format!("@@ {at} @@\n{lines}\n"))
            .collect();
        parse_diff(&format!("diff --git a/{path} b/{path}\n{body}")).remove(0)
    }

    /// Lines `a` to `b` of `path` are changed.
    fn at(path: &str, a: u32, b: u32) -> Change {
        let n = b - a + 1;
        diff(
            path,
            &[(
                &format!("-{a},{n} +{a},{n}"),
                &["-old();", "+new();"]
                    .map(|l| vec![l; n as usize].join("\n"))
                    .join("\n"),
            )],
        )
    }

    /// "billing" runs lines 1 to 10 of `src/util.ts` with 3 to 5 inside, "search" 20 to 30, and
    /// nobody 40 to 50. All three load the file.
    fn functions(path: &str) -> Index {
        let mut idx = index();
        let f = |s, e| IndexFunction {
            file: path.into(),
            name: "f".into(),
            start_line: Some(s),
            end_line: Some(e),
        };
        idx.scenarios[2].functions = vec![f(1, 10), f(3, 5)];
        idx.scenarios[3].functions = vec![f(1, 10), f(20, 30)];
        for e in &mut idx.scenarios[1..4] {
            e.loaded.push(path.into());
        }
        idx.outline.insert(
            path.into(),
            BTreeSet::from([(1, 10), (3, 5), (20, 30), (40, 50), (60, 60)]),
        );
        idx
    }

    const SMOKE: &str = "f/a.feature:3";
    const SIGNUP: &str = "f/a.feature:9";
    const BILLING: &str = "f/b.feature:3";
    const SEARCH: &str = "f/c.feature:3";

    fn chosen(index: &Index, change: Change) -> Vec<String> {
        let p = Params {
            shared_ratio: 1.0,
            ..Params::default()
        };
        let d = decide(&suite(), Some(index), &[change], &p);
        assert_eq!(d.mode, Mode::Selected, "{}", d.reason);
        d.selected.into_iter().filter(|id| id != SMOKE).collect()
    }

    #[test]
    fn a_change_inside_a_function_selects_who_ran_it() {
        let (u, idx) = ("src/util.ts", functions("src/util.ts"));
        assert_eq!(chosen(&idx, at(u, 25, 26)), [SEARCH]);
        assert_eq!(chosen(&idx, at(u, 7, 7)), [BILLING, SEARCH]);
        assert_eq!(
            chosen(&idx, at(u, 4, 4)),
            [BILLING],
            "the function inside counts, not the one around it"
        );
        assert_eq!(
            chosen(&idx, at(u, 3, 3)),
            [BILLING, SEARCH],
            "where it starts there can be code of both"
        );
        assert_eq!(
            chosen(&idx, at(u, 45, 45)),
            [] as [&str; 0],
            "nobody ran it"
        );
        assert_eq!(
            chosen(&idx, diff(u, &[("-24,0 +25", "+go();")])),
            [SEARCH],
            "a line put in"
        );
    }

    #[test]
    fn a_change_outside_functions_selects_who_loaded_the_file() {
        let (u, idx) = ("src/util.ts", functions("src/util.ts"));
        let all = [SIGNUP, BILLING, SEARCH];
        assert_eq!(chosen(&idx, at(u, 15, 15)), all);
        assert_eq!(chosen(&idx, at(u, 9, 12)), all, "partly outside");
        assert_eq!(
            chosen(&idx, at(u, 60, 60)),
            all,
            "a function that is only a part of its line"
        );
        assert_eq!(
            chosen(&idx, diff(u, &[("-10,0 +11", "+go();")])),
            all,
            "a line put in between two"
        );
        assert_eq!(chosen(&idx, Change::file(u)), all, "only the file is known");
        let mut moved = at(u, 25, 25);
        moved.anywhere();
        assert_eq!(chosen(&idx, moved), all);
    }

    #[test]
    fn a_function_without_an_end_counts_as_its_file() {
        let mut idx = functions("src/util.ts");
        idx.scenarios[1].functions.push(IndexFunction {
            file: "src/util.ts".into(),
            name: "g".into(),
            start_line: Some(70),
            end_line: None,
        });
        assert_eq!(chosen(&idx, at("src/util.ts", 25, 25)), [SIGNUP, SEARCH]);
    }

    #[test]
    fn shared_code_is_about_the_lines() {
        let mut idx = functions("src/util.ts");
        idx.scenarios[4].loaded.push("src/util.ts".into());
        let mode = |ch: Change| decide(&suite(), Some(&idx), &[ch], &Params::default()).mode;
        assert_eq!(
            mode(at("src/util.ts", 25, 25)),
            Mode::Selected,
            "4 of 5 load the file, 1 runs these lines"
        );
        assert_eq!(mode(at("src/util.ts", 15, 15)), Mode::Full);
    }

    #[test]
    fn a_changed_feature_selects_the_scenarios_whose_lines_changed() {
        let file = [
            cand("f/x.feature", "one", 10, &[]),
            cand("f/x.feature", "two", 20, &[]),
            cand("f/x.feature", "three", 30, &[]),
        ];
        let run = |hunk: &str| in_feature(&file, &diff("f/x.feature", &[(hunk, "")]));
        assert_eq!(run("-12 +12"), ["f/x.feature:10"]);
        assert_eq!(
            run("-19 +19"),
            ["f/x.feature:10", "f/x.feature:20"],
            "it may be a tag of the next"
        );
        assert_eq!(run("-25,0 +26,9"), ["f/x.feature:20", "f/x.feature:30"]);
        assert_eq!(run("-3 +3").len(), 3, "the Background");
        let mut rule = file.clone();
        rule[0].line = None;
        assert_eq!(
            in_feature(&rule, &diff("f/x.feature", &[("-12 +12", "")])).len(),
            3
        );
    }

    #[test]
    fn style_rules_select_who_used_them() {
        let (u, idx) = ("a.css", functions("a.css"));
        let all = [SIGNUP, BILLING, SEARCH];
        assert_eq!(
            chosen(
                &idx,
                diff(u, &[("-22 +22", "-  color: red;\n+  color: blue;")])
            ),
            [SEARCH]
        );
        assert_eq!(
            chosen(
                &idx,
                diff(
                    u,
                    &[("-60 +60", "-.a { color: red; }\n+.a { color: blue; }")]
                )
            ),
            [] as [&str; 0]
        );
        assert_eq!(
            chosen(&idx, diff(u, &[("-20 +20", "-.a {\n+.b {")])),
            all,
            "it fits other elements now"
        );
        let new = || diff(u, &[("-50,0 +51", "+.fresh > p { margin: 0; }")]);
        assert_eq!(chosen(&idx, new()), all, "nobody looked for the name");
        let with = |known: &[&str]| {
            let p = Params {
                shared_ratio: 1.0,
                known_names: Some(known.iter().map(|s| s.to_string()).collect()),
                ..Params::default()
            };
            decide(&suite(), Some(&idx), &[new()], &p).selected.len()
        };
        assert_eq!((with(&[]), with(&["fresh"])), (1, 4));
    }

    #[test]
    fn what_runs_when_the_product_starts_is_for_everyone() {
        let mut idx = functions("src/util.ts");
        let f = |file: &str, a, b| IndexFunction {
            file: file.into(),
            name: "f".into(),
            start_line: Some(a),
            end_line: Some(b),
        };
        idx.startup.functions = vec![f("src/main.ts", 5, 9), f("src/util.ts", 90, 99)];
        let mode = |file: &str, at: &str| {
            let p = Params {
                shared_ratio: 1.0,
                ..Params::default()
            };
            let d = decide(
                &suite(),
                Some(&idx),
                &[diff(file, &[(at, "-a();\n+b();")])],
                &p,
            );
            (d.mode, d.unmapped.len())
        };
        assert_eq!(mode("src/main.ts", "-7 +7"), (Mode::Full, 0));
        assert_eq!(mode("src/util.ts", "-95 +95"), (Mode::Full, 0));
        assert_eq!(mode("src/util.ts", "-25 +25"), (Mode::Selected, 0));
        assert_eq!(
            mode("src/util.ts", "-80 +80"),
            (Mode::Selected, 0),
            "outside functions: those that use the file"
        );
    }

    #[test]
    fn a_new_function_is_looked_up_where_it_is_called() {
        let (u, idx) = ("src/util.ts", functions("src/util.ts"));
        let change = || {
            diff(
                u,
                &[
                    ("-15,0 +16,3", "+function fresh() {\n+  go();\n+}"),
                    ("-25 +29", "-old();\n+fresh();"),
                ],
            )
        };
        let with = |known: &[&str]| {
            let p = Params {
                shared_ratio: 1.0,
                known_names: Some(known.iter().map(|s| s.to_string()).collect()),
                ..Params::default()
            };
            decide(&suite(), Some(&idx), &[change()], &p).selected
        };
        assert_eq!(with(&[]), [SMOKE, SEARCH]);
        assert_eq!(
            with(&["fresh"]).len(),
            4,
            "it may take the place of another"
        );
    }

    #[test]
    fn a_new_file_is_looked_up_where_it_is_used() {
        let new = || {
            parse_diff("diff --git a/src/new.ts b/src/new.ts\nnew file mode 100644\n@@ -0,0 +1 @@\n+export const a = 1;\n").remove(0)
        };
        let idx = functions("src/util.ts");
        let user = diff(
            "src/util.ts",
            &[
                ("-0,0 +1", "+import { a } from \"./new.ts\";"),
                ("-25 +26", "-b();\n+a();"),
            ],
        );
        let d = decide(&suite(), Some(&idx), &[new(), user], &Params::default());
        assert_eq!((d.mode, ids(&d)), (Mode::Selected, vec![SMOKE, SEARCH]));
        let d = decide(&suite(), Some(&idx), &[new()], &Params::default());
        assert_eq!(d.mode, Mode::Full, "nobody says where it is used");
    }

    #[test]
    fn step_definitions_select_who_uses_them() {
        let s = "steps/a.ts";
        let idx = functions(s);
        let p = Params {
            steps: vec![Pattern::new("steps/**").unwrap()],
            shared_ratio: 1.0,
            ..Params::default()
        };
        let run = |ch: Change| decide(&suite(), Some(&idx), &[ch], &p);
        assert_eq!(ids(&run(at(s, 25, 25))), [SMOKE, SEARCH]);
        assert_eq!(
            run(at(s, 15, 15)).mode,
            Mode::Full,
            "a hook, or something that Steps share"
        );
        assert_eq!(
            ids(&run(diff(
                s,
                &[("-30,0 +31,3", "+Given(\"b\", () => {\n+  go();\n+});")]
            ))),
            [SMOKE],
            "a new Step"
        );
        assert_eq!(
            run(at("steps/b.ts", 1, 1)).mode,
            Mode::Full,
            "the index does not know the file"
        );
    }

    #[test]
    fn agent_answer_cannot_drop_smoke() {
        let s = suite();
        let mut d = decide(
            &s,
            Some(&index()),
            &[Change::file("src/billing.ts")],
            &Params::default(),
        );
        let ans = parse_agent_answer(
            r#"{"add":["f/c.feature:9","nope"],"remove":["f/a.feature:3","f/b.feature:3"]}"#,
        )
        .unwrap();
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
        assert_eq!(i.scenarios[0].loaded, ["svc/src/app.rs"]);
        assert!(same_feature(&i.scenarios[0].feature, "features/a.feature"));
        assert!(!same_feature("xfeatures/a.feature", "features/a.feature"));
    }

    #[test]
    fn a_scenario_that_was_not_recorded_whole_is_not_in_the_index() {
        let map = r#"{"commit":"abc","outline":{"browser":{"a.ts":[[1,3]]}},"scenarios":[
          {"id":"a:1","name":"ok","status":"passed","steps":[{"coverage":{"browser":{"a.ts":{"granularity":"function","functions":[]}}}}]},
          {"id":"a:2","name":"failed","status":"failed","steps":[]},
          {"id":"a:3","name":"lost","status":"passed","incomplete":"why","steps":[]}]}"#;
        let i = Index::parse_with(map, &BTreeMap::new()).unwrap();
        assert_eq!(
            i.scenarios
                .iter()
                .map(|s| s.name.as_str())
                .collect::<Vec<_>>(),
            ["ok"]
        );
        assert_eq!(i.scenarios[0].loaded, ["a.ts"]);
        assert!(i.scenarios[0].files.is_empty());
        assert_eq!(i.outline["a.ts"], BTreeSet::from([(1, 3)]));
        assert_eq!(i.commit.as_deref(), Some("abc"));
    }

    #[test]
    fn index_parse_rejects_other_json() {
        assert!(Index::parse_with(r#"{"nodes":[]}"#, &BTreeMap::new()).is_none());
        assert!(
            Index::parse_with(
                r#"{"scenarios":[{"feature":"a","name":"b"}]}"#,
                &BTreeMap::new()
            )
            .is_some()
        );
    }
}
