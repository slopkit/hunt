//! `hunt page`: a run as one page and the pictures of what failed, for places
//! that keep files but run no Hosted Service, such as a Thread in Pile.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use base64::Engine as _;
use hunt_core::config::Config;
use hunt_remote::sync::{RunMeta, latest_run, read_run};
use hunt_server::model::{RunRecord, ScenarioResult, ScreenEntry, Status, ingest};

/// Bytes of pictures inside the page. More makes it slow to open.
const PICTURES_IN_PAGE: u64 = 20 << 20;
/// Pictures as files of their own. They stand in a conversation, which a
/// broken login page would otherwise fill.
const MOST_PICTURES: usize = 10;

#[derive(clap::Args)]
pub struct Args {
    /// The run id (a directory in the artifacts directory). Default: the newest run.
    run: Option<String>,
    /// Directory for the page and the pictures. Files of an earlier page stay.
    #[arg(long, value_name = "DIR")]
    out: PathBuf,
    /// The run's page at the Hosted Service, `runUrl` of `hunt upload --json`.
    #[arg(long, value_name = "URL")]
    run_url: Option<String>,
    /// Why these Scenarios ran, such as the reason `hunt select` gave.
    #[arg(long, value_name = "TEXT")]
    note: Option<String>,
    /// Name of the Environment the run was against.
    #[arg(long)]
    environment: Option<String>,
    /// Cucumber Messages file (default: messages.ndjson in the run's directory).
    #[arg(long, value_name = "FILE")]
    messages: Option<PathBuf>,
}

pub fn run(config: &Config, args: Args) -> Result<()> {
    let id = match (args.run, latest_run(config)) {
        (Some(run), _)
            if args.messages.is_none()
                && !config.root.join(&config.artifacts).join(&run).is_dir() =>
        {
            bail!(
                "no run {run} in {}",
                config.root.join(&config.artifacts).display()
            )
        }
        (Some(run), _) | (None, Ok(run)) => run,
        (None, Err(_)) if args.messages.is_some() => "run".into(),
        (None, Err(e)) => return Err(e),
    };
    let meta = RunMeta {
        branch: None,
        commit: None,
        environment: args.environment,
        messages: args.messages,
        map: None,
    };
    let files = read_run(config, &id, meta)?;
    let record = ingest("", &files.upload, 0);
    let pictures: HashMap<&str, &Path> = files
        .media
        .iter()
        .map(|(h, p)| (h.as_str(), p.as_path()))
        .collect();

    std::fs::create_dir_all(&args.out)
        .with_context(|| format!("cannot create {}", args.out.display()))?;
    let write = |name: &str, bytes: &[u8]| {
        let path = args.out.join(name);
        std::fs::write(&path, bytes).with_context(|| format!("cannot write {}", path.display()))
    };
    let page = html(
        &record,
        args.run_url.as_deref().filter(|u| !u.is_empty()),
        args.note.as_deref(),
        |hash| pictures.get(hash).and_then(|p| std::fs::read(p).ok()),
    );
    let name = format!("hunt-{}.html", slug(&outcome(&record)));
    write(&name, page.as_bytes())?;

    let mut names = HashSet::new();
    let mut sent = 0;
    for s in failed(&record) {
        // The last Screen is where it went wrong; the ones before it are in the page.
        let Some((screen, path)) = screens(&record, s)
            .filter_map(|e| Some((e, *pictures.get(e.hash.as_deref()?)?)))
            .last()
        else {
            continue;
        };
        if sent == MOST_PICTURES {
            break;
        }
        let base = slug(&format!("{} {}", s.name, screen.key()));
        let mut file = format!("{base}.png");
        let mut n = 2;
        while !names.insert(file.clone()) {
            file = format!("{base}-{n}.png");
            n += 1;
        }
        write(
            &file,
            &std::fs::read(path).with_context(|| format!("cannot read {}", path.display()))?,
        )?;
        sent += 1;
    }
    println!(
        "{}: {} ({sent} picture(s) of failed Scenarios)",
        outcome(&record),
        args.out.join(&name).display()
    );
    Ok(())
}

fn failed(run: &RunRecord) -> impl Iterator<Item = &ScenarioResult> {
    run.scenarios.iter().filter(|s| s.status == Status::Failed)
}

/// The Screens a Scenario reached, in order.
fn screens<'a>(run: &'a RunRecord, s: &'a ScenarioResult) -> impl Iterator<Item = &'a ScreenEntry> {
    run.screens.iter().filter(move |e| {
        // A path that ends in the Feature's own, as `ingest` compares them.
        e.scenario_id
            .strip_suffix(&s.key)
            .is_some_and(|before| before.is_empty() || before.ends_with('/'))
    })
}

