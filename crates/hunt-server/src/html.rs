//! The viewer's pages, rendered by Topcoat with SlopKit UI's `vk-*`
//! components and the Hunt palette. Hunt's own pieces (result cells, triage
//! rows, the Snapshot diff stage) come from `hunt-view`.
//!
//! - `/`: the projects the reader's token opens, each with its latest run.
//! - `/p/{project}/`: the runs, with main's recent results and filters.
//! - `/p/{project}/runs/{run_id}`: one run as a triage column.
//! - `/p/{project}/runs/{run_id}/tapes/{tape}`: one Tape run and its Recording.
//! - `/p/{project}/runs/{run_id}/tapes/{tape}/compare`: that Recording lined up against main's.
//! - `/p/{project}/map`: the Experience Map.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::sync::Arc;

use hunt_view::{Mark, icon};
use slopkit_ui::{
    Theme,
    components::{
        vk_badge::{VkBadgeSize, VkBadgeVariant, vk_badge},
        vk_button::{VkButtonSize, VkButtonVariant, vk_button},
        vk_copy::vk_copy,
        vk_empty::vk_empty,
        vk_navbar::vk_navbar,
        vk_segmented::vk_segmented,
        vk_table::vk_table,
    },
    head,
};
use topcoat::{
    Result,
    asset::asset,
    context::{Cx, context},
    router::{
        HeaderName, HeaderValue, Slot,
        error::{RouterErrorExt, unauthorized},
        layout, page, path_param, request,
    },
    view::{Unescaped, View, attributes, component, view},
};

use crate::map::{ExperienceMap, coverage_label};
use crate::model::{RunRecord, ScenarioResult, ScreenEntry, Status, TapeRecord, VideoEntry};
use crate::triage::{self, Item, Kind, Novelty, RecordingDiff, Triage};
use crate::{AppState, Need, TOKEN_COOKIE, authorize, open_projects};

path_param!(project);
path_param!(run_id);
path_param!(tape: usize else not_found);

pub fn date(ms: u64) -> String {
    let secs = ms / 1000;
    let (days, rem) = ((secs / 86400) as i64, secs % 86400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02} UTC",
        rem / 3600,
        rem % 3600 / 60
    )
}

fn state(cx: &Cx) -> &Arc<AppState> {
    context::<Arc<AppState>>(cx)
}

/// Checks read access for the page's project. With `?token=`, also returns
/// the cookie that keeps the session going (images are separate requests).
fn access(cx: &Cx) -> Result<Option<(HeaderName, HeaderValue)>> {
    let p = project(cx);
    let q = query(cx);
    let ok = authorize(state(cx), p, request::headers(cx), &q, Need::Read)
        .map_err(|_| unauthorized())?;
    Ok(match (q.get("token"), ok) {
        (Some(t), Some(_)) => HeaderValue::from_str(&format!(
            "hunt_token_{p}={t}; Path=/p/{p}; HttpOnly; SameSite=Lax"
        ))
        .ok()
        .map(|v| (HeaderName::from_static("set-cookie"), v)),
        _ => None,
    })
}

