//! Self-contained pages that play Recordings with asciinema-player: one Tape
//! run with its commands and expectations, or two Recordings side by side.
//! The casts are inlined, so the pages work from `file://` and as CI artifacts.

use std::fmt::Write;
use std::path::Path;

use anyhow::{Context, Result};

use crate::align::{self, Comparison, Status};
use crate::record::TapeRun;

/// asciinema-player from jsDelivr, pinned.
const PLAYER_JS: &str =
    "https://cdn.jsdelivr.net/npm/asciinema-player@3.10.0/dist/bundle/asciinema-player.min.js";
const PLAYER_CSS: &str =
    "https://cdn.jsdelivr.net/npm/asciinema-player@3.10.0/dist/bundle/asciinema-player.css";

const STYLE: &str = r#"
:root { --bg:#fbfaf8; --fg:#1d1c1a; --muted:#6b675f; --line:#e4e0d8; --panel:#fff; --ok:#1f7a3d; --bad:#b42318; --warn:#9a6700; --accent:#3d5afe; }
@media (prefers-color-scheme: dark) { :root { --bg:#151412; --fg:#ece9e3; --muted:#9c978d; --line:#2e2b27; --panel:#1d1b19; --ok:#5cc982; --bad:#ff7b72; --warn:#e3b341; --accent:#8c9eff; } }
* { box-sizing:border-box }
body { margin:0; background:var(--bg); color:var(--fg); font:15px/1.5 system-ui, sans-serif }
main { max-width:1400px; margin:0 auto; padding:24px 16px 64px }
h1 { font-size:20px; margin:0 0 4px } h2 { font-size:15px; margin:28px 0 8px }
.sub { color:var(--muted); margin:0 0 16px }
code, pre, .mono { font-family: ui-monospace, SFMono-Regular, Menlo, monospace; font-size:13px }
pre { margin:0; white-space:pre-wrap; word-break:break-word }
.ok { color:var(--ok) } .bad { color:var(--bad) } .warn { color:var(--warn) } .muted { color:var(--muted) }
.badge { display:inline-block; padding:1px 8px; border-radius:999px; font-size:12px; font-weight:600; border:1px solid currentColor }
table { width:100%; border-collapse:collapse; background:var(--panel); border:1px solid var(--line); border-radius:8px; overflow:hidden }
th, td { text-align:left; padding:6px 10px; border-top:1px solid var(--line); vertical-align:top }
th { font-weight:600; color:var(--muted); font-size:12px; border-top:0 }
tr.jump { cursor:pointer } tr.jump:hover td { background:color-mix(in srgb, var(--accent) 8%, transparent) }
tr.hidden td { color:var(--muted) }
button { font:inherit; padding:4px 12px; border-radius:6px; border:1px solid var(--line); background:var(--panel); color:var(--fg); cursor:pointer }
button:hover { border-color:var(--accent) }
.error { border:1px solid var(--bad); color:var(--bad); border-radius:8px; padding:10px 12px; margin:12px 0 }
details summary { cursor:pointer; color:var(--muted) }
.diff .add { color:var(--ok) } .diff .del { color:var(--bad) }
.grid { display:grid; grid-template-columns:1fr 1fr; gap:16px }
@media (max-width: 900px) { .grid { grid-template-columns:1fr } }
.label { font-weight:600; margin-bottom:6px }
.bar { position:sticky; top:0; z-index:5; display:flex; flex-wrap:wrap; gap:8px; align-items:center; padding:10px 0; background:var(--bg) }
.track { position:relative; flex:1; min-width:200px; height:28px }
.track input { width:100%; margin:0; position:absolute; top:6px }
.tick { position:absolute; top:0; width:2px; height:8px; background:var(--muted) }
.tick.diff { background:var(--bad); height:10px }
.media video, .media img { max-width:100%; border-radius:8px; border:1px solid var(--line) }
textarea { width:100%; font:13px ui-monospace, monospace; background:var(--panel); color:var(--fg); border:1px solid var(--line); border-radius:6px; padding:8px }
"#;

fn lines(text: &str) -> String {
    match text.lines().count() {
        1 => "1 line".into(),
        n => format!("{n} lines"),
    }
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// A JS string literal safe inside `<script>`.
fn js_string(s: &str) -> Result<String> {
    Ok(serde_json::to_string(s)?.replace("</", "<\\/"))
}

fn secs(t: Option<f64>) -> String {
    t.map(|t| format!("{t:.2} s")).unwrap_or_else(|| "—".into())
}

fn exit(e: Option<i32>) -> String {
    match e {
        Some(0) => "<span class=ok>0</span>".into(),
        Some(n) => format!("<span class=bad>{n}</span>"),
        None => "<span class=muted>—</span>".into(),
    }
}

fn head(title: &str) -> String {
    format!(
        "<!doctype html><html lang=en><head><meta charset=utf-8><meta name=viewport content=\"width=device-width, initial-scale=1\">\
         <title>{}</title><link rel=stylesheet href=\"{PLAYER_CSS}\"><style>{STYLE}</style></head><body><main>",
        esc(title)
    )
}

/// The page of one Tape run.
pub fn recording(run: &TapeRun) -> Result<String> {
    let cast = match &run.cast {
        Some(p) => {
            std::fs::read_to_string(p).with_context(|| format!("cannot read {}", p.display()))?
        }
        None => String::new(),
    };
    let mut h = head(&format!("{} · Hunt Tape", run.name));
    let status = if run.passed {
        "<span class='badge ok'>passed</span>"
    } else {
        "<span class='badge bad'>failed</span>"
    };
    let _ = write!(
        h,
        "<h1>{} {status}</h1><p class=sub><code>{}</code> · {:.1} s</p>",
        esc(&run.name),
        esc(&run.tape.display().to_string()),
        run.duration_ms / 1000.0
    );
    if let Some(e) = &run.error {
        let _ = write!(h, "<div class=error><pre>{}</pre></div>", esc(e));
    }
    h.push_str("<div id=player></div>");

    let failed: Vec<_> = run.expectations.iter().filter(|e| !e.passed).collect();
    if !failed.is_empty() {
        h.push_str("<h2>Failed expectations</h2><table><tr><th>Expectation</th><th>Command</th><th>Found</th><th></th></tr>");
        for e in failed {
            let cmd = run
                .commands
                .get(e.command)
                .map(|c| c.command.as_str())
                .unwrap_or("");
            let _ = write!(
                h,
                "<tr><td><code>{}</code><br><span class=muted>{}</span></td><td><code>{}</code></td><td><pre>{}</pre></td><td>{}</td></tr>",
                esc(&e.expectation),
                esc(&e.at),
                esc(cmd),
                esc(e.message.as_deref().unwrap_or("")),
                e.time
                    .map(|t| format!("<button onclick='jump({t})'>Jump</button>"))
                    .unwrap_or_default()
            );
        }
        h.push_str("</table>");
    }

    h.push_str("<h2>Commands</h2><table><tr><th>#</th><th>Command</th><th>Exit</th><th>Took</th><th>Expectations</th><th>Output</th></tr>");
    for c in &run.commands {
        let checks: Vec<String> = run
            .expectations
            .iter()
            .filter(|e| e.command == c.index)
            .map(|e| {
                format!(
                    "<div class={}>{} <code>{}</code></div>",
                    if e.passed { "ok" } else { "bad" },
                    if e.passed { "✓" } else { "✗" },
                    esc(&e.expectation)
                )
            })
            .collect();
        let output = c.output.as_deref().unwrap_or("");
        let output = if output.is_empty() {
            "<span class=muted>(none)</span>".to_string()
        } else {
            format!(
                "<details><summary>{}</summary><pre>{}</pre></details>",
                lines(output),
                esc(output)
            )
        };
        let _ = write!(
            h,
            "<tr class='jump{}' onclick='jump({})'><td>{}</td><td><code>{}</code>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
            if c.hidden { " hidden" } else { "" },
            c.at.unwrap_or(0.0),
            c.index + 1,
            esc(&c.command),
            if c.hidden {
                " <span class=muted>(hidden)</span>"
            } else {
                ""
            },
            exit(c.exit),
            secs(c.duration),
            checks.join(""),
            output
        );
    }
    h.push_str("</table>");

    // The videos VHS rendered, and how to embed them.
    let mut media = String::new();
    let mut embed = String::new();
    for o in &run.outputs {
        let Some(name) = o.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        match o.extension().and_then(|e| e.to_str()) {
            Some("mp4" | "webm") => {
                let _ = write!(
                    media,
                    "<video src=\"{0}\" controls muted playsinline></video><p><a href=\"{0}\">{0}</a></p>",
                    esc(name)
                );
                let _ = writeln!(
                    embed,
                    "<video src=\"{name}\" controls muted playsinline></video>"
                );
                let _ = writeln!(embed, "![{}]({name})", run.name);
            }
            Some("gif") => {
                let _ = write!(
                    media,
                    "<img src=\"{0}\" alt=\"{1}\"><p><a href=\"{0}\">{0}</a></p>",
                    esc(name),
                    esc(&run.name)
                );
                let _ = writeln!(embed, "![{}]({name})", run.name);
            }
            _ => {
                let _ = write!(media, "<p><a href=\"{0}\">{0}</a></p>", esc(name));
            }
        }
    }
    if let Some(c) = run
        .cast
        .as_ref()
        .and_then(|c| c.file_name())
        .and_then(|n| n.to_str())
    {
        let _ = write!(
            media,
            "<p>Recording: <a href=\"{0}\">{0}</a> (<code>asciinema play {0}</code>)</p>",
            esc(c)
        );
        let _ = write!(
            embed,
            "<div id=\"cast\"></div>\n<link rel=\"stylesheet\" href=\"{PLAYER_CSS}\">\n<script src=\"{PLAYER_JS}\"></script>\n<script>AsciinemaPlayer.create(\"{c}\", document.getElementById(\"cast\"));</script>\n"
        );
    }
    if !media.is_empty() {
        let _ = write!(h, "<h2>Videos and files</h2><div class=media>{media}</div>");
    }
    if !embed.is_empty() {
        let _ = write!(
            h,
            "<h2>Embed</h2><textarea rows=8 readonly>{}</textarea>",
            esc(&embed)
        );
    }

    let _ = write!(
        h,
        r#"</main><script src="{PLAYER_JS}"></script><script>
const cast = {cast};
const player = cast ? AsciinemaPlayer.create({{ data: cast }}, document.getElementById('player'), {{ fit: 'width', preload: true, terminalFontSize: '14px', poster: 'npt:' + {end:.2} }}) : null;
async function jump(t) {{
  if (!player) return;
  await player.seek(Math.max(0, t - 0.5));
  document.getElementById('player').scrollIntoView({{ behavior: 'smooth', block: 'center' }});
}}
const m = location.hash.match(/^#t=([\d.]+)/);
if (m) jump(parseFloat(m[1]) + 0.5);
</script></body></html>"#,
        cast = js_string(&cast)?,
        end = crate::Cast::parse(&cast)
            .map(|c| c.duration())
            .unwrap_or(0.0),
    );
    Ok(h)
}

/// The side-by-side page of two Recordings, aligned by [`align::compare`].
pub fn comparison(c: &Comparison, labels: (&str, &str), video: Option<&Path>) -> Result<String> {
    let differences = c.differences();
    let mut h = head(&format!("{} vs {} · Hunt", labels.0, labels.1));
    let summary = if differences.is_empty() {
        "<span class='badge ok'>no differences</span>".to_string()
    } else {
        format!(
            "<span class='badge bad'>{} difference{}</span>",
            differences.len(),
            if differences.len() == 1 { "" } else { "s" }
        )
    };
    let _ = write!(
        h,
        "<h1>{} vs {} {summary}</h1><p class=sub>Paired commands start together: where one side was quicker it waits for the other. Keys: space plays, n / p jump to the next / previous difference.</p>",
        esc(labels.0),
        esc(labels.1)
    );
    let ticks: String = c
        .rows
        .iter()
        .map(|r| {
            let t = r.diverges_at.unwrap_or(r.at);
            format!(
                "<span class='tick{}' style='left:{:.3}%' title='{}'></span>",
                if r.status == Status::Same {
                    ""
                } else {
                    " diff"
                },
                if c.duration > 0.0 {
                    t / c.duration * 100.0
                } else {
                    0.0
                },
                esc(&r.command)
            )
        })
        .collect();
    let _ = write!(
        h,
        "<div class=bar><button id=prev title='Previous difference (p)'>◀ difference</button><button id=play>▶ Play</button><button id=next title='Next difference (n)'>difference ▶</button>\
         <div class=track>{ticks}<input id=seek type=range min=0 max={:.3} step=0.01 value=0></div><span id=clock class=mono>0.0 / {:.1} s</span></div>",
        c.duration, c.duration
    );
    let _ = write!(
        h,
        "<div class=grid><div><div class=label>{}</div><div id=before></div></div><div><div class=label>{}</div><div id=after></div></div></div>",
        esc(labels.0),
        esc(labels.1)
    );
    if let Some(v) = video.and_then(|v| v.file_name()).and_then(|n| n.to_str()) {
        let _ = write!(
            h,
            "<p>Side-by-side video: <a href=\"{0}\">{0}</a></p>",
            esc(v)
        );
    }

    let _ = write!(
        h,
        "<h2>Commands</h2><table><tr><th></th><th>Command</th><th>{0} exit</th><th>{0} took</th><th>{1} exit</th><th>{1} took</th><th>Output</th></tr>",
        esc(labels.0),
        esc(labels.1)
    );
    for r in &c.rows {
        let mark = match r.status {
            Status::Same => "<span class=ok>=</span>",
            Status::Different => "<span class=bad>≠</span>",
            Status::OnlyBefore => "<span class=warn>−</span>",
            Status::OnlyAfter => "<span class=warn>+</span>",
        };
        let side = |s: &Option<crate::cast::Recorded>| match s {
            Some(s) => (exit(s.exit), secs(s.duration())),
            None => (
                "<span class=muted>not run</span>".to_string(),
                String::new(),
            ),
        };
        let (ae, ad) = side(&r.before);
        let (be, bd) = side(&r.after);
        let output = match (&r.before, &r.after) {
            (Some(a), Some(b)) if a.output != b.output => {
                let mut d =
                    String::from("<details open><summary>differs</summary><pre class=diff>");
                for (k, line) in align::diff_lines(&a.output, &b.output) {
                    let class = match k {
                        '+' => "add",
                        '-' => "del",
                        _ => "",
                    };
                    let _ = writeln!(d, "<span class='{class}'>{k} {}</span>", esc(line));
                }
                d.push_str("</pre></details>");
                d
            }
            (Some(a), _) | (None, Some(a)) if !a.output.is_empty() => {
                format!(
                    "<details><summary>{}</summary><pre>{}</pre></details>",
                    lines(&a.output),
                    esc(&a.output)
                )
            }
            _ => "<span class=muted>(none)</span>".into(),
        };
        let _ = write!(
            h,
            "<tr class=jump onclick='go({})'><td>{mark}</td><td><code>{}</code></td><td>{ae}</td><td>{ad}</td><td>{be}</td><td>{bd}</td><td>{output}</td></tr>",
            r.diverges_at.unwrap_or(r.at),
            esc(&r.command)
        );
    }
    h.push_str("</table>");

    let diffs = serde_json::to_string(&differences)?;
    let _ = write!(
        h,
        r#"</main><script src="{PLAYER_JS}"></script><script>
const opts = {{ fit: 'width', preload: true, controls: false, terminalFontSize: '13px', poster: 'npt:' + {poster:.2} }};
const A = AsciinemaPlayer.create({{ data: {before} }}, document.getElementById('before'), opts);
const B = AsciinemaPlayer.create({{ data: {after} }}, document.getElementById('after'), opts);
const diffs = {diffs};
const seekEl = document.getElementById('seek'), clock = document.getElementById('clock'), playBtn = document.getElementById('play');
let playing = false, now = 0;
const time = async (p) => Number(await p.getCurrentTime()) || 0;
async function seek(t) {{
  now = Math.max(0, Math.min(t, {duration}));
  await Promise.all([A.seek(now), B.seek(now)]);
  show(now);
}}
function show(t) {{ seekEl.value = t; clock.textContent = t.toFixed(1) + ' / {duration:.1} s'; }}
async function play() {{ playing = true; playBtn.textContent = '❚❚ Pause'; await Promise.all([A.play(), B.play()]); }}
async function pause() {{ playing = false; playBtn.textContent = '▶ Play'; await Promise.all([A.pause(), B.pause()]); }}
// Stop just after the moment, so both sides show it.
async function go(t) {{ await pause(); await seek(t + 0.02); }}
async function step(dir) {{
  const t = Number(seekEl.value);
  const next = dir > 0 ? diffs.find(d => d > t + 0.1) : [...diffs].reverse().find(d => d < t - 0.1);
  if (next !== undefined) await go(next);
}}
playBtn.onclick = () => playing ? pause() : play();
document.getElementById('next').onclick = () => step(1);
document.getElementById('prev').onclick = () => step(-1);
seekEl.oninput = () => seek(Number(seekEl.value));
A.addEventListener('ended', () => {{ playing = false; playBtn.textContent = '▶ Play'; }});
document.addEventListener('keydown', e => {{
  if (e.target.tagName === 'INPUT' && e.target.type !== 'range') return;
  if (e.key === 'n') step(1); else if (e.key === 'p') step(-1);
  else if (e.key === ' ') {{ e.preventDefault(); playing ? pause() : play(); }}
}});
// Keep the two players in step while playing.
setInterval(async () => {{
  if (!playing) return;
  const [a, b] = await Promise.all([time(A), time(B)]);
  if (Math.abs(a - b) > 0.15) await B.seek(a);
  show(a);
}}, 200);
if (location.hash === '#diff' && diffs.length) setTimeout(() => go(diffs[0]), 300);
</script></body></html>"#,
        before = js_string(&c.before.to_v2())?,
        after = js_string(&c.after.to_v2())?,
        duration = c.duration,
        // Open on the first difference, else on the end.
        poster = differences.first().copied().unwrap_or(c.duration),
    );
    Ok(h)
}
