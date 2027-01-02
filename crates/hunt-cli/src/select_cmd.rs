//! `hunt select`: choose the Scenarios a code change can affect (docs/ci.md).

use std::collections::{BTreeSet, HashMap};
use std::io::{BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;

use anyhow::{Context, Result, bail};
use hunt_core::config::Config;
use hunt_core::select::{self, Candidate, Change, Decision, Index, Mode, Params};
use hunt_core::suite;
use hunt_core::symbols::Sources;
use hunt_core::tags::TagFilter;

#[derive(clap::Args)]
pub struct Args {
    /// Changes between two commits, as `BASE...HEAD` (any `git diff` range). Line ranges
    /// narrow the selection when the index has function lines.
    #[arg(long, value_name = "BASE...HEAD", conflicts_with = "changed_files")]
    diff: Option<String>,
    /// A file with one changed path per line (relative to the repository root).
    #[arg(long, value_name = "FILE")]
    changed_files: Option<PathBuf>,
    /// The Step -> code index (index.json). Default: `.hunt/index.json` if present, else the
    /// newest run on --index-branch at the hosted service that has an index in its map.json.
    #[arg(long, value_name = "FILE")]
    index: Option<PathBuf>,
    /// Branch whose newest indexed run supplies the index from the hosted service.
    #[arg(long, env = "PILE_DEFAULT_BRANCH", default_value = "main")]
    index_branch: String,
    /// Scenarios that always run, as a tag expression.
    #[arg(long, default_value = "@smoke")]
    always: String,
    /// Changed files to ignore (glob, repeatable), added to the defaults (*.md, docs/**, ...).
    #[arg(long, value_name = "GLOB")]
    ignore: Vec<String>,
    /// Changed files that force a full run (glob, repeatable), added to Step definitions and hunt.toml.
    #[arg(long, value_name = "GLOB")]
    full_on: Vec<String>,
    /// How many changed files the index may not know before the run falls back to full.
    #[arg(long, default_value_t = 0)]
    unmapped_threshold: usize,
    /// A file mapped by more than this share of Scenarios is shared code: changing it runs everything. 1 disables.
    #[arg(long, default_value_t = 0.5)]
    shared_ratio: f64,
    /// Path prefix for a service's coverage files when its root is not the repository root,
    /// as `SERVICE=PREFIX/` (repeatable). Only for an index read from a Mapping Run's map.json.
    #[arg(long, value_name = "SERVICE=PREFIX")]
    service_prefix: Vec<String>,
    /// What earlier runs of this suite said, as JSON: `[{"commit", "tests": [{"name", "status"}]}]`,
    /// newest first, with `Feature › Scenario` as the name. A Scenario that passed stays out of the
    /// selection when nothing it uses changed since. Without the file nothing is known.
    #[arg(long, value_name = "FILE", env = "CRANK_EARLIER")]
    earlier: Option<PathBuf>,
    /// Select every Scenario (what a nightly run does), whatever the diff says.
    #[arg(long)]
    full: bool,
    /// A command that may adjust the selection: it gets JSON on stdin and prints
    /// `{"add":[ids],"remove":[ids]}`. `always` Scenarios cannot be removed. Failure keeps the selection.
    #[arg(long, value_name = "CMD")]
    agent_cmd: Option<String>,
    /// Repository root the changed paths are relative to (default: git's top level).
    #[arg(long, value_name = "DIR")]
    repo_root: Option<PathBuf>,
    /// Where to write the Scenario ids, one per line, for `hunt run --scenarios-from`.
    #[arg(long, value_name = "FILE")]
    out: Option<PathBuf>,
    /// Print the decision as JSON on stdout.
    #[arg(long)]
    json: bool,
}

pub async fn run(config: Config, args: Args) -> Result<()> {
    let repo_root = match &args.repo_root {
        Some(r) => r.canonicalize().context("--repo-root")?,
        None => git(&config.root, &["rev-parse", "--show-toplevel"])
            .map(|s| PathBuf::from(s.trim()))
            .unwrap_or_else(|_| config.root.clone()),
    };
    let candidates = candidates(&config, &repo_root)?;

    let mut params = Params {
        always: Some(TagFilter::parse(&args.always)?),
        unmapped_threshold: args.unmapped_threshold,
        shared_ratio: args.shared_ratio,
        ..Params::default()
    };
    let glob = |p: &str| hunt_core::select::Pattern::new(p).with_context(|| format!("bad glob {p:?}"));
    for g in args.ignore.iter().chain(&config.select.ignore) {
        params.ignore.push(glob(g)?);
    }
    let rel = config.root.strip_prefix(&repo_root).unwrap_or(Path::new("")).to_string_lossy().replace('\\', "/");
    let prefix = if rel.is_empty() { String::new() } else { format!("{rel}/") };
    for s in &config.steps {
        params.steps.push(glob(&format!("{prefix}{s}"))?);
    }
    params.full_on.push(glob(&format!("{prefix}hunt.toml"))?);
    for g in args.full_on.iter().chain(&config.select.full_on) {
        params.full_on.push(glob(g)?);
    }

    let index = load_index(&config, &args).await;
    if let Some(commit) = index.as_ref().and_then(|i| i.commit.clone()).filter(|c| is_commit(c)) {
        params.sources = Some(Rc::new(Repository { root: repo_root.clone(), commit }));
    }
    let mut decision = if args.full {
        let mut d = select::decide(&candidates, None, &[], &params);
        d.mode = Mode::Full;
        d.reason = "everything was asked for".into();
        d.selected = candidates.iter().map(|c| c.id.clone()).collect();
        d
    } else {
        let changes = changes(&args, &repo_root, index.as_ref(), &mut params)?;
        let mut d = select::decide(&candidates, index.as_ref(), &changes, &params);
        if let Some(cmd) = &args.agent_cmd {
            run_agent(cmd, &candidates, index.as_ref(), &changes, &mut d);
        }
        d
    };
    let holds = match &args.earlier {
        Some(file) => still_holds(file, &candidates, index.as_ref(), &repo_root, &params),
        None => BTreeSet::new(),
    };
    let mut still: Vec<&Candidate> = Vec::new();
    decision.selected.retain(|id| match candidates.iter().find(|c| c.id == *id && holds.contains(id)) {
        Some(c) => {
            still.push(c);
            false
        }
        None => true,
    });
    let asked = decision.selected.len() + still.len();
    if !still.is_empty() {
        decision.reason.push_str(&format!("; {} of them passed before, and nothing they use changed since", still.len()));
    }
    if decision.selected.is_empty() {
        decision.reason.push_str(" (nothing to run)");
    }

    let out = args.out.clone().unwrap_or_else(|| config.root.join(".hunt/selection.txt"));
    if let Some(dir) = out.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    let mut text = decision.selected.join("\n");
    if !text.is_empty() {
        text.push('\n');
    }
    std::fs::write(&out, text)?;

    let mode = if decision.mode == Mode::Full { "full" } else { "selected" };
    eprintln!("hunt select: {mode}: {}", decision.reason);
    eprintln!("hunt select: wrote {} Scenario id(s) to {}", decision.selected.len(), out.display());
    if args.json {
        let mut said = serde_json::to_value(&decision)?;
        said["asked"] = asked.into();
        said["still"] = serde_json::json!(still.iter().map(|c| &c.title).collect::<Vec<_>>());
        println!("{}", serde_json::to_string_pretty(&said)?);
    }
    Ok(())
}

fn candidates(config: &Config, repo_root: &Path) -> Result<Vec<Candidate>> {
    let mut out = Vec::new();
    for path in suite::discover(&config.features_path())? {
        let feature = suite::load(&path)?;
        // Lines under a Rule can be for all Scenarios below it.
        let rules = std::fs::read_to_string(&path)?.lines().any(|l| l.trim_start().starts_with("Rule:"));
        let rel = path.strip_prefix(repo_root).unwrap_or(&path).to_string_lossy().replace('\\', "/");
        for s in feature.scenarios {
            let title = format!("{} › {}", s.feature, s.name);
            let line = (!rules).then_some(s.scenario_line as u32);
            out.push(Candidate { id: s.id, feature: rel.clone(), name: s.name, tags: s.tags, title, line });
        }
    }
    Ok(out)
}

/// What changed, with lines as the indexed commit has them.
fn changes(args: &Args, repo_root: &Path, index: Option<&Index>, params: &mut Params) -> Result<Vec<Change>> {
    if let Some(range) = &args.diff {
        let base = match range.split_once("...") {
            Some((a, b)) => git(repo_root, &["merge-base", or_head(a), or_head(b)]).map(|s| s.trim().to_string()),
            None => Ok(range.split("..").next().unwrap_or(range).to_string()),
        };
        let base = base.with_context(|| format!("{range} (is the base commit fetched? use a full clone or GIT_DEPTH)"))?;
        return between(repo_root, range, &base, index, params);
    }
    if let Some(file) = &args.changed_files {
        let text = std::fs::read_to_string(file).with_context(|| format!("cannot read {}", file.display()))?;
        return Ok(text.lines().filter(|l| !l.trim().is_empty()).map(Change::file).collect());
    }
    bail!("give --diff BASE...HEAD, --changed-files FILE or --full")
}

/// A commit from outside, which git must not take for an option or a range.
fn is_commit(commit: &str) -> bool {
    (7..=64).contains(&commit.len()) && commit.bytes().all(|b| b.is_ascii_hexdigit())
}

fn or_head(rev: &str) -> &str {
    if rev.is_empty() { "HEAD" } else { rev }
}

fn diff(repo_root: &Path, range: &[&str]) -> Result<Vec<Change>> {
    let mut args = vec!["-c", "core.quotePath=false", "diff", "--no-color", "--no-ext-diff", "-U0", "--no-renames", "--src-prefix=a/", "--dst-prefix=b/"];
    args.extend(range);
    args.push("--");
    Ok(select::parse_diff(&git(repo_root, &args)?))
}

fn between(repo_root: &Path, range: &str, base: &str, index: Option<&Index>, params: &mut Params) -> Result<Vec<Change>> {
    let mut changes = diff(repo_root, &[range]).with_context(|| format!("git diff {range}"))?;
    // The index has the lines of its own commit, and the diff those of its base.
    if let Some(commit) = index.and_then(|i| i.commit.as_deref()) {
        match is_commit(commit).then(|| diff(repo_root, &[commit, base])) {
            Some(Ok(since)) => {
                for c in &mut changes {
                    match since.iter().find(|s| s.path == c.path) {
                        Some(Change { hunks: Some(hunks), .. }) => c.seen_from(hunks),
                        Some(_) => c.anywhere(),
                        None => {}
                    }
                }
            }
            _ => {
                params.sources = None;
                eprintln!("hunt select: the indexed commit {commit} is not in this clone, so a changed file counts as a whole");
                changes.iter_mut().for_each(Change::anywhere);
            }
        }
    }
    // Names that the change brings: does anything have them already?
    let hunks = || changes.iter().flat_map(|c| c.hunks.iter().flatten().map(move |h| (c, h)));
    let rules = hunks().filter(|(c, _)| c.path.ends_with(".css")).filter_map(|(_, h)| h.added_rules()).flatten().flatten();
    let names: BTreeSet<String> = rules.chain(hunks().filter_map(|(c, h)| h.added_functions(&c.path)).flatten()).collect();
    let known = names.into_iter().filter(|name| {
        let found = Command::new("git").arg("-C").arg(repo_root).args(["grep", "-qwFI", "-e", name, base, "--"]).status();
        // 1: no. Anything else is no answer.
        found.map_or(true, |s| s.code() != Some(1))
    });
    params.known_names = Some(known.collect());
    Ok(changes)
}

#[derive(serde::Deserialize)]
struct Earlier {
    commit: String,
    tests: Vec<Test>,
}

#[derive(serde::Deserialize)]
struct Test {
    name: String,
    status: String,
}

/// Ids of the Scenarios whose newest result is a pass that no change since can have altered.
fn still_holds(file: &Path, candidates: &[Candidate], index: Option<&Index>, repo_root: &Path, params: &Params) -> BTreeSet<String> {
    let runs: Vec<Earlier> = match std::fs::read_to_string(file).map_err(anyhow::Error::from).and_then(|t| Ok(serde_json::from_str(&t)?)) {
        Ok(runs) => runs,
        Err(e) => {
            eprintln!("hunt select: cannot read {}, so nothing is known of earlier runs: {e}", file.display());
            return BTreeSet::new();
        }
    };
    let mut out = BTreeSet::new();
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    for run in &runs {
        // The newest result counts, whatever older ones say.
        let new: BTreeSet<&str> = run.tests.iter().map(|t| t.name.as_str()).filter(|n| !seen.contains(n)).collect();
        seen.extend(&new);
        // Examples rows share a name: all have to pass.
        let failed: BTreeSet<&str> = run.tests.iter().filter(|t| t.status != "pass").map(|t| t.name.as_str()).collect();
        let passed: Vec<&Candidate> = candidates.iter().filter(|c| new.contains(c.title.as_str()) && !failed.contains(c.title.as_str())).collect();
        if passed.is_empty() {
            continue;
        }
        let mut params = Params { always: None, ..params.clone() };
        let changes = is_commit(&run.commit).then(|| between(repo_root, &format!("{}..HEAD", run.commit), &run.commit, index, &mut params));
        let Some(Ok(changes)) = changes else {
            eprintln!("hunt select: {} is not in this clone, so its results do not count", run.commit);
            continue;
        };
        let affected: BTreeSet<String> = select::decide(candidates, index, &changes, &params).selected.into_iter().collect();
        out.extend(passed.iter().map(|c| c.id.clone()).filter(|id| !affected.contains(id)));
    }
    out
}

/// The repository at one commit.
struct Repository {
    root: PathBuf,
    commit: String,
}

impl Sources for Repository {
    fn files(&self) -> Vec<String> {
        let all = git(&self.root, &["ls-tree", "-rz", "--name-only", "--full-tree", &self.commit]).unwrap_or_default();
        all.split('\0').filter(|f| !f.is_empty()).map(String::from).collect()
    }

    fn texts(&self, paths: &[String]) -> HashMap<String, String> {
        match self.read(paths) {
            Ok(all) => all,
            Err(e) => {
                eprintln!("hunt select: cannot read the files of {}: {e:#}", self.commit);
                HashMap::new()
            }
        }
    }
}

impl Repository {
    fn read(&self, paths: &[String]) -> Result<HashMap<String, String>> {
        let mut git = Command::new("git").arg("-C").arg(&self.root).args(["cat-file", "--batch"]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
        // A line break would end the question.
        let paths: Vec<&String> = paths.iter().filter(|p| !p.contains('\n')).collect();
        let asked: String = paths.iter().map(|p| format!("{}:{p}\n", self.commit)).collect();
        let mut stdin = git.stdin.take().context("git takes no input")?;
        let asking = std::thread::spawn(move || stdin.write_all(asked.as_bytes()));
        let mut said = std::io::BufReader::new(git.stdout.take().context("git says nothing")?);
        let mut out = HashMap::new();
        for path in paths {
            let mut head = String::new();
            said.read_line(&mut head)?;
            // `<hash> blob <size>`, or `<name> missing`.
            let Some(size) = head.trim_end().rsplit_once(" blob ").map(|(_, size)| size.parse::<usize>()) else { continue };
            let mut text = vec![0; size? + 1];
            said.read_exact(&mut text)?;
            text.pop();
            if let Ok(text) = String::from_utf8(text) {
                out.insert(path.clone(), text);
            }
        }
        asking.join().ok().context("asking git")??;
        git.wait()?;
        Ok(out)
    }
}

fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output().context("cannot run git")?;
    if !out.status.success() {
        bail!("git {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The index from --index, `.hunt/index.json`, or the hosted service. A
/// missing or unreadable one is not an error: selection falls back to full.
async fn load_index(config: &Config, args: &Args) -> Option<Index> {
    let mut prefixes = config.select.service_prefix.clone();
    prefixes.extend(args.service_prefix.iter().filter_map(|p| p.split_once('=')).map(|(k, v)| (k.to_string(), v.to_string())));
    if let Some(path) = &args.index {
        return match std::fs::read_to_string(path).map(|t| Index::parse_with(&t, &prefixes)) {
            Ok(Some(i)) => {
                eprintln!("hunt select: index from {} ({} Scenarios)", path.display(), i.scenarios.len());
                Some(i)
            }
            Ok(None) => {
                eprintln!("hunt select: {} is not an index", path.display());
                None
            }
            Err(e) => {
                eprintln!("hunt select: cannot read {}: {e}", path.display());
                None
            }
        };
    }
    let local = config.root.join(".hunt/index.json");
    if let Ok(text) = std::fs::read_to_string(&local)
        && let Some(i) = Index::parse_with(&text, &prefixes) {
            eprintln!("hunt select: index from {} ({} Scenarios)", local.display(), i.scenarios.len());
            return Some(i);
        }
    let client = match hunt_remote::Client::from_config(config) {
        Ok(Some(c)) => c,
        Ok(None) => return None,
        Err(e) => {
            eprintln!("hunt select: {e}");
            return None;
        }
    };
    let branch = args.index_branch.clone();
    let prefixes = prefixes.clone();
    let found = tokio::task::spawn_blocking(move || -> Result<Option<(String, Index)>> {
        let Some(list) = client.get_text(&format!("runs?branch={branch}"))? else { return Ok(None) };
        let mut runs: Vec<serde_json::Value> = serde_json::from_str(&list)?;
        runs.sort_by_key(|r| std::cmp::Reverse(r["uploaded_at_ms"].as_u64().unwrap_or(0)));
        // An older service does not say which runs have a map.
        for r in runs.iter().filter(|r| r["has_map"] != false).take(20) {
            let Some(id) = r["id"].as_str() else { continue };
            if let Some(text) = client.get_text(&format!("runs/{id}/map.json"))?
                && let Some(i) = Index::parse_with(&text, &prefixes) {
                    return Ok(Some((id.to_string(), i)));
                }
        }
        Ok(None)
    })
    .await;
    match found {
        Ok(Ok(Some((id, i)))) => {
            eprintln!("hunt select: index from hosted run {id} ({} Scenarios)", i.scenarios.len());
            Some(i)
        }
        Ok(Ok(None)) => None,
        Ok(Err(e)) => {
            eprintln!("hunt select: cannot read the index from the hosted service: {e:#}");
            None
        }
        Err(e) => {
            eprintln!("hunt select: {e}");
            None
        }
    }
}

fn run_agent(cmd: &str, candidates: &[Candidate], index: Option<&Index>, changes: &[Change], d: &mut Decision) {
    let input = serde_json::json!({
        "mode": d.mode,
        "reason": d.reason,
        "selected": d.selected,
        "always": d.always,
        "unmapped": d.unmapped,
        "changes": changes.iter().map(|c| serde_json::json!({"path": c.path, "ranges": c.ranges()})).collect::<Vec<_>>(),
        "scenarios": candidates.iter().map(|c| {
            let files: Vec<&String> = index
                .and_then(|i| i.scenarios.iter().find(|e| e.feature == c.feature && e.name == c.name))
                .map(|e| e.files.iter().collect())
                .unwrap_or_default();
            serde_json::json!({"id": c.id, "feature": c.feature, "name": c.name, "tags": c.tags, "files": files})
        }).collect::<Vec<_>>(),
    });
    let result = (|| -> Result<_> {
        let mut child = Command::new("sh")
            .arg("-c")
            .arg(cmd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()?;
        let mut stdin = child.stdin.take().context("no stdin")?;
        let bytes = serde_json::to_vec(&input)?;
        let writer = std::thread::spawn(move || stdin.write_all(&bytes));
        let out = child.wait_with_output()?;
        let _ = writer.join();
        if !out.status.success() {
            bail!("exit {}", out.status);
        }
        select::parse_agent_answer(&String::from_utf8_lossy(&out.stdout))
    })();
    match result {
        Ok(answer) => {
            let (a, r) = select::apply_agent(d, candidates, &answer);
            eprintln!("hunt select: agent added {a}, removed {r}");
        }
        Err(e) => eprintln!("hunt select: agent command failed, keeping the selection: {e:#}"),
    }
}
