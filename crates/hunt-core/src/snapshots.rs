//! Snapshots (Jest-style) and the Screens a run reached.
//!
//! Text Snapshots live in `__snapshots__/<feature file>.snap` next to the
//! `.feature` file, in Jest's format. A Screen's screenshot is stored there as
//! `image sha256:<hex>`; the image itself goes to the media store (the hosted
//! service later, a local directory for now), so one commit pins the Baseline.
//!
//! A new Snapshot is written the first time it is seen. After that a mismatch
//! fails until the run is repeated with `-u`. With `--ci`, nothing is written
//! and a missing Snapshot fails too.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context, Result};
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::suite::ScenarioRun;

const HEADER: &str = "// Hunt Snapshot v1\n";
pub const IMAGE_PREFIX: &str = "image sha256:";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Update {
    /// Write new Snapshots, fail on a mismatch (the default).
    #[default]
    New,
    /// `-u`: write new Snapshots and replace mismatching ones.
    All,
    /// `--ci`: write nothing; a missing Snapshot fails.
    None,
    /// An Exploration: write nothing, and a missing Snapshot is "unrecorded",
    /// not a failure. A mismatch still fails, as it would in a run.
    Explore,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Matched,
    Written,
    Updated,
    Mismatch,
    /// An Exploration saw a Snapshot the Baseline does not have, and did not
    /// record it.
    Unrecorded,
    /// A screenshot differs from the Baseline, whose image is not in the
    /// media store, so it cannot be compared. Fails the Step: a run must not
    /// pass on a change nobody looked at.
    Unverified,
}

/// A Screen a Step declared it reached.
#[derive(Debug, Clone, Serialize)]
pub struct ScreenRecord {
    pub scenario_id: String,
    pub step: usize,
    pub screen: String,
    pub state: Option<String>,
    pub screenshot: Option<PathBuf>,
    pub outcome: Option<Outcome>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Summary {
    pub matched: usize,
    pub written: usize,
    pub updated: usize,
    pub failed: usize,
    pub unrecorded: usize,
    pub unverified: usize,
    pub obsolete: usize,
    pub removed: usize,
}

impl Summary {
    pub fn line(&self) -> Option<String> {
        let parts: Vec<String> = [
            (self.matched, "matched"),
            (self.written, "written"),
            (self.updated, "updated"),
            (self.failed, "failed"),
            (self.unrecorded, "unrecorded (not in the Baseline; an Exploration records nothing)"),
            (
                self.unverified,
                "unverified (Baseline image not in the media store)",
            ),
            (self.obsolete, "obsolete (run with -u to remove)"),
            (self.removed, "removed"),
        ]
        .iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, what)| format!("{n} {what}"))
        .collect();
        (!parts.is_empty()).then(|| format!("Snapshots: {}", parts.join(", ")))
    }
}

/// Where a Snapshot lives and what the Baseline holds for it.
#[derive(Debug, Clone)]
pub struct Slot {
    pub file: PathBuf,
    pub key: String,
    pub expected: Option<String>,
}

#[derive(Default)]
struct SnapFile {
    entries: BTreeMap<String, String>,
    touched: HashSet<String>,
    dirty: bool,
}

struct ScenarioState {
    file: PathBuf,
    name: String,
    step: usize,
    /// How often each key was used in this Scenario, for Jest-style suffixes.
    uses: HashMap<String, usize>,
}

#[derive(Default)]
struct State {
    files: HashMap<PathBuf, SnapFile>,
    scenarios: HashMap<String, ScenarioState>,
    /// Which Scenario owns each key, to catch two Scenarios with one name.
    owners: HashMap<(PathBuf, String), String>,
    screens: Vec<ScreenRecord>,
    /// Inline Snapshots seen in this run, by call site: value and outcome.
    inline: HashMap<InlineSite, (String, Outcome)>,
    summary: Summary,
}

/// Where a `toMatchInlineSnapshot` call is: file, line and column (1-based,
/// as a JavaScript stack trace reports them).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct InlineSite {
    pub file: PathBuf,
    pub line: usize,
    pub column: usize,
}

impl std::fmt::Display for InlineSite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}:{}", self.file.display(), self.line, self.column)
    }
}

pub struct Snapshots {
    pub update: Update,
    pub media: PathBuf,
    pub tolerance_percent: f64,
    state: Mutex<State>,
}

/// `<dir of feature>/__snapshots__/<feature file name>.snap`
pub fn snap_path(feature: &Path) -> PathBuf {
    let name = feature
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "features".into());
    feature
        .parent()
        .unwrap_or(Path::new("."))
        .join("__snapshots__")
        .join(format!("{name}.snap"))
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

