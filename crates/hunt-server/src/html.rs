//! Server-rendered pages. No scripts, no build step.

use crate::map::{ExperienceMap, coverage_label};
use crate::model::{RunRecord, Status};

pub fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

const CSS: &str = r#"
:root{--bg:#fff;--fg:#1f2937;--muted:#5b6270;--card:#f4f5f7;--line:#dde0e5;--ok:#1a7f37;--bad:#c62828;--warn:#b45309;--link:#1d4ed8}
@media (prefers-color-scheme:dark){:root{--bg:#111418;--fg:#e5e7eb;--muted:#9aa3b2;--card:#1a1f26;--line:#2d343e;--ok:#4ade80;--bad:#f87171;--warn:#fbbf24;--link:#7aa7ff}}
*{box-sizing:border-box}
body{margin:0;background:var(--bg);color:var(--fg);font:15px/1.5 system-ui,sans-serif}
main{max-width:1100px;margin:0 auto;padding:24px 16px 64px}
a{color:var(--link)} h1{font-size:24px;margin:0 0 4px} h2{font-size:18px;margin:32px 0 12px}
.muted{color:var(--muted)} nav{margin:8px 0 24px;display:flex;gap:16px}
.badge{display:inline-block;padding:0 8px;border-radius:10px;font-size:12px;font-weight:700;color:#fff;background:var(--muted)}
.passed{background:var(--ok)}.failed{background:var(--bad)}
.cards{display:grid;grid-template-columns:repeat(auto-fill,minmax(300px,1fr));gap:12px}
.card{background:var(--card);border:1px solid var(--line);border-radius:8px;padding:12px}
.card img{width:100%;height:auto;border:1px solid var(--line);background:#fff;display:block;margin:8px 0}
.card h3{margin:0;font-size:15px}
.card video{width:100%;height:auto;border:1px solid var(--line);background:#000;display:block;margin:8px 0}
.videos{grid-template-columns:repeat(auto-fill,minmax(min(100%,460px),1fr))}
table{border-collapse:collapse;width:100%} th,td{text-align:left;padding:6px 10px;border-bottom:1px solid var(--line);vertical-align:top}
th{font-size:12px;color:var(--muted);text-transform:uppercase}
code{font:13px ui-monospace,monospace}
"#;

fn page(title: &str, project: &str, body: &str) -> String {
    format!(
        r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>{t}</title><style>{CSS}</style></head><body><main>
<h1>{t}</h1>
<nav><a href="/p/{p}/">Runs</a><a href="/p/{p}/map">Experience Map</a></nav>
{body}
</main></body></html>"#,
        t = esc(title),
        p = esc(project)
    )
}

fn badge(s: Status) -> String {
    let (class, text) = match s {
        Status::Passed => ("passed", "passed"),
        Status::Failed => ("failed", "failed"),
        Status::Unknown => ("", "no result"),
    };
    format!(r#"<span class="badge {class}">{text}</span>"#)
}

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
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02} UTC", rem / 3600, rem % 3600 / 60)
}

pub fn project(project: &str, runs: &[std::sync::Arc<RunRecord>]) -> String {
    let mut rows = String::new();
    for r in runs.iter().take(100) {
        let t = r.totals();
        rows += &format!(
            r#"<tr><td><a href="/p/{p}/runs/{id}"><code>{id}</code></a></td><td>{branch}</td><td><code>{commit}</code></td><td>{status}</td><td>{sc}</td><td>{screens}</td><td class="muted">{when}</td></tr>"#,
            p = esc(project),
            id = esc(&r.id),
            branch = esc(&r.branch),
            commit = esc(&r.commit.chars().take(10).collect::<String>()),
            status = badge(r.status()),
            sc = if r.has_messages { format!("{}/{}", t.passed, t.scenarios) } else { "-".into() },
            screens = t.screens,
            when = date(r.uploaded_at_ms),
        );
    }
    let table = if runs.is_empty() {
        r#"<p class="muted">No runs yet. Upload one with <code>hunt upload</code>.</p>"#.to_string()
    } else {
        format!("<table><tr><th>Run<th>Branch<th>Commit<th>Result<th>Scenarios passed<th>Screens<th>Uploaded</tr>{rows}</table>")
    };
    page(&format!("{project}: runs"), project, &table)
}

/// `has_video` says whether a video is still stored; they expire.
pub fn run(project: &str, r: &RunRecord, has_video: impl Fn(&str) -> bool) -> String {
    let p = esc(project);
    let id = esc(&r.id);
    let mut body = format!(
        r#"<p>{status} on <b>{branch}</b> at <code>{commit}</code>, uploaded {when}.</p>
<p class="muted">Embed in a merge request: <code>![Run Overview](/p/{p}/runs/{id}/overview.svg)</code> (use the full URL). PNG: <code>overview.png</code>.</p>
<p><img src="/p/{p}/runs/{id}/overview.svg" alt="Run Overview" style="max-width:100%;border:1px solid var(--line)"></p>"#,
        status = badge(r.status()),
        branch = esc(&r.branch),
        commit = esc(&r.commit),
        when = date(r.uploaded_at_ms),
    );
    if !r.scenarios.is_empty() {
        body += "<h2>Scenarios</h2><table><tr><th>Scenario<th>Result<th>Detail</tr>";
        for s in &r.scenarios {
            body += &format!("<tr><td>{}</td><td>{}</td><td class=\"muted\">{}</td></tr>", esc(&s.name), badge(s.status), esc(s.error.as_deref().unwrap_or("")));
        }
        body += "</table>";
    }
    if !r.videos.is_empty() {
        body += "<h2>Scenario Videos</h2><div class=\"cards videos\">";
        for v in &r.videos {
            let player = if has_video(&v.hash) {
                format!(r#"<video controls muted playsinline preload="metadata" src="/p/{p}/videos/{}"></video>"#, esc(&v.hash))
            } else {
                r#"<p class="muted">This video has expired.</p>"#.into()
            };
            body += &format!(
                r#"<div class="card"><h3>{} {}</h3>{player}</div>"#,
                esc(v.scenario.as_deref().unwrap_or(&v.scenario_id)),
                badge(v.status),
            );
        }
        body += "</div>";
    }
    if !r.screens.is_empty() {
        body += "<h2>Screens reached</h2><div class=\"cards\">";
        for s in &r.screens {
            body += &format!(
                r#"<div class="card"><h3>{}</h3><span class="muted">{} · {}</span>{}</div>"#,
                esc(&s.key()),
                esc(s.scenario.as_deref().unwrap_or(&s.scenario_id)),
                esc(s.outcome.as_deref().unwrap_or("no screenshot")),
                s.hash.as_ref().map(|h| format!(r#"<img loading="lazy" src="/p/{p}/media/{h}" alt="{}">"#, esc(&s.key()))).unwrap_or_default(),
            );
        }
        body += "</div>";
    }
    page(&format!("Run {}", r.id), project, &body)
}

pub fn map(m: &ExperienceMap) -> String {
    let p = esc(&m.project);
    let mut body = format!(
        r#"<p class="muted">Built from {} run(s) on <b>{}</b>, newest first: {}. The Baseline is what main has.{}</p>"#,
        m.runs.len(),
        esc(&m.branch),
        m.runs.iter().take(5).map(|r| format!(r#"<a href="/p/{p}/runs/{r}"><code>{r}</code></a>"#, r = esc(r))).collect::<Vec<_>>().join(", "),
        match &m.coverage_from {
            Some(r) => format!(" Function Coverage is from the Mapping Run <code>{}</code>.", esc(r)),
            None => " No Mapping Run has been uploaded, so there is no Function Coverage.".into(),
        }
    );
    if m.screens.is_empty() {
        body += r#"<p>The map is empty: no run on this branch has declared a Screen yet.</p>"#;
    }
    for s in &m.screens {
        body += &format!(r#"<h2 id="{}">{}</h2><div class="cards">"#, esc(&s.name), esc(&s.name));
        for st in &s.states {
            body += &format!(
                r#"<div class="card"><h3>{} {}</h3>{}<span class="muted">{}</span><br><span class="muted">run <a href="/p/{p}/runs/{run}"><code>{run}</code></a> · {when}</span>{cov}</div>"#,
                esc(st.state.as_deref().unwrap_or("default")),
                badge(st.status),
                st.screenshot.as_ref().map(|h| format!(r#"<img loading="lazy" src="/p/{p}/media/{h}" alt="{}">"#, esc(&st.key))).unwrap_or_else(|| r#"<p class="muted">no screenshot</p>"#.into()),
                esc(&st.scenarios.join(", ")),
                run = esc(&st.run),
                when = date(st.seen_at_ms),
                cov = st.coverage.as_ref().map(|c| format!(r#"<br><span class="muted">Function Coverage: {}</span>"#, esc(&coverage_label(c)))).unwrap_or_default(),
            );
        }
        body += "</div>";
    }
    if !m.edges.is_empty() {
        body += "<h2>Paths</h2><table><tr><th>From<th>To<th>Step<th>Runs<th>Result<th>Coverage</tr>";
        for e in &m.edges {
            body += &format!(
                "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td class=\"muted\">{}</td></tr>",
                esc(&e.from),
                esc(&e.to),
                esc(&e.label),
                e.runs,
                badge(e.status),
                esc(&e.coverage.as_ref().map(coverage_label).unwrap_or_default()),
            );
        }
        body += "</table>";
    }
    page(&format!("{}: Experience Map", m.project), &m.project, &body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_dates_in_utc() {
        assert_eq!(date(0), "1970-01-01 00:00 UTC");
        assert_eq!(date(1_796_252_400_000), "2026-12-02 23:00 UTC");
        assert_eq!(date(951_782_400_000 + 3_600_000 * 5 + 60_000 * 7), "2000-02-29 05:07 UTC");
    }

    #[test]
    fn escapes_html() {
        assert_eq!(esc(r#"<a href="x">&'"#), "&lt;a href=&quot;x&quot;&gt;&amp;&#39;");
    }
}
