//! `hunt select`: choose the Scenarios a code change can affect (docs/ci.md).

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use hunt_core::config::Config;
use hunt_core::select::{self, Candidate, Change, Decision, Index, Mode, Params};
use hunt_core::suite;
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
    for g in &args.ignore {
        params.ignore.push(glob(g)?);
    }
    let rel = config.root.strip_prefix(&repo_root).unwrap_or(Path::new("")).to_string_lossy().replace('\\', "/");
    let prefix = if rel.is_empty() { String::new() } else { format!("{rel}/") };
    for s in &config.steps {
        params.full_on.push(glob(&format!("{prefix}{s}"))?);
    }
    params.full_on.push(glob(&format!("{prefix}hunt.toml"))?);
    for g in &args.full_on {
        params.full_on.push(glob(g)?);
    }

    let mut decision = if args.full {
        let mut d = select::decide(&candidates, None, &[], &params);
        d.mode = Mode::Full;
        d.reason = "full run requested".into();
        d.selected = candidates.iter().map(|c| c.id.clone()).collect();
        d
    } else {
        let changes = changes(&args, &repo_root)?;
        let index = load_index(&config, &args).await;
        let mut d = select::decide(&candidates, index.as_ref(), &changes, &params);
        if let Some(cmd) = &args.agent_cmd {
            run_agent(cmd, &candidates, index.as_ref(), &changes, &mut d);
        }
        d
    };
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
        println!("{}", serde_json::to_string_pretty(&decision)?);
    }
    Ok(())
}

fn candidates(config: &Config, repo_root: &Path) -> Result<Vec<Candidate>> {
    let mut out = Vec::new();
    for path in suite::discover(&config.features_path())? {
        let feature = suite::load(&path)?;
        let rel = path.strip_prefix(repo_root).unwrap_or(&path).to_string_lossy().replace('\\', "/");
        for s in feature.scenarios {
            out.push(Candidate { id: s.id, feature: rel.clone(), name: s.name, tags: s.tags });
        }
    }
    Ok(out)
}

fn changes(args: &Args, repo_root: &Path) -> Result<Vec<Change>> {
    if let Some(range) = &args.diff {
        let diff = git(repo_root, &["diff", "--no-color", "--no-ext-diff", "-U0", "--no-renames", range])
            .with_context(|| format!("git diff {range} (is the base commit fetched? use a full clone or GIT_DEPTH)"))?;
        return Ok(select::parse_diff(&diff));
    }
    if let Some(file) = &args.changed_files {
        let text = std::fs::read_to_string(file).with_context(|| format!("cannot read {}", file.display()))?;
        return Ok(text.lines().filter(|l| !l.trim().is_empty()).map(Change::file).collect());
    }
    bail!("give --diff BASE...HEAD, --changed-files FILE or --full")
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
    let prefixes: std::collections::BTreeMap<String, String> = args
        .service_prefix
        .iter()
        .filter_map(|p| p.split_once('=').map(|(k, v)| (k.to_string(), v.to_string())))
        .collect();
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
    if let Ok(text) = std::fs::read_to_string(&local) {
        if let Some(i) = Index::parse_with(&text, &prefixes) {
            eprintln!("hunt select: index from {} ({} Scenarios)", local.display(), i.scenarios.len());
            return Some(i);
        }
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
        for r in runs.iter().take(20) {
            let Some(id) = r["id"].as_str() else { continue };
            if let Some(text) = client.get_text(&format!("runs/{id}/map.json"))? {
                if let Some(i) = Index::parse_with(&text, &prefixes) {
                    return Ok(Some((id.to_string(), i)));
                }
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
        "changes": changes.iter().map(|c| serde_json::json!({"path": c.path, "ranges": c.ranges})).collect::<Vec<_>>(),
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