impl Snapshots {
    pub fn new(update: Update, media: PathBuf, tolerance_percent: f64) -> Self {
        Self {
            update,
            media,
            tolerance_percent,
            state: Mutex::new(State::default()),
        }
    }

    pub fn scenario_started(&self, scenario: &ScenarioRun) {
        let feature = scenario
            .id
            .rsplit_once(':')
            .map(|(path, _)| path)
            .unwrap_or(&scenario.id);
        self.state.lock().unwrap().scenarios.insert(
            scenario.id.clone(),
            ScenarioState {
                file: snap_path(Path::new(feature)),
                name: scenario.name.clone(),
                step: 0,
                uses: HashMap::new(),
            },
        );
    }

    pub fn step_started(&self, scenario_id: &str, index: usize) {
        if let Some(s) = self.state.lock().unwrap().scenarios.get_mut(scenario_id) {
            s.step = index;
        }
    }

    pub fn scenario_ended(&self, scenario_id: &str) {
        self.state.lock().unwrap().scenarios.remove(scenario_id);
    }

    /// Reserves the Snapshot `name` (or the next unnamed one) for a Scenario
    /// and returns what the Baseline holds for it.
    pub fn slot(&self, scenario_id: &str, name: Option<&str>) -> Result<Slot, String> {
        let mut st = self.state.lock().unwrap();
        let st = &mut *st;
        let sc = st
            .scenarios
            .get_mut(scenario_id)
            .ok_or_else(|| format!("no running Scenario {scenario_id}"))?;
        let base = match name {
            Some(n) => format!("{} › {n}", sc.name),
            None => sc.name.clone(),
        };
        let n = sc.uses.entry(base.clone()).or_default();
        *n += 1;
        // Jest numbers unnamed Snapshots from 1; a repeated name gets " 2", " 3"...
        let key = match (name, *n) {
            (None, n) => format!("{base} {n}"),
            (Some(_), 1) => base,
            (Some(_), n) => format!("{base} {n}"),
        };
        let file = sc.file.clone();

        let owner = st
            .owners
            .entry((file.clone(), key.clone()))
            .or_insert_with(|| scenario_id.to_string());
        if owner != scenario_id {
            return Err(format!(
                "Snapshot {key:?} is also used by Scenario {owner}: give the Scenarios (or Outline rows) different names"
            ));
        }
        let snap = match st.files.entry(file.clone()) {
            std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::hash_map::Entry::Vacant(e) => {
                e.insert(load(&file).map_err(|e| format!("{e:#}"))?)
            }
        };
        snap.touched.insert(key.clone());
        let expected = snap.entries.get(&key).cloned();
        Ok(Slot {
            file,
            key,
            expected,
        })
    }

    /// Settles a Snapshot: `equal` says whether `actual` matches the Baseline.
    pub fn settle(&self, slot: &Slot, actual: &str, equal: bool) -> Outcome {
        let outcome = match (&slot.expected, equal, self.update) {
            (None, _, Update::None) => Outcome::Mismatch,
            (None, _, Update::Explore) => Outcome::Unrecorded,
            (None, _, _) => Outcome::Written,
            (Some(_), true, _) => Outcome::Matched,
            (Some(_), false, Update::All) => Outcome::Updated,
            (Some(_), false, _) => Outcome::Mismatch,
        };
        let mut st = self.state.lock().unwrap();
        if matches!(outcome, Outcome::Written | Outcome::Updated) {
            if let Some(f) = st.files.get_mut(&slot.file) {
                f.entries.insert(slot.key.clone(), actual.to_string());
                f.dirty = true;
            }
        }
        self.count(&mut st.summary, outcome);
        outcome
    }

    /// Settles an inline Snapshot. `expected` is the literal in the source
    /// (dedented), `None` when the call has no argument yet. One call site
    /// must get one value per run, since its source holds only one.
    pub fn inline(
        &self,
        site: InlineSite,
        actual: &str,
        expected: Option<&str>,
    ) -> Result<Outcome, String> {
        let mut st = self.state.lock().unwrap();
        if let Some((seen, outcome)) = st.inline.get(&site) {
            if seen != actual {
                return Err(format!(
                    "Inline Snapshot at {site} got two different values in this run; \
                     use toMatchSnapshot for a value that differs per Scenario"
                ));
            }
            let outcome = *outcome;
            self.count(&mut st.summary, outcome);
            return Ok(outcome);
        }
        let outcome = match (expected, self.update) {
            (Some(e), _) if e == actual => Outcome::Matched,
            (None, Update::None) => Outcome::Mismatch,
            (None, Update::Explore) => Outcome::Unrecorded,
            (None, _) => Outcome::Written,
            (Some(_), Update::All) => Outcome::Updated,
            (Some(_), _) => Outcome::Mismatch,
        };
        st.inline.insert(site, (actual.to_string(), outcome));
        self.count(&mut st.summary, outcome);
        Ok(outcome)
    }