/// The run in a few words. They become the page's file name, because a list
/// of files is often all that somebody looks at.
fn outcome(run: &RunRecord) -> String {
    let t = run.totals();
    let (failed, all) = (t.failed + t.tapes_failed, t.scenarios + t.tapes);
    match run.status() {
        Status::Failed if failed > 0 => format!("{failed} of {all} failed"),
        Status::Failed => "Snapshots changed".into(),
        Status::Passed => format!("{all} passed"),
        Status::Unknown => "no result".into(),
    }
}

/// Small letters, digits and `-`, so that it is a file name everywhere.
fn slug(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars().flat_map(char::to_lowercase) {
        if out.len() >= 80 {
            break;
        }
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    let out = out.trim_end_matches('-');
    if out.is_empty() {
        "scenario".into()
    } else {
        out.into()
    }
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Everything is inside of the page: where it is shown it may load nothing.
const STYLE: &str = "
:root{color-scheme:light dark;--fg:#0a0d14;--mu:#5a6272;--bg:#fff;--card:#f4f6f9;--line:#d7dbe1;--bad:#c62828;--ok:#1a7f37}
@media(prefers-color-scheme:dark){:root{--fg:#e9edf3;--mu:#8891a1;--bg:#0a0d14;--card:#131824;--line:#2a3242;--bad:#f87171;--ok:#4ade80}}
*{box-sizing:border-box}
body{margin:0 auto;padding:24px;max-width:960px;background:var(--bg);color:var(--fg);font:15px/1.5 system-ui,sans-serif}
h1{font-size:24px;margin:0 0 4px}h2{font-size:18px;margin:32px 0 8px}h3{font-size:16px;margin:0}
.mu{color:var(--mu)}.bad{color:var(--bad)}.ok{color:var(--ok)}p{margin:4px 0}a{color:inherit}
section{border:1px solid var(--line);background:var(--card);border-radius:8px;padding:16px;margin:12px 0}
ol,ul{margin:8px 0;padding-left:24px}pre{white-space:pre-wrap;overflow-wrap:anywhere;margin:8px 0;font:13px/1.5 ui-monospace,monospace}
figure{margin:12px 0 0}img{display:block;max-width:100%;height:auto;border:1px solid var(--line)}
";

fn html(
    run: &RunRecord,
    url: Option<&str>,
    note: Option<&str>,
    picture: impl Fn(&str) -> Option<Vec<u8>>,
) -> String {
    let mut out = String::new();
    let title = outcome(run);
    let class = match run.status() {
        Status::Passed => "ok",
        Status::Failed => "bad",
        Status::Unknown => "mu",
    };
    let commit = run.commit.get(..12).unwrap_or(&run.commit);
    let _ = write!(
        out,
        "<!doctype html>\n<html lang=\"en\"><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width\">\n\
         <title>Hunt: {t}</title><style>{STYLE}</style>\n<h1 class=\"{class}\">{t}</h1>\n<p class=\"mu\">{} at {}{}</p>\n",
        esc(&run.branch),
        esc(commit),
        run.environment
            .as_deref()
            .map(|e| format!(", against {}", esc(e)))
            .unwrap_or_default(),
        t = esc(&title),
    );
    if let Some(note) = note.filter(|n| !n.is_empty()) {
        let _ = writeln!(out, "<p class=\"mu\">{}</p>", esc(note));
    }
    if let Some(url) = url.filter(|u| u.starts_with("https://") || u.starts_with("http://")) {
        // The address is spelled out, because a page in a sandbox may not open links.
        let _ = writeln!(
            out,
            "<p>Videos, history and changed Snapshots: <a href=\"{0}\">{0}</a></p>",
            esc(url)
        );
    }

    let mut room = PICTURES_IN_PAGE;
    if failed(run).next().is_some() {
        out.push_str("<h2>Failed Scenarios</h2>\n");
    }
    for s in failed(run) {
        let _ = writeln!(
            out,
            "<section><h3>{}</h3><p class=\"mu\">{}</p>\n<ol>",
            esc(&s.name),
            esc(&s.key)
        );
        for step in &s.steps {
            let class = match step.status.as_str() {
                "PASSED" => "ok",
                "SKIPPED" => "mu",
                _ => "bad",
            };
            let _ = writeln!(
                out,
                "<li class=\"{class}\">{} <small>{}</small></li>",
                esc(&step.text),
                esc(&step.status.to_lowercase())
            );
        }
        out.push_str("</ol>\n");
        if let Some(error) = &s.error {
            let _ = writeln!(out, "<pre>{}</pre>", esc(error));
        }
        for e in screens(run, s) {
            let Some(hash) = &e.hash else { continue };
            let label = format!(
                "{}{}",
                e.key(),
                if e.outcome.as_deref() == Some("mismatch") {
                    ", not as in the Baseline"
                } else {
                    ""
                }
            );
            match picture(hash).filter(|b| b.len() as u64 <= room) {
                Some(bytes) => {
                    room -= bytes.len() as u64;
                    let data = base64::engine::general_purpose::STANDARD.encode(&bytes);
                    let _ = writeln!(
                        out,
                        "<figure><figcaption>{l}</figcaption><img alt=\"Screen {l}\" src=\"data:image/png;base64,{data}\"></figure>",
                        l = esc(&label)
                    );
                }
                None => {
                    let _ = writeln!(
                        out,
                        "<p class=\"mu\">{}: too large for this page</p>",
                        esc(&label)
                    );
                }
            }
        }
        out.push_str("</section>\n");
    }

    let tapes: Vec<_> = run.tapes.iter().filter(|t| !t.passed).collect();
    if !tapes.is_empty() {
        out.push_str("<h2>Failed Tapes</h2>\n");
    }
    for t in tapes {
        let _ = writeln!(
            out,
            "<section><h3>{}</h3><p class=\"mu\">{}</p>\n<ul>",
            esc(&t.name),
            esc(&t.tape)
        );
        for e in t.expectations.iter().filter(|e| !e.passed) {
            let _ = writeln!(out, "<li class=\"bad\">{}</li>", esc(&e.expectation));
        }
        out.push_str("</ul>\n");
        if let Some(error) = &t.error {
            let _ = writeln!(out, "<pre>{}</pre>", esc(error));
        }
        out.push_str("</section>\n");
    }

    let passed: Vec<_> = run
        .scenarios
        .iter()
        .filter(|s| s.status == Status::Passed)
        .collect();
    if !passed.is_empty() {
        out.push_str("<h2>Passed Scenarios</h2>\n<ul>\n");
        for s in passed {
            let _ = writeln!(
                out,
                "<li>{} <small class=\"mu\">{}</small></li>",
                esc(&s.name),
                esc(&s.key)
            );
        }
        out.push_str("</ul>\n");
    }
    out.push_str("</html>\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use hunt_server::model::StepResult;

    fn scenario(name: &str, line: usize, status: Status) -> ScenarioResult {
        let step = |text: &str, status: &str| StepResult {
            text: text.into(),
            kind: "Action".into(),
            status: status.into(),
            duration_ms: None,
        };
        ScenarioResult {
            key: format!("features/a.feature:{line}"),
            name: name.into(),
            status,
            steps: if status == Status::Failed {
                vec![
                    step("they pay", "FAILED"),
                    step("they see a receipt", "SKIPPED"),
                ]
            } else {
                vec![step("they look", "PASSED")]
            },
            error: (status == Status::Failed).then(|| "expected <b>paid</b>".into()),
            duration_ms: None,
        }
    }

    fn record(scenarios: Vec<ScenarioResult>) -> RunRecord {
        RunRecord {
            id: "r1".into(),
            project: String::new(),
            branch: "thread/pay-1".into(),
            commit: "abcdef0123456789".into(),
            environment: Some("staging".into()),
            uploaded_at_ms: 0,
            screens: vec![ScreenEntry {
                scenario_id: "/work/features/a.feature:3".into(),
                scenario: None,
                step: 0,
                step_text: None,
                screen: "checkout".into(),
                state: None,
                outcome: Some("mismatch".into()),
                hash: Some("h1".into()),
                status: Status::Failed,
            }],
            scenarios,
            videos: vec![],
            has_messages: true,
            has_map: false,
            tapes: vec![],
        }
    }

    #[test]
    fn a_failed_run_shows_the_step_the_error_and_the_picture() {
        let run = record(vec![
            scenario("Paying", 3, Status::Failed),
            scenario("Looking", 13, Status::Passed),
        ]);
        assert_eq!(outcome(&run), "1 of 2 failed");
        let page = html(
            &run,
            Some("https://hunt.test/p/shop/runs/r1"),
            Some("2 of 9 Scenarios"),
            |h| (h == "h1").then(|| b"pixels".to_vec()),
        );
        for part in [
            "thread/pay-1 at abcdef012345, against staging",
            "they pay <small>failed",
            "expected &lt;b&gt;paid&lt;/b&gt;",
            "checkout, not as in the Baseline",
            "data:image/png;base64,cGl4ZWxz",
            "https://hunt.test/p/shop/runs/r1",
            "<li>Looking",
        ] {
            assert!(page.contains(part), "{part}: {page}");
        }
        // Line 3 is not line 13.
        assert_eq!(page.matches("<img").count(), 1);
        assert!(!page.contains("<script") && !page.contains("src=\"http"));
    }

    #[test]
    fn an_address_that_is_none_is_no_link() {
        let run = record(vec![scenario("Looking", 13, Status::Passed)]);
        assert!(!html(&run, Some("javascript:alert(1)"), None, |_| None).contains("javascript"));
    }

    #[test]
    fn names_are_safe_file_names() {
        assert_eq!(
            slug("Paying: \"now\" / später · empty"),
            "paying-now-sp-ter-empty"
        );
        assert_eq!(slug("日本"), "scenario");
        assert!(slug(&"long ".repeat(50)).len() <= 80);
    }
}