fn query(cx: &Cx) -> HashMap<String, String> {
    request::uri(cx)
        .query()
        .map(|q| {
            q.split('&')
                .filter_map(|kv| {
                    let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
                    Some((decode(k)?, decode(v)?))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn decode(s: &str) -> Option<String> {
    let s = s.replace('+', " ");
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            out.push(u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).ok()?, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// The site's own origin as the request saw it, for absolute links.
fn origin(cx: &Cx) -> String {
    let h = request::headers(cx);
    let get = |n: &str| {
        h.get(n)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.split(',').next().unwrap_or("").trim().to_string())
    };
    let host = get("x-forwarded-host")
        .or_else(|| get("host"))
        .unwrap_or_else(|| "localhost".into());
    let scheme = get("x-forwarded-proto").unwrap_or_else(|| "http".into());
    format!("{scheme}://{host}")
}

fn raw(html: String) -> Unescaped<String> {
    Unescaped::new_unchecked(html)
}

fn secs(ms: Option<f64>) -> String {
    match ms {
        Some(ms) if ms < 1000.0 => format!("{ms:.0} ms"),
        Some(ms) if ms < 60_000.0 => format!("{:.1} s", ms / 1000.0),
        Some(ms) => format!(
            "{}m {:02}s",
            (ms / 60_000.0) as u64,
            ((ms / 1000.0) as u64) % 60
        ),
        None => String::new(),
    }
}

fn short(commit: &str) -> String {
    commit.chars().take(8).collect()
}

/// Every page: the Hunt palette, SlopKit UI, Hunt's stylesheet and script,
/// the navbar with the project's sections. "Projects" is there for a reader
/// who can open it.
#[layout("/")]
pub async fn shell(cx: &Cx, slot: Slot<'_>) -> Result<impl View> {
    let path = request::uri(cx).path().to_string();
    let p = path
        .strip_prefix("/p/")
        .map(|rest| rest.split('/').next().unwrap_or("").to_string())
        .unwrap_or_default();
    let in_project = !p.is_empty();
    let all_projects = open_projects(state(cx), request::headers(cx), &HashMap::new()).is_some();
    let brand_href = if in_project {
        format!("/p/{p}/")
    } else {
        "/".into()
    };
    let runs_href = format!("/p/{p}/");
    let map_href = format!("/p/{p}/map");
    let on_map = path.ends_with("/map");
    let title = if in_project {
        format!("{p} · Hunt")
    } else {
        "Projects · Hunt".into()
    };
    Ok(view! {
        <!DOCTYPE html>
        <html lang="en">
            <head>
                <meta charset="utf-8">
                <meta name="viewport" content="width=device-width, initial-scale=1">
                <meta name="color-scheme" content="light dark">
                <title>(title)</title>
                <link rel="icon" href=(format!("data:image/svg+xml,{}", hunt_view::FAVICON))>
                head(
                    theme: Theme::Hunt,
                    stylesheet: asset!("../../hunt-view/hunt.css"),
                    blocking: &["@slopkit/navigation/vk-navbar.js"],
                )
                <link rel="stylesheet" href=(hunt_terminal::html::PLAYER_CSS)>
            </head>
            <body>
                vk_navbar(attrs: attributes! { label="Hunt" },
                    (raw(hunt_view::brand(&p, Some(&brand_href))))
                    if all_projects || !in_project {
                        <a href="/" aria-current=((!in_project).then_some("page"))>"Projects"</a>
                    }
                    if in_project {
                        <a href=(runs_href) aria-current=((!on_map).then_some("page"))>"Runs"</a>
                        <a href=(map_href) aria-current=(on_map.then_some("page"))>"Experience Map"</a>
                    }
                )
                <main class="h-main">(slot)</main>
                <script src=(asset!("../../hunt-view/hunt.js")) defer=""></script>
            </body>
        </html>
    })
}

/* ---------- Projects ---------- */

/// A project's newest run and main's recent results.
struct ProjectView {
    name: String,
    latest: Arc<RunRecord>,
    /// Oldest first.
    main: Vec<Arc<RunRecord>>,
}

impl ProjectView {
    fn load(s: &AppState, name: &str) -> Option<Self> {
        let runs = s.store.runs(name);
        let latest = runs.first()?.clone();
        let mut main: Vec<_> = runs
            .into_iter()
            .filter(|r| r.branch == s.main_branch)
            .take(12)
            .collect();
        main.reverse();
        Some(ProjectView {
            name: name.to_string(),
            latest,
            main,
        })
    }

    fn fails_on_main(&self) -> bool {
        self.main
            .last()
            .is_some_and(|r| r.status() == Status::Failed)
    }
}

#[page("/")]
pub async fn projects_page(cx: &Cx) -> Result<impl View> {
    let s = state(cx);
    let q = query(cx);
    let (token, names) =
        open_projects(s, request::headers(cx), &q).ok_or_else(|| unauthorized())?;
    let cookie = (q.get("token") == Some(&token))
        .then(|| {
            HeaderValue::from_str(&format!(
                "{TOKEN_COOKIE}={token}; Path=/; HttpOnly; SameSite=Lax"
            ))
            .ok()
        })
        .flatten()
        .map(|v| (HeaderName::from_static("set-cookie"), v));

    let mut with_runs = Vec::new();
    let mut without_runs = Vec::new();
    for name in &names {
        match ProjectView::load(s, name) {
            Some(v) => with_runs.push(v),
            None => without_runs.push(name.clone()),
        }
    }
    // What fails on main first, then the newest upload.
    with_runs.sort_by_key(|v| Reverse((v.fails_on_main(), v.latest.uploaded_at_ms)));
    let failing = with_runs.iter().filter(|v| v.fails_on_main()).count();
    let main_branch = s.main_branch.clone();

    Ok(view! {
        (cookie)
        <div class="h-head">
            <div>
                <h1 class="h-verdict"><span>"Projects"</span></h1>
                <p class="h-meta">
                    <span>(with_runs.len()) " of " (names.len()) " with runs"</span>
                    if failing > 0 { <span class="bad">(failing) " failing on " (main_branch.clone())</span> }
                </p>
            </div>
        </div>
        if !with_runs.is_empty() {
            <div class="h-projects">
                vk_table(hover: true, stack_sm: true,
                    <table>
                        <thead><tr><th>"Project"</th><th>"Recent on " (main_branch.clone())</th><th>"Latest run"</th><th>"Branch"</th><th class="num">"Scenarios"</th><th class="num">"Tapes"</th><th>"Uploaded"</th></tr></thead>
                        <tbody>
                            for v in with_runs { project_row(view: v) }
                        </tbody>
                    </table>
                )
            </div>
        }
        if !without_runs.is_empty() {
            <section class="h-section" id="no-runs">
                <h2>"No runs yet" <span class="n">(without_runs.len())</span></h2>
                <p class="h-lead">"A project moves up once hunt upload sends its first run."</p>
                <ul class="h-names">
                    for name in without_runs { <li><a href=(format!("/p/{name}/"))>(name)</a></li> }
                </ul>
            </section>
        }
    })
}

#[component]
async fn project_row(cx: &Cx, view: ProjectView) -> Result<impl View> {
    let run = view.latest;
    let href = format!("/p/{}/", view.name);
    let (mark, word, class) = result(run.status());
    let (scenarios, tapes) = counts(&run);
    let main: Vec<_> = view
        .main
        .iter()
        .map(|r| {
            let (mark, word, _) = result(r.status());
            let title = format!("{word} · {} · {}", r.id, date(r.uploaded_at_ms));
            (mark, title)
        })
        .collect();
    Ok(view! {
        <tr data-href=(href.clone())>
            <td><a href=(href.clone())><b>(view.name.clone())</b></a></td>
            <td>(raw(hunt_view::history(&main)))</td>
            <td>(raw(hunt_view::cell(mark, word, None))) <a class=(class) href=(format!("{href}runs/{}", run.id))>(word)</a></td>
            <td><span class="h-branch">(run.branch.clone())</span></td>
            <td class="num">(scenarios)</td>
            <td class="num">(tapes)</td>
            <td class="mu">(date(run.uploaded_at_ms))</td>
        </tr>
    })
}

/* ---------- Runs ---------- */

/// A run's result as its cell, its word and the word's class.
fn result(status: Status) -> (Mark, &'static str, &'static str) {
    match status {
        Status::Passed => (Mark::Passed, "passed", "ok"),
        Status::Failed => (Mark::NewFailure, "failed", "bad"),
        Status::Unknown => (Mark::None, "no result", "mu"),
    }
}

/// Passed of all, for a run's Scenarios and its Tapes.
fn counts(run: &RunRecord) -> (String, String) {
    let t = run.totals();
    let scenarios = if run.has_messages {
        format!("{}/{}", t.passed, t.scenarios)
    } else {
        "–".into()
    };
    let tapes = if t.tapes > 0 {
        format!("{}/{}", t.tapes - t.tapes_failed, t.tapes)
    } else {
        "–".into()
    };
    (scenarios, tapes)
}

#[page("/p/{project}/")]
pub async fn project_page(cx: &Cx) -> Result<impl View> {
    let cookie = access(cx)?;
    let s = state(cx);
    let p = project(cx).to_string();
    let q = query(cx);
    let all = s.store.runs(&p);
    let branch = q.get("branch").filter(|b| !b.is_empty()).cloned();
    let status = q.get("status").cloned().unwrap_or_default();
    let mut branches: Vec<String> = all.iter().map(|r| r.branch.clone()).collect();
    branches.sort();
    branches.dedup();

    // Main's recent results, oldest first.
    let mut main: Vec<_> = all
        .iter()
        .filter(|r| r.branch == s.main_branch)
        .take(30)
        .cloned()
        .collect();
    main.reverse();
    let known = main
        .iter()
        .filter(|r| r.status() != Status::Unknown)
        .count();
    let rate = (known > 0)
        .then(|| main.iter().filter(|r| r.status() == Status::Passed).count() * 100 / known);
    let trend_cells: String = main
        .iter()
        .map(|r| {
            let mark = match r.status() {
                Status::Passed => Mark::Passed,
                Status::Failed => Mark::NewFailure,
                Status::Unknown => Mark::None,
            };
            hunt_view::cell(
                mark,
                &format!(
                    "{} · {} · {}",
                    r.id,
                    short(&r.commit),
                    date(r.uploaded_at_ms)
                ),
                Some(&format!("/p/{p}/runs/{}", r.id)),
            )
        })
        .collect();

    let runs: Vec<_> = all
        .iter()
        .filter(|r| branch.as_ref().is_none_or(|b| *b == r.branch))
        .filter(|r| match status.as_str() {
            "failed" => r.status() == Status::Failed,
            "passed" => r.status() == Status::Passed,
            _ => true,
        })
        .take(200)
        .cloned()
        .collect();
    let filter_href = |st: &str| {
        let mut parts = Vec::new();
        if let Some(b) = &branch {
            parts.push(format!("branch={}", encode(b)));
        }
        if !st.is_empty() {
            parts.push(format!("status={st}"));
        }
        if parts.is_empty() {
            format!("/p/{p}/")
        } else {
            format!("/p/{p}/?{}", parts.join("&"))
        }
    };
    let status_links = [("", "All"), ("failed", "Failed"), ("passed", "Passed")]
        .iter()
        .map(|(v, l)| (filter_href(v), *l, status == *v))
        .collect::<Vec<_>>();
    let empty_all = all.is_empty();
    let main_branch = s.main_branch.clone();
    let shown_main = main.len();

    Ok(view! {
        (cookie)
        <div class="h-head">
            <div>
                <h1 class="h-verdict"><span>"Runs"</span></h1>
                <p class="h-meta"><span>(all.len()) " uploaded"</span><span>"main branch: " <b>(main_branch.clone())</b></span></p>
            </div>
        </div>
        if empty_all {
            vk_empty(attrs: attributes! { title="No runs yet" description="Upload one with hunt upload after hunt run. Its Scenarios, Screens and Tapes show up here." })
        } else {
            if shown_main > 0 {
                <div class="h-trend">
                    <span class="rate">
                        if let Some(rate) = rate { <b>(rate) "%"</b> " of the last " (known) " runs on " (main_branch.clone()) " passed" }
                        else { "No results on " (main_branch.clone()) " yet" }
                    </span>
                    <span class="h-cells" role="list" aria-label="Recent runs on main, oldest first">(raw(trend_cells))</span>
                </div>
            }
            <form class="h-filters" method="get">
                vk_segmented(attrs: attributes! { label="Result" },
                    for (href, label, current) in status_links {
                        <a href=(href) aria-current=(current.then_some("page"))>(label)</a>
                    }
                )
                <label class="mu" for="branch">"Branch "
                    <select id="branch" name="branch" onchange="this.form.submit()">
                        <option value="">"All branches"</option>
                        for b in branches {
                            <option value=(b.clone()) selected=(branch.as_deref() == Some(b.as_str()))>(b.clone())</option>
                        }
                    </select>
                </label>
                if !status.is_empty() { <input type="hidden" name="status" value=(status.clone())> }
                <noscript>vk_button(size: VkButtonSize::Sm, <button type="submit">"Filter"</button>)</noscript>
            </form>
            if runs.is_empty() {
                vk_empty(attrs: attributes! { title="No runs match" description="Pick another branch or result." })
            } else {
                vk_table(hover: true, stack_sm: true,
                    <table>
                        <thead><tr><th>"Result"</th><th>"Run"</th><th>"Branch"</th><th>"Commit"</th><th class="num">"Scenarios"</th><th class="num">"Tapes"</th><th class="num">"Screens"</th><th>"Uploaded"</th></tr></thead>
                        <tbody>
                            for r in runs {
                                run_row(project: p.clone(), run: r)
                            }
                        </tbody>
                    </table>
                )
            }
        }
    })
}

#[component]
async fn run_row(cx: &Cx, project: String, run: Arc<RunRecord>) -> Result<impl View> {
    let t = run.totals();
    let href = format!("/p/{project}/runs/{}", run.id);
    let (mark, word, class) = result(run.status());
    let (scen, tapes) = counts(&run);
    Ok(view! {
        <tr data-href=(href.clone())>
            <td>(raw(hunt_view::cell(mark, word, None))) <span class=(class)>(word)</span></td>
            <td><a href=(href)><code>(run.id.clone())</code></a></td>
            <td><span class="h-branch">(run.branch.clone())</span></td>
            <td><code>(short(&run.commit))</code></td>
            <td class="num">(scen)</td>
            <td class="num">(tapes)</td>
            <td class="num">(t.screens)</td>
            <td class="mu">(date(run.uploaded_at_ms))</td>
        </tr>
    })
}

/* ---------- One run ---------- */

/// A Snapshot that is new or changed, with main's image when there is one.
struct Change {
    entry: ScreenEntry,
    before: Option<String>,
}

fn changes(
    s: &AppState,
    project: &str,
    run: &RunRecord,
    earlier: &[Arc<RunRecord>],
) -> Vec<Change> {
    let _ = (s, project);
    run.screens
        .iter()
        .filter(|e| {
            matches!(
                e.outcome.as_deref(),
                Some("mismatch" | "updated" | "written")
            )
        })
        .map(|e| Change {
            entry: e.clone(),
            before: earlier
                .iter()
                .find_map(|r| {
                    r.screens
                        .iter()
                        .find(|sc| sc.key() == e.key() && sc.hash.is_some())
                        .and_then(|sc| sc.hash.clone())
                })
                .filter(|h| Some(h) != e.hash.as_ref()),
        })
        .collect()
}

struct RunView {
    project: String,
    run: Arc<RunRecord>,
    triage: Triage,
    diffs: Vec<Option<RecordingDiff>>,
    changes: Vec<Change>,
}

impl RunView {
    fn load(cx: &Cx) -> Result<Self> {
        let s = state(cx);
        let p = project(cx).to_string();
        let run = s.store.run(&p, run_id(cx)).ok_or_not_found()?;
        let all = s.store.runs(&p);
        let earlier = triage::earlier_main(&run, &all, &s.main_branch);
        let triage = triage::triage(&run, &earlier);
        let diffs = run
            .tapes
            .iter()
            .map(|t| triage::recording_diff(t, &earlier, |h| s.store.read_media(&p, h)))
            .collect();
        let changes = changes(s, &p, &run, &earlier);
        Ok(RunView {
            project: p,
            run,
            triage,
            diffs,
            changes,
        })
    }

    fn base(&self) -> String {
        format!("/p/{}/runs/{}", self.project, self.run.id)
    }
}

#[page("/p/{project}/runs/{run_id}")]
pub async fn run_page(cx: &Cx) -> Result<impl View> {
    let cookie = access(cx)?;
    let v = Arc::new(RunView::load(cx)?);
    let run = v.run.clone();
    let t = run.totals();
    let (word, vclass) = match run.status() {
        Status::Passed => ("Passed", "word v-passed"),
        Status::Failed => ("Failed", "word v-failed"),
        Status::Unknown => ("No result", "word v-unknown"),
    };
    let new_n = v.triage.new_failures().count();
    let known_n = v.triage.known_failures().count();
    let flaky_n = v.triage.flaky().count();
    let differing = v
        .diffs
        .iter()
        .flatten()
        .filter(|d| d.differences > 0)
        .count();
    let overview = format!("{}/overview.svg", v.base());
    let embed = format!("![Hunt run {}]({}{overview})", run.id, origin(cx));

    let scenario_cells: String = v
        .triage
        .items
        .iter()
        .filter(|i| i.kind == Kind::Scenario)
        .map(strip_cell)
        .collect();
    let tape_cells: String = v
        .triage
        .items
        .iter()
        .filter(|i| i.kind == Kind::Tape)
        .map(strip_cell)
        .collect();

    let new_items: Vec<Item> = v.triage.new_failures().cloned().collect();
    let known_items: Vec<Item> = v.triage.known_failures().cloned().collect();
    let flaky_passed: Vec<Item> = v
        .triage
        .flaky()
        .filter(|i| i.status == Status::Passed)
        .cloned()
        .collect();
    let passed_tapes: Vec<Item> = v
        .triage
        .items
        .iter()
        .filter(|i| i.kind == Kind::Tape && i.status != Status::Failed && !i.flaky)
        .cloned()
        .collect();
    let passed: Vec<Item> = v
        .triage
        .items
        .iter()
        .filter(|i| i.kind == Kind::Scenario && i.status != Status::Failed && !i.flaky)
        .cloned()
        .collect();
    let all_clear = new_n + known_n == 0
        && v.changes.is_empty()
        && differing == 0
        && !v.triage.items.is_empty();
    let n_changes = v.changes.len();
    let screens: Vec<ScreenEntry> = run.screens.clone();
    let p = v.project.clone();
    // Videos expire; one whose file is gone says so.
    let videos: Vec<(VideoEntry, bool)> = run
        .videos
        .iter()
        .map(|e| {
            (
                e.clone(),
                hunt_remote::wire::is_hash(&e.hash)
                    && state(cx).store.video_path(&p, &e.hash).is_file(),
            )
        })
        .collect();

    Ok(view! {
        (cookie)
        <div class="h-head">
            <div>
                <h1 class="h-verdict"><span class=(vclass)>(word)</span><span class="id">"run " (run.id.clone())</span></h1>
                <p class="h-meta">
                    <span class="h-branch">(run.branch.clone())</span>
                    <code>(short(&run.commit))</code>
                    if let Some(env) = run.environment.clone() { <span>"on " <b>(env)</b></span> }
                    <span>"uploaded " (date(run.uploaded_at_ms))</span>
                </p>
            </div>
            <div class="h-actions">
                vk_copy(attrs: attributes! { text=(embed.clone()) label="Copy Markdown for the merge request" }, "Copy MR image")
                vk_button(variant: VkButtonVariant::Secondary, size: VkButtonSize::Sm, <a href=(overview.clone())>"Overview image"</a>)
                vk_button(variant: VkButtonVariant::Ghost, size: VkButtonSize::Sm, <a href=(format!("{}/run.json", v.base()))>"run.json"</a>)
            </div>
        </div>
        <dl class="h-facts">
            if run.has_messages {
                <div><dt>"Scenarios"</dt><dd class=(if t.failed > 0 { "bad" } else { "ok" })>(t.passed) <small>"of " (t.scenarios) " passed"</small></dd></div>
            }
            <div><dt>"New failures"</dt><dd class=(if new_n > 0 { "bad" } else { "" })>(new_n) if known_n > 0 { <small>" + " (known_n) " known"</small> }</dd></div>
            if flaky_n > 0 { <div><dt>"Flaky"</dt><dd class="warn">(flaky_n)</dd></div> }
            if t.tapes > 0 {
                <div><dt>"Tapes"</dt><dd class=(if t.tapes_failed > 0 { "bad" } else { "ok" })>(t.tapes - t.tapes_failed) <small>"of " (t.tapes) " passed"</small></dd></div>
            }
            <div><dt>"Screens"</dt><dd>(t.screens)</dd></div>
            <div><dt>"Snapshots changed"</dt><dd class=(if t.mismatch > 0 { "bad" } else if n_changes > 0 { "warn" } else { "" })>(n_changes) if t.unverified > 0 { <small>" · " (t.unverified) " unverified"</small> }</dd></div>
            if differing > 0 { <div><dt>"Recordings"</dt><dd class="warn">(differing) <small>" differ from main"</small></dd></div> }
        </dl>

        if !v.triage.items.is_empty() {
            <div class="h-strip">
                if !scenario_cells.is_empty() {
                    <div class="h-lane"><span>"Scenarios"</span><span class="h-cells">(raw(scenario_cells))</span></div>
                }
                if !tape_cells.is_empty() {
                    <div class="h-lane"><span>"Tapes"</span><span class="h-cells">(raw(tape_cells))</span></div>
                }
                <div class="h-legend" aria-hidden="true">
                    <span>(raw(hunt_view::cell(Mark::Passed, "passed", None))) "passed"</span>
                    <span>(raw(hunt_view::cell(Mark::NewFailure, "new failure", None))) "new failure"</span>
                    <span>(raw(hunt_view::cell(Mark::KnownFailure, "known failure", None))) "known failure"</span>
                    <span>(raw(hunt_view::cell(Mark::Flaky, "flaky", None))) "flaky"</span>
                </div>
            </div>
        }

        if all_clear {
            <div class="h-allclear">(raw(hunt_view::cell(Mark::Passed, "passed", None)))
                <span>"Everything passed and no Snapshot or Recording changed. Nothing here needs a decision."</span>
            </div>
        }

        if !new_items.is_empty() {
            <section class="h-section" id="new">
                <h2>"New failures" <span class="n">(new_items.len())</span></h2>
                <p class="h-lead">"These passed on main the last time it ran them, or main never ran them. Start here."</p>
                <div class="h-rows">
                    for item in new_items { item_row(view: v.clone(), item: item, open: true) }
                </div>
            </section>
        }

        if !v.changes.is_empty() {
            <section class="h-section" id="snapshots">
                <h2>"Changed Snapshots" <span class="n">(n_changes)</span></h2>
                <p class="h-lead">"Main's Baseline against this run. Swipe and Onion skin lay one over the other; Pixels marks every pixel that differs."</p>
                for i in 0..n_changes { snapshot(view: v.clone(), index: i) }
            </section>
        }

        if !passed_tapes.is_empty() {
            <section class="h-section" id="recordings">
                <h2>"Recordings" <span class="n">(passed_tapes.len())</span></h2>
                <p class="h-lead">"Tapes that passed. Open one to play its Recording; a Recording that differs from main's links to the Aligned Comparison."</p>
                <div class="h-rows">
                    for item in passed_tapes { item_row(view: v.clone(), item: item, open: false) }
                </div>
            </section>
        }

        if !known_items.is_empty() {
            <section class="h-section" id="known">
                <h2>"Known failures" <span class="n">(known_items.len())</span></h2>
                <p class="h-lead">"These failed on main too, so this branch did not break them."</p>
                <div class="h-rows">
                    for item in known_items { item_row(view: v.clone(), item: item, open: false) }
                </div>
            </section>
        }

        if !flaky_passed.is_empty() {
            <section class="h-section" id="flaky">
                <h2>"Flaky, passed this time" <span class="n">(flaky_passed.len())</span></h2>
                <p class="h-lead">"Their recent results on main flip between passed and failed."</p>
                <div class="h-rows">
                    for item in flaky_passed { item_row(view: v.clone(), item: item, open: false) }
                </div>
            </section>
        }

        if !passed.is_empty() {
            <section class="h-section" id="passed">
                <details>
                    <summary><h2 style="display:inline-flex;gap:10px;align-items:baseline;margin:0">"Passed" <span class="n">(passed.len())</span></h2></summary>
                    <div class="h-rows" style="margin-top:12px">
                        for item in passed { item_row(view: v.clone(), item: item, open: false) }
                    </div>
                </details>
            </section>
        }

        if !videos.is_empty() {
            <section class="h-section" id="videos">
                <h2>"Scenario Videos" <span class="n">(videos.len())</span></h2>
                <div class="h-videos">
                    for (v, kept) in videos {
                        let mark = match v.status { Status::Passed => Mark::Passed, Status::Failed => Mark::NewFailure, Status::Unknown => Mark::None };
                        <figure class="h-video">
                            if kept {
                                <video controls="" muted="" playsinline="" preload="metadata" src=(format!("/p/{p}/videos/{}", v.hash))></video>
                            } else {
                                <div class="h-noimg">"This video has expired."</div>
                            }
                            <figcaption>(raw(hunt_view::cell(mark, mark.label(), None))) <span class="k">(v.scenario.clone().unwrap_or_else(|| v.scenario_id.clone()))</span></figcaption>
                        </figure>
                    }
                </div>
            </section>
        }

        if !screens.is_empty() {
            <section class="h-section" id="screens">
                <h2>"Screens reached" <span class="n">(screens.len())</span></h2>
                <div class="h-shots">
                    for sc in screens { shot(project: p.clone(), entry: sc) }
                </div>
            </section>
        }

        <section class="h-section" id="overview">
            <h2>"Run Overview"</h2>
            <p class="h-lead">"The image Hunt posts to the merge request. It has a transparent margin and its own card, so it reads on light and dark themes."</p>
            <img src=(overview.clone()) alt=(format!("Run Overview of run {}", run.id)) style="max-width:100%;height:auto">
        </section>

        if !run.tapes.is_empty() { <script src=(hunt_terminal::html::PLAYER_JS)></script> }
    })
}

fn strip_cell(i: &Item) -> String {
    let what = match i.kind {
        Kind::Scenario => "Scenario",
        Kind::Tape => "Tape",
    };
    hunt_view::cell(
        i.mark(),
        &format!("{what} {}: {}", i.name, i.mark().label()),
        Some(&format!("#{}", i.anchor())),
    )
}

fn history_marks(i: &Item) -> Vec<(Mark, String)> {
    i.history
        .iter()
        .map(|(s, run)| {
            let m = match s {
                Status::Passed => Mark::Passed,
                Status::Failed => Mark::NewFailure,
                Status::Unknown => Mark::None,
            };
            (
                m,
                format!(
                    "run {run}: {}",
                    if *s == Status::Passed {
                        "passed"
                    } else {
                        "failed"
                    }
                ),
            )
        })
        .collect()
}

/// One Scenario or Tape as an expandable row.
#[component]
async fn item_row(cx: &Cx, view: Arc<RunView>, item: Item, open: bool) -> Result<impl View> {
    let anchor = item.anchor();
    let hist = hunt_view::history(&history_marks(&item));
    let chev = raw(icon("chevron"));
    let cell = raw(hunt_view::cell(item.mark(), item.mark().label(), None));
    let novelty = item.novelty;
    let flaky = item.flaky;
    Ok(view! {
        <details class="h-row" id=(anchor) open=(open)>
            match item.kind {
                Kind::Scenario => {
                    let s: ScenarioResult = view.run.scenarios[item.index].clone();
                    let failing = s.steps.iter().find(|st| matches!(st.status.as_str(), "FAILED" | "AMBIGUOUS" | "UNDEFINED")).map(|st| st.text.clone());
                    <summary>
                        (cell)
                        <span class="h-name"><b>(s.name.clone())</b>
                            if let Some(f) = failing { <span class="why">(f)</span> }
                            <span class="sub">(s.key.clone())</span>
                        </span>
                        <span class="h-tags">tags(novelty: novelty, flaky: flaky, diff: None)</span>
                        <span class="h-right">(raw(hist)) <span class="h-dur">(secs(s.duration_ms))</span></span>
                        <span class="chev">(chev)</span>
                    </summary>
                    <div class="h-body">scenario_body(view: view.clone(), index: item.index)</div>
                },
                Kind::Tape => {
                    let t: TapeRecord = view.run.tapes[item.index].clone();
                    let diff = view.diffs[item.index].as_ref().map(|d| d.differences);
                    let why = t.error.clone().or_else(|| t.expectations.iter().find(|e| !e.passed).map(|e| e.expectation.clone()));
                    <summary>
                        (cell)
                        <span class="h-name"><b>(t.name.clone())</b>
                            if let Some(w) = why { <span class="why">(w)</span> }
                            <span class="sub">(t.tape.clone())</span>
                        </span>
                        <span class="h-tags">
                            vk_badge(variant: VkBadgeVariant::Neutral, size: VkBadgeSize::Sm, "Tape")
                            tags(novelty: novelty, flaky: flaky, diff: diff)
                        </span>
                        <span class="h-right">(raw(hist)) <span class="h-dur">(secs(Some(t.duration_ms)))</span></span>
                        <span class="chev">(chev)</span>
                    </summary>
                    <div class="h-body">tape_body(view: view.clone(), index: item.index)</div>
                },
            }
        </details>
    })
}

#[component]
async fn tags(
    cx: &Cx,
    novelty: Option<Novelty>,
    flaky: bool,
    diff: Option<usize>,
) -> Result<impl View> {
    Ok(view! {
        match novelty {
            Some(Novelty::New) => vk_badge(variant: VkBadgeVariant::Danger, size: VkBadgeSize::Sm, "new"),
            Some(Novelty::Known) => vk_badge(variant: VkBadgeVariant::Muted, size: VkBadgeSize::Sm, "also failing on main"),
            None => "",
        }
        if flaky { vk_badge(variant: VkBadgeVariant::Warning, size: VkBadgeSize::Sm, "flaky") }
        match diff {
            Some(0) => vk_badge(variant: VkBadgeVariant::Success, size: VkBadgeSize::Sm, "same as main"),
            Some(n) => vk_badge(variant: VkBadgeVariant::Primary, size: VkBadgeSize::Sm, (format!("{n} difference{} from main", if n == 1 { "" } else { "s" }))),
            None => "",
        }
    })
}

fn keyword(kind: &str) -> &'static str {
    match kind {
        "Context" => "Given",
        "Action" => "When",
        "Outcome" => "Then",
        _ => "*",
    }
}

#[component]
async fn scenario_body(cx: &Cx, view: Arc<RunView>, index: usize) -> Result<impl View> {
    let s = view.run.scenarios[index].clone();
    let p = view.project.clone();
    let shots: Vec<ScreenEntry> = view
        .run
        .screens
        .iter()
        .filter(|e| e.scenario.as_deref() == Some(&s.name) || e.scenario_id.ends_with(&s.key))
        .cloned()
        .collect();
    let error = s.error.clone();
    Ok(view! {
        <h3>"Steps"</h3>
        <ol class="h-steps">
            for st in s.steps.clone() {
                let (class, mark, li) = match st.status.as_str() {
                    "PASSED" => ("s-ok", "check", ""),
                    "FAILED" | "AMBIGUOUS" | "UNDEFINED" => ("s-bad", "x", "failed"),
                    _ => ("s-skip", "minus", "skipped"),
                };
                <li class=(li)>
                    <span class=(class) title=(st.status.to_lowercase())>(raw(icon(mark)))</span>
                    <span class="kw">(keyword(&st.kind))</span>
                    <span class="txt">(st.text.clone())</span>
                    <span class="h-dur">(secs(st.duration_ms))</span>
                </li>
            }
        </ol>
        if let Some(e) = error {
            <h3>"Error"</h3>
            <pre class="h-err">(e)</pre>
        }
        if !shots.is_empty() {
            <h3>"Screens"</h3>
            <div class="h-shots">
                for sc in shots { shot(project: p.clone(), entry: sc) }
            </div>
        }
    })
}

#[component]
async fn tape_body(cx: &Cx, view: Arc<RunView>, index: usize) -> Result<impl View> {
    let t = view.run.tapes[index].clone();
    let p = view.project.clone();
    let cast_url = t.cast.as_ref().map(|h| format!("/p/{p}/media/{h}"));
    let poster = hunt_terminal::html::poster(&t.commands).map(|x| format!("{x:.2}"));
    let failed = hunt_terminal::html::failed_expectations(&t.commands, &t.expectations);
    let commands = hunt_terminal::html::commands_table(&t.commands, &t.expectations);
    let page_href = format!("{}/tapes/{index}", view.base());
    let diff = view.diffs[index].as_ref().map(|d| {
        (
            d.differences,
            d.baseline_run.clone(),
            short(&d.baseline_commit),
        )
    });
    let error = t.error.clone();
    Ok(view! {
        <div class="h-tape">
            if let Some(e) = error { <div class="h-callout"><pre>(e)</pre></div> }
            if let Some(url) = cast_url {
                <div class="h-player" data-cast-url=(url) data-poster=(poster)></div>
            } else {
                <p class="mu">"This Tape run has no Recording."</p>
            }
            <p class="h-actions" style="margin:12px 0 0">
                match diff {
                    Some((n, base_run, base_commit)) => {
                        vk_button(variant: if n > 0 { VkButtonVariant::Primary } else { VkButtonVariant::Secondary }, size: VkButtonSize::Sm,
                            <a href=(format!("{page_href}/compare{}", if n > 0 { "#diff" } else { "" }))>
                                (if n > 0 { format!("Compare with main ({n} difference{})", if n == 1 { "" } else { "s" }) } else { "Compare with main (same)".to_string() })
                            </a>
                        )
                        <span class="mu">"main run " <a href=(format!("/p/{p}/runs/{base_run}"))><code>(base_run.clone())</code></a> " at " <code>(base_commit)</code></span>
                    },
                    None => <span class="mu">"No Recording of this Tape on main yet to compare with."</span>,
                }
                vk_button(variant: VkButtonVariant::Ghost, size: VkButtonSize::Sm, <a href=(page_href.clone())>"Open on its own page"</a>)
            </p>
            if !failed.is_empty() {
                <h3>"Failed expectations"</h3>
                (raw(failed))
            }
            <h3>"Commands"</h3>
            (raw(commands))
        </div>
    })
}

#[component]
async fn shot(cx: &Cx, project: String, entry: ScreenEntry) -> Result<impl View> {
    let label = entry.key();
    let outcome = entry
        .outcome
        .clone()
        .unwrap_or_else(|| "no screenshot".into());
    let variant = match outcome.as_str() {
        "mismatch" => VkBadgeVariant::Danger,
        "updated" | "written" => VkBadgeVariant::Warning,
        "matched" => VkBadgeVariant::Success,
        _ => VkBadgeVariant::Muted,
    };
    Ok(view! {
        <figure class="h-shot">
            match entry.hash.clone() {
                Some(h) => <a href=(format!("/p/{project}/media/{h}"))><img loading="lazy" src=(format!("/p/{project}/media/{h}")) alt=(label.clone())></a>,
                None => <div class="h-noimg">"no screenshot"</div>,
            }
            <figcaption><span class="k">(label.clone())</span> vk_badge(variant: variant, size: VkBadgeSize::Sm, (outcome))</figcaption>
        </figure>
    })
}

/// A changed Snapshot in the diff viewer.
#[component]
async fn snapshot(cx: &Cx, view: Arc<RunView>, index: usize) -> Result<impl View> {
    let c = &view.changes[index];
    let p = view.project.clone();
    let media = |h: &str| format!("/p/{p}/media/{h}");
    let after = c.entry.hash.as_deref().map(media);
    let before = c.before.as_deref().map(media);
    let label = c.entry.key();
    let (word, variant) = match c.entry.outcome.as_deref() {
        Some("mismatch") => ("failing", VkBadgeVariant::Danger),
        Some("written") => ("new", VkBadgeVariant::Warning),
        _ => ("updated", VkBadgeVariant::Warning),
    };
    let scenario = c
        .entry
        .scenario
        .clone()
        .unwrap_or_else(|| c.entry.scenario_id.clone());
    let step = c.entry.step_text.clone();
    let both = before.is_some() && after.is_some();
    let options = r#"[{"label":"Side by side","value":"side"},{"label":"Swipe","value":"swipe"},{"label":"Onion skin","value":"onion"},{"label":"Pixels","value":"pixels"}]"#;
    Ok(view! {
        <div class="h-snap" id=(format!("snap{index}")) data-before=(before.clone()) data-after=(after.clone())>
            <div class="h-snap-head">
                <b>(label.clone())</b>
                vk_badge(variant: variant, size: VkBadgeSize::Sm, (word))
                <span class="sub">(scenario) if let Some(st) = step { " · " (st) }</span>
                if both {
                    <span class="h-modes">vk_segmented(attrs: attributes! { label="View" options=(options) value="side" })</span>
                }
            </div>
            <div class="h-stage">
                match (before, after) {
                    (Some(b), Some(a)) => {
                        <div data-mode-panel="side" class="h-pair">
                            <figure><figcaption>"Baseline, main"</figcaption><img loading="lazy" src=(b.clone()) alt=(format!("{label}, Baseline"))></figure>
                            <figure><figcaption>"This run"</figcaption><img loading="lazy" src=(a.clone()) alt=(format!("{label}, this run"))></figure>
                        </div>
                        <div data-mode-panel="swipe" hidden="">
                            <div class="h-stack"><img src=(b.clone()) alt="Baseline"><img src=(a.clone()) alt="This run"><span class="handle"></span></div>
                            <label class="h-slider">"Baseline" <input type="range" min="0" max="100" value="50" aria-label="Swipe position"> "This run"</label>
                        </div>
                        <div data-mode-panel="onion" hidden="">
                            <div class="h-stack"><img src=(b.clone()) alt="Baseline"><img src=(a.clone()) alt="This run"></div>
                            <label class="h-slider">"Baseline" <input type="range" min="0" max="100" value="50" aria-label="Opacity of this run"> "This run"</label>
                        </div>
                        <div data-mode-panel="pixels" hidden="">
                            <canvas aria-label="Pixels that differ, in red"></canvas>
                            <p class="h-diffstat">"Comparing…"</p>
                        </div>
                    },
                    (None, Some(a)) => {
                        <p class="h-note">"New Snapshot: main has no Baseline for this Screen yet."</p>
                        <div class="h-pair"><figure><img loading="lazy" src=(a) alt=(label.clone())></figure></div>
                    },
                    _ => <p class="h-note">"The image was not stored."</p>,
                }
            </div>
        </div>
    })
}

/* ---------- One Tape ---------- */

#[page("/p/{project}/runs/{run_id}/tapes/{tape}")]
pub async fn tape_page(cx: &Cx) -> Result<impl View> {
    let cookie = access(cx)?;
    let v = Arc::new(RunView::load(cx)?);
    let index = *tape(cx)?;
    let t = v.run.tapes.get(index).cloned().ok_or_not_found()?;
    let item = v.triage.get(Kind::Tape, index).cloned().ok_or_not_found()?;
    let (word, class) = if t.passed {
        ("Passed", "word v-passed")
    } else {
        ("Failed", "word v-failed")
    };
    let diff = v.diffs[index].as_ref().map(|d| d.differences);
    let back = v.base();
    Ok(view! {
        (cookie)
        <div class="h-head">
            <div>
                <h1 class="h-verdict"><span class=(class)>(word)</span><span>(t.name.clone())</span></h1>
                <p class="h-meta">(raw(icon("terminal"))) <code>(t.tape.clone())</code>
                    <span>"in run " <a href=(back.clone())><code>(v.run.id.clone())</code></a></span>
                    <span class="h-branch">(v.run.branch.clone())</span>
                    <span>(secs(Some(t.duration_ms)))</span>
                    tags(novelty: item.novelty, flaky: item.flaky, diff: diff)
                </p>
            </div>
        </div>
        <section class="h-section">tape_body(view: v.clone(), index: index)</section>
        <script src=(hunt_terminal::html::PLAYER_JS)></script>
    })
}

#[page("/p/{project}/runs/{run_id}/tapes/{tape}/compare")]
pub async fn tape_compare_page(cx: &Cx) -> Result<impl View> {
    let cookie = access(cx)?;
    let v = RunView::load(cx)?;
    let index = *tape(cx)?;
    let t = v.run.tapes.get(index).ok_or_not_found()?;
    let d = v
        .diffs
        .get(index)
        .and_then(Option::as_ref)
        .ok_or_not_found()?;
    let before = format!("main · {}", short(&d.baseline_commit));
    let after = format!("{} · {}", v.run.branch, short(&v.run.commit));
    let sub = format!(
        r#"<span>{} {}</span><a href="{}/tapes/{index}">back to the Tape</a>"#,
        icon("terminal"),
        hunt_view::esc(&t.name),
        hunt_view::esc(&v.base())
    );
    let (body, script) =
        hunt_terminal::html::comparison_parts(&d.comparison, (&before, &after), None, &sub)
            .map_err(|e| topcoat::Error::from(std::io::Error::other(e.to_string())))?;
    Ok(view! {
        (cookie)
        (raw(body))
        <script src=(hunt_terminal::html::PLAYER_JS)></script>
        (raw(script))
    })
}

/* ---------- Experience Map ---------- */

#[page("/p/{project}/map")]
pub async fn map_page(cx: &Cx) -> Result<impl View> {
    let cookie = access(cx)?;
    let s = state(cx);
    let p = project(cx).to_string();
    let q = query(cx);
    let m: ExperienceMap = crate::build_map(s, &p, &q);
    let shown_runs: Vec<String> = m.runs.iter().take(5).cloned().collect();
    let coverage_from = m.coverage_from.clone();
    let screens = m.screens.clone();
    let edges = m.edges.clone();
    let n_runs = m.runs.len();
    let branch = m.branch.clone();
    Ok(view! {
        (cookie)
        <div class="h-head">
            <div>
                <h1 class="h-verdict"><span>"Experience Map"</span></h1>
                <p class="h-meta">
                    <span>"Built from " <b>(n_runs)</b> " run(s) on " <span class="h-branch">(branch.clone())</span></span>
                    <span>"newest: "
                        for r in shown_runs { <a href=(format!("/p/{p}/runs/{r}"))><code>(r.clone())</code></a> " " }
                    </span>
                </p>
                <p class="h-lead" style="margin-top:8px">
                    match coverage_from {
                        Some(r) => { "Function Coverage is from the Mapping Run " <code>(r)</code> "." },
                        None => "No Mapping Run has been uploaded, so there is no Function Coverage.",
                    }
                </p>
            </div>
        </div>
        if screens.is_empty() {
            vk_empty(attrs: attributes! { title="The map is empty" description="No run on this branch has declared a Screen yet. Steps declare them with ctx.screen(name, state)." })
        } else {
            <nav class="h-toc" aria-label="Screens">
                for sc in screens.clone() {
                    vk_button(variant: VkButtonVariant::Ghost, size: VkButtonSize::Sm, <a href=(format!("#{}", sc.name))>(sc.name.clone())</a>)
                }
            </nav>
            for sc in screens {
                <section class="h-section" id=(sc.name.clone())>
                    <h2>(sc.name.clone()) <span class="n">(sc.states.len()) " state(s)"</span></h2>
                    <div class="h-states">
                        for st in sc.states {
                            let mark = match st.status { Status::Passed => Mark::Passed, Status::Failed => Mark::NewFailure, Status::Unknown => Mark::None };
                            <article class="h-state">
                                match st.screenshot.clone() {
                                    Some(h) => <img loading="lazy" src=(format!("/p/{p}/media/{h}")) alt=(st.key.clone())>,
                                    None => <div class="h-noimg">"no screenshot"</div>,
                                }
                                <div class="info">
                                    <b>(raw(hunt_view::cell(mark, mark.label(), None))) (st.state.clone().unwrap_or_else(|| "default".into()))</b>
                                    <span>(st.scenarios.join(", "))</span>
                                    <span>"run " <a href=(format!("/p/{p}/runs/{}", st.run))><code>(st.run.clone())</code></a> " · " (date(st.seen_at_ms))</span>
                                    if let Some(c) = st.coverage.as_ref() { <span>"Function Coverage: " (coverage_label(c))</span> }
                                </div>
                            </article>
                        }
                    </div>
                </section>
            }
        }
        if !edges.is_empty() {
            <section class="h-section" id="paths">
                <h2>"Paths" <span class="n">(edges.len())</span></h2>
                vk_table(hover: true, stack_sm: true,
                    <table>
                        <thead><tr><th>"From"</th><th>"To"</th><th>"Step"</th><th class="num">"Runs"</th><th>"Result"</th><th>"Coverage"</th></tr></thead>
                        <tbody>
                            for e in edges {
                                let mark = match e.status { Status::Passed => Mark::Passed, Status::Failed => Mark::NewFailure, Status::Unknown => Mark::None };
                                <tr>
                                    <td>(e.from.clone())</td><td>(e.to.clone())</td><td>(e.label.clone())</td><td class="num">(e.runs)</td>
                                    <td>(raw(hunt_view::cell(mark, mark.label(), None))) (mark.label())</td>
                                    <td class="mu">(e.coverage.as_ref().map(coverage_label).unwrap_or_default())</td>
                                </tr>
                            }
                        </tbody>
                    </table>
                )
            </section>
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_dates_in_utc() {
        assert_eq!(date(0), "1970-01-01 00:00 UTC");
        assert_eq!(date(1_796_252_400_000), "2026-12-02 23:00 UTC");
        assert_eq!(
            date(951_782_400_000 + 3_600_000 * 5 + 60_000 * 7),
            "2000-02-29 05:07 UTC"
        );
    }

    #[test]
    fn decodes_queries() {
        assert_eq!(decode("feat%2Fx+y").as_deref(), Some("feat/x y"));
        assert_eq!(encode("feat/x y"), "feat%2Fx%20y");
    }
}