    pub fn unverified(&self) -> Outcome {
        let mut st = self.state.lock().unwrap();
        self.count(&mut st.summary, Outcome::Unverified);
        Outcome::Unverified
    }

    fn count(&self, s: &mut Summary, outcome: Outcome) {
        match outcome {
            Outcome::Matched => s.matched += 1,
            Outcome::Written => s.written += 1,
            Outcome::Updated => s.updated += 1,
            Outcome::Mismatch => s.failed += 1,
            Outcome::Unrecorded => s.unrecorded += 1,
            Outcome::Unverified => s.unverified += 1,
        }
    }

    /// The Step that is running in a Scenario.
    pub fn current_step(&self, scenario_id: &str) -> usize {
        let st = self.state.lock().unwrap();
        st.scenarios.get(scenario_id).map(|s| s.step).unwrap_or(0)
    }

    pub fn record_screen(&self, record: ScreenRecord) {
        self.state.lock().unwrap().screens.push(record);
    }

    pub fn screens(&self) -> Vec<ScreenRecord> {
        self.state.lock().unwrap().screens.clone()
    }

    /// Copies an image into the media store under its hash.
    pub fn store_media(&self, hash: &str, image: &Path) -> Result<PathBuf> {
        std::fs::create_dir_all(&self.media)
            .with_context(|| format!("cannot create {}", self.media.display()))?;
        let dest = self.media_path(hash);
        if !dest.exists() {
            std::fs::copy(image, &dest).with_context(|| {
                format!("cannot copy {} to {}", image.display(), dest.display())
            })?;
        }
        Ok(dest)
    }

    pub fn media_path(&self, hash: &str) -> PathBuf {
        self.media.join(format!("{hash}.png"))
    }

    /// Writes changed `.snap` files. With `prune`, entries no Scenario used
    /// in this run are removed (only safe for a full, passing run); otherwise
    /// they are counted as obsolete when `count_obsolete` is set.
    pub fn finish(&self, prune: bool, count_obsolete: bool) -> Result<Summary> {
        let mut st = self.state.lock().unwrap();
        let st = &mut *st;
        for (path, file) in st.files.iter_mut() {
            let stale: Vec<String> = file
                .entries
                .keys()
                .filter(|k| !file.touched.contains(*k))
                .cloned()
                .collect();
            if prune && !stale.is_empty() {
                for k in &stale {
                    file.entries.remove(k);
                }
                st.summary.removed += stale.len();
                file.dirty = true;
            } else if count_obsolete {
                st.summary.obsolete += stale.len();
            }
            if file.dirty && !matches!(self.update, Update::None | Update::Explore) {
                save(path, &file.entries)?;
            }
        }
        let mut edits: BTreeMap<&Path, Vec<(usize, usize, &str)>> = BTreeMap::new();
        for (site, (value, outcome)) in &st.inline {
            if matches!(outcome, Outcome::Written | Outcome::Updated) {
                edits.entry(site.file.as_path()).or_default().push((
                    site.line,
                    site.column,
                    value.as_str(),
                ));
            }
        }
        for (path, edits) in edits {
            let source = std::fs::read_to_string(path)
                .with_context(|| format!("cannot read {}", path.display()))?;
            let out = write_inline(&source, &edits).with_context(|| {
                format!("cannot write inline Snapshots into {}", path.display())
            })?;
            std::fs::write(path, out)
                .with_context(|| format!("cannot write {}", path.display()))?;
        }
        Ok(st.summary.clone())
    }
}

const INLINE_CALL: &str = "toMatchInlineSnapshot";

/// Writes values into `toMatchInlineSnapshot(...)` calls. Each edit is the
/// line and column of the call's name, as a stack trace reports it.
pub fn write_inline(source: &str, edits: &[(usize, usize, &str)]) -> Result<String> {
    let line_starts: Vec<usize> = std::iter::once(0)
        .chain(source.match_indices('\n').map(|(i, _)| i + 1))
        .collect();
    let mut spans = Vec::new();
    for &(line, column, value) in edits {
        let start = *line_starts
            .get(line.wrapping_sub(1))
            .with_context(|| format!("line {line} is past the end"))?;
        let line_text = &source[start..];
        let line_text = &line_text[..line_text.find('\n').unwrap_or(line_text.len())];
        let at = start
            + line_text
                .char_indices()
                .nth(column.saturating_sub(1))
                .map(|(i, _)| i)
                .unwrap_or(line_text.len());
        let name = source[at..]
            .find(INLINE_CALL)
            .or_else(|| source[start..].find(INLINE_CALL).map(|i| i + start - at))
            .map(|i| at + i)
            .with_context(|| format!("no {INLINE_CALL} call at {line}:{column}"))?;
        let mut pos = name + INLINE_CALL.len();
        pos += source[pos..].len() - source[pos..].trim_start().len();
        if !source[pos..].starts_with('(') {
            anyhow::bail!("{INLINE_CALL} at {line}:{column} is not called");
        }
        pos += 1;
        pos += source[pos..].len() - source[pos..].trim_start().len();
        let end = if source[pos..].starts_with('`') {
            let (_, rest) = read_backtick(&source[pos + 1..])
                .with_context(|| format!("unterminated template literal at {line}:{column}"))?;
            source.len() - rest.len()
        } else if source[pos..].starts_with(')') {
            pos
        } else {
            anyhow::bail!("{INLINE_CALL} at {line}:{column} must take a template literal");
        };
        let call_line = source[..name].rfind('\n').map(|i| i + 1).unwrap_or(0);
        let indent: String = source[call_line..]
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .collect();
        spans.push((pos, end, inline_literal(value, &indent)));
    }
    spans.sort_by(|a, b| b.0.cmp(&a.0));
    let mut out = source.to_string();
    for (start, end, text) in spans {
        out.replace_range(start..end, &text);
    }
    Ok(out)
}

/// A one-line value stays on one line; others go below the call, indented.
fn inline_literal(value: &str, indent: &str) -> String {
    if !value.contains('\n') {
        return format!("`{}`", escape(value));
    }
    let body: Vec<String> = escape(value)
        .lines()
        .map(|l| {
            if l.is_empty() {
                String::new()
            } else {
                format!("{indent}  {l}")
            }
        })
        .collect();
    format!("`\n{}\n{indent}`", body.join("\n"))
}

fn load(path: &Path) -> Result<SnapFile> {
    let entries = match std::fs::read_to_string(path) {
        Ok(text) => {
            parse(&text).with_context(|| format!("invalid Snapshot file {}", path.display()))?
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
        Err(e) => return Err(e).with_context(|| format!("cannot read {}", path.display())),
    };
    Ok(SnapFile {
        entries,
        ..Default::default()
    })
}

fn save(path: &Path, entries: &BTreeMap<String, String>) -> Result<()> {
    if entries.is_empty() {
        if path.exists() {
            std::fs::remove_file(path)
                .with_context(|| format!("cannot remove {}", path.display()))?;
        }
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    }
    std::fs::write(path, render(entries))
        .with_context(|| format!("cannot write {}", path.display()))
}

/// Jest's backtick-string escaping: `\`, `` ` `` and `${`.
fn escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('`', "\\`")
        .replace("${", "\\${")
}

pub fn render(entries: &BTreeMap<String, String>) -> String {
    let mut out = String::from(HEADER);
    for (key, value) in entries {
        out.push_str(&format!(
            "\nexports[`{}`] = `\n{}\n`;\n",
            escape(key),
            escape(value)
        ));
    }
    out
}

pub fn parse(text: &str) -> Result<BTreeMap<String, String>> {
    let mut entries = BTreeMap::new();
    let mut rest = text;
    while let Some(start) = rest.find("exports[`") {
        rest = &rest[start + "exports[`".len()..];
        let (key, after) = read_backtick(rest).context("unterminated key")?;
        rest = after
            .strip_prefix("] = `")
            .context("expected ] = ` after a key")?;
        let (value, after) = read_backtick(rest).context("unterminated value")?;
        rest = after.strip_prefix(';').unwrap_or(after);
        let value = value
            .strip_prefix('\n')
            .and_then(|v| v.strip_suffix('\n'))
            .unwrap_or(&value)
            .to_string();
        entries.insert(key, value);
    }
    Ok(entries)
}

/// Reads an escaped string up to the closing backtick; returns it unescaped
/// and the text after the backtick.
fn read_backtick(s: &str) -> Option<(String, &str)> {
    let mut out = String::new();
    let mut chars = s.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '\\' => {
                let (_, next) = chars.next()?;
                out.push(next);
            }
            '`' => return Some((out, &s[i + 1..])),
            c => out.push(c),
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scenario(id: &str, name: &str) -> ScenarioRun {
        ScenarioRun {
            id: id.into(),
            feature: "F".into(),
            name: name.into(),
            tags: vec![],
            line: 1,
            scenario_line: 1,
            steps: vec![],
        }
    }

    #[test]
    fn round_trips_jest_format() {
        let mut e = BTreeMap::new();
        e.insert("a › b 1".to_string(), "line `one`\n${x} \\ two".to_string());
        e.insert("c".to_string(), "".to_string());
        assert_eq!(parse(&render(&e)).unwrap(), e);
    }

    #[test]
    fn writes_then_matches_then_fails_then_updates() {
        let dir = std::env::temp_dir().join(format!("hunt-snap-{}", crate::trace::random_hex(4)));
        let feature = dir.join("a.feature");
        let id = format!("{}:3", feature.display());
        let run = |update: Update, value: &str| {
            let s = Snapshots::new(update, dir.join("media"), 0.0);
            s.scenario_started(&scenario(&id, "Sign up"));
            let slot = s.slot(&id, Some("account")).unwrap();
            let equal = slot.expected.as_deref() == Some(value);
            let o = s.settle(&slot, value, equal);
            s.finish(false, false).unwrap();
            o
        };
        assert_eq!(run(Update::New, "v1"), Outcome::Written);
        assert_eq!(run(Update::New, "v1"), Outcome::Matched);
        assert_eq!(run(Update::New, "v2"), Outcome::Mismatch);
        assert_eq!(run(Update::None, "v2"), Outcome::Mismatch);
        assert_eq!(run(Update::All, "v2"), Outcome::Updated);
        assert_eq!(run(Update::None, "v2"), Outcome::Matched);
        let text = std::fs::read_to_string(dir.join("__snapshots__/a.feature.snap")).unwrap();
        assert!(
            text.contains("exports[`Sign up › account`] = `\nv2\n`;"),
            "{text}"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn writes_inline_snapshots_into_the_source() {
        let src = "Then(\"x\", (ctx) =>\n  ctx.expect(a).toMatchInlineSnapshot());\n\
                   ctx.expect(b)\n    .toMatchInlineSnapshot(`old`);\n";
        let out = write_inline(src, &[(2, 17, "one"), (4, 6, "{\n  \"a\": `1`,\n}")]).unwrap();
        assert_eq!(
            out,
            "Then(\"x\", (ctx) =>\n  ctx.expect(a).toMatchInlineSnapshot(`one`));\n\
             ctx.expect(b)\n    .toMatchInlineSnapshot(`\n      {\n        \"a\": \\`1\\`,\n      }\n    `);\n"
        );
    }

    #[test]
    fn one_inline_site_takes_one_value_per_run() {
        let s = Snapshots::new(Update::New, "/nonexistent/media".into(), 0.0);
        let site = InlineSite {
            file: "/x.ts".into(),
            line: 1,
            column: 1,
        };
        assert_eq!(s.inline(site.clone(), "a", None), Ok(Outcome::Written));
        assert_eq!(s.inline(site.clone(), "a", None), Ok(Outcome::Written));
        assert!(s.inline(site.clone(), "b", None).is_err());
        let s = Snapshots::new(Update::New, "/nonexistent/media".into(), 0.0);
        assert_eq!(s.inline(site.clone(), "a", Some("a")), Ok(Outcome::Matched));
        assert_eq!(
            s.inline(site, "b", Some("a"))
                .unwrap_err()
                .contains("two different"),
            true
        );
    }

    #[test]
    fn numbers_unnamed_and_repeated_snapshots_and_catches_clashes() {
        let s = Snapshots::new(Update::None, "/nonexistent/media".into(), 0.0);
        s.scenario_started(&scenario("/nonexistent/x.feature:1", "S"));
        s.scenario_started(&scenario("/nonexistent/x.feature:9", "S"));
        let k = |name| s.slot("/nonexistent/x.feature:1", name).unwrap().key;
        assert_eq!(k(None), "S 1");
        assert_eq!(k(None), "S 2");
        assert_eq!(k(Some("n")), "S › n");
        assert_eq!(k(Some("n")), "S › n 2");
        assert!(s.slot("/nonexistent/x.feature:9", None).is_err());
    }
}
