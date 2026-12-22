//! Pages that play Recordings with asciinema-player: one Tape run with its
//! commands and expectations, or two Recordings side by side. They use the
//! Hunt viewer's look (`hunt-view`). The local pages inline their casts, so
//! they work from `file://` and as CI artifacts; the hosted viewer reuses the
//! same pieces with casts it serves itself.

use std::fmt::Write;
use std::path::Path;

use anyhow::{Context, Result};
use hunt_view::{esc, icon, standalone_page};

use crate::align::{self, Comparison, Status};
use crate::record::{CommandResult, ExpectationResult, TapeRun};

/// asciinema-player from jsDelivr, pinned.
pub const PLAYER_JS: &str =
    "https://cdn.jsdelivr.net/npm/asciinema-player@3.10.0/dist/bundle/asciinema-player.min.js";
pub const PLAYER_CSS: &str =
    "https://cdn.jsdelivr.net/npm/asciinema-player@3.10.0/dist/bundle/asciinema-player.css";

/// What a page that plays Recordings adds to `<head>` and to the end of
/// `<body>`: asciinema-player's stylesheet and script. Hunt's script makes
/// the players (`.h-tape` > `.h-player`).
pub fn player_head() -> String {
    format!(r#"<link rel="stylesheet" href="{PLAYER_CSS}">"#)
}

pub fn player_tail() -> String {
    format!(r#"<script src="{PLAYER_JS}"></script>"#)
}

fn lines(text: &str) -> String {
    match text.lines().count() {
        1 => "1 line".into(),
        n => format!("{n} lines"),
    }
}

/// A JS/JSON string literal safe inside `<script>`.
pub fn js_string(s: &str) -> Result<String> {
    Ok(serde_json::to_string(s)?.replace("</", "<\\/"))
}

/// Seconds as the pages show them.
pub fn secs(t: Option<f64>) -> String {
    match t {
        Some(t) if t < 10.0 => format!("{t:.2} s"),
        Some(t) => format!("{t:.1} s"),
        None => "—".into(),
    }
}

fn exit(e: Option<i32>) -> String {
    match e {
        Some(0) => "<span class=ok>0</span>".into(),
        Some(n) => format!("<span class=bad>{n}</span>"),
        None => "<span class=mu>—</span>".into(),
    }
}

/// The commands of a Tape run with their exit statuses, durations,
/// expectations and output. Rows with a start time seek the player.
pub fn commands_table(commands: &[CommandResult], expectations: &[ExpectationResult]) -> String {
    let mut h = String::from(
        r#"<vk-table hover><table><thead><tr><th class="num">#</th><th>Command</th><th class="num">Exit</th><th class="num">Took</th><th>Expectations</th></tr></thead><tbody>"#,
    );
    for c in commands {
        let checks: String = expectations
            .iter()
            .filter(|e| e.command == c.index)
            .map(|e| {
                format!(
                    r#"<div class="{}">{}<code>{}</code></div>"#,
                    if e.passed { "ok" } else { "bad" },
                    icon(if e.passed { "check" } else { "x" }),
                    esc(&e.expectation)
                )
            })
            .collect();
        let output = c.output.as_deref().unwrap_or("");
        let output = if output.is_empty() {
            String::new()
        } else {
            format!(
                r#"<details class="out"><summary>Output, {}</summary><pre>{}</pre></details>"#,
                lines(output),
                esc(output)
            )
        };
        let jump =
            c.at.map(|t| {
                format!(
                    r#"{} data-t="{t}" tabindex="0" title="Play from here""#,
                    if c.hidden { r#" class="muted""# } else { "" }
                )
            })
            .unwrap_or_else(|| {
                if c.hidden {
                    r#" class="muted""#.into()
                } else {
                    String::new()
                }
            });
        let _ = write!(
            h,
            r#"<tr{jump}><td class="num mu">{}</td><td><code>{}</code>{}{output}</td><td class="num">{}</td><td class="num mono">{}</td><td class="checks">{}</td></tr>"#,
            c.index + 1,
            esc(&c.command),
            if c.hidden {
                r#" <vk-badge variant="muted" size="sm">hidden</vk-badge>"#
            } else {
                ""
            },
            exit(c.exit),
            secs(c.duration),
            if checks.is_empty() {
                r#"<span class="mu">none</span>"#.to_string()
            } else {
                checks
            },
        );
    }
    h.push_str("</tbody></table></vk-table>");
    h
}

/// The failed expectations of a Tape run, each with what was found.
pub fn failed_expectations(
    commands: &[CommandResult],
    expectations: &[ExpectationResult],
) -> String {
    let failed: Vec<_> = expectations.iter().filter(|e| !e.passed).collect();
    if failed.is_empty() {
        return String::new();
    }
    let mut h = String::from(
        r#"<vk-table hover><table><thead><tr><th>Expectation</th><th>Command</th><th>Found</th></tr></thead><tbody>"#,
    );
    for e in failed {
        let cmd = commands
            .get(e.command)
            .map(|c| c.command.as_str())
            .unwrap_or("");
        let at = e
            .time
            .map(|t| format!(r#" data-t="{t}" tabindex="0" title="Play from here""#))
            .unwrap_or_default();
        let _ = write!(
            h,
            r#"<tr{at}><td><code class="bad">{}</code><br><span class="mu">{}</span></td><td><code>{}</code></td><td><pre>{}</pre></td></tr>"#,
            esc(&e.expectation),
            esc(&e.at),
            esc(cmd),
            esc(e.message.as_deref().unwrap_or("")),
        );
    }
    h.push_str("</tbody></table></vk-table>");
    h
}

/// The end of the last command, for the player's poster frame.
pub fn poster(commands: &[CommandResult]) -> Option<f64> {
    commands
        .iter()
        .filter_map(|c| Some(c.at? + c.duration.unwrap_or(0.0)))
        .reduce(f64::max)
}

/// The page of one Tape run.
pub fn recording(run: &TapeRun) -> Result<String> {
    let cast = match &run.cast {
        Some(p) => {
            std::fs::read_to_string(p).with_context(|| format!("cannot read {}", p.display()))?
        }
        None => String::new(),
    };
    let end = crate::Cast::parse(&cast)
        .map(|c| c.duration())
        .unwrap_or(0.0);
    let (word, class) = if run.passed {
        ("Passed", "v-passed")
    } else {
        ("Failed", "v-failed")
    };
    let failed = run.expectations.iter().filter(|e| !e.passed).count();
    let mut h = format!(
        r#"<div class="h-head"><div><h1 class="h-verdict"><span class="word {class}">{word}</span><span>{name}</span></h1>
<p class="h-meta"><span>{}</span><code>{}</code><span>{:.1} s</span></p></div></div>
<dl class="h-facts"><div><dt>Commands</dt><dd>{}</dd></div><div><dt>Expectations</dt><dd class="{}">{} <small>of {} met</small></dd></div></dl>"#,
        icon("terminal"),
        esc(&run.tape.display().to_string()),
        run.duration_ms / 1000.0,
        run.commands.iter().filter(|c| !c.hidden).count(),
        if failed > 0 { "bad" } else { "ok" },
        run.expectations.len() - failed,
        run.expectations.len(),
        name = esc(&run.name),
    );
    if let Some(e) = &run.error {
        let _ = write!(h, r#"<div class="h-callout"><pre>{}</pre></div>"#, esc(e));
    }
    let _ = write!(
        h,
        r#"<div class="h-tape"><div class="h-player" data-poster="{end:.2}"></div><script type="application/json" class="cast">{}</script>"#,
        js_string(&cast)?
    );
    let failed_table = failed_expectations(&run.commands, &run.expectations);
    if !failed_table.is_empty() {
        let _ = write!(
            h,
            r#"<section class="h-section"><h2>Failed expectations <span class="n">{failed}</span></h2>{failed_table}</section>"#
        );
    }
    let _ = write!(
        h,
        r#"<section class="h-section"><h2>Commands <span class="n">{}</span></h2><p class="h-lead">Click a row to play the Recording from that command.</p>{}</section></div>"#,
        run.commands.len(),
        commands_table(&run.commands, &run.expectations)
    );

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
                    r#"<video src="{0}" controls muted playsinline></video><p><a href="{0}">{0}</a></p>"#,
                    esc(name)
                );
                let _ = writeln!(
                    embed,
                    r#"<video src="{name}" controls muted playsinline></video>"#
                );
                let _ = writeln!(embed, "![{}]({name})", run.name);
            }
            Some("gif") => {
                let _ = write!(
                    media,
                    r#"<img src="{0}" alt="{1}"><p><a href="{0}">{0}</a></p>"#,
                    esc(name),
                    esc(&run.name)
                );
                let _ = writeln!(embed, "![{}]({name})", run.name);
            }
            _ => {
                let _ = write!(media, r#"<p><a href="{0}">{0}</a></p>"#, esc(name));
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
            r#"<p>Recording: <a href="{0}">{0}</a> (<code>asciinema play {0}</code>)</p>"#,
            esc(c)
        );
        let _ = write!(
            embed,
            "<div id=\"cast\"></div>\n<link rel=\"stylesheet\" href=\"{PLAYER_CSS}\">\n<script src=\"{PLAYER_JS}\"></script>\n<script>AsciinemaPlayer.create(\"{c}\", document.getElementById(\"cast\"));</script>\n"
        );
    }
    if !media.is_empty() {
        let _ = write!(
            h,
            r#"<section class="h-section"><h2>Videos and files</h2><div class="h-media">{media}</div></section>"#
        );
    }
    if !embed.is_empty() {
        let _ = write!(
            h,
            r#"<section class="h-section"><h2>Embed</h2><textarea class="h-embed" rows="8" readonly aria-label="Embed snippets">{}</textarea></section>"#,
            esc(&embed)
        );
    }
    Ok(standalone_page(
        &format!("{} · Hunt Tape", run.name),
        "Tape",
        &h,
        &player_head(),
        &player_tail(),
    ))
}

/// The side-by-side page of two Recordings, aligned by [`align::compare`].
pub fn comparison(c: &Comparison, labels: (&str, &str), video: Option<&Path>) -> Result<String> {
    let (body, script) = comparison_parts(c, labels, video, "")?;
    Ok(standalone_page(
        &format!("{} vs {} · Hunt", labels.0, labels.1),
        "Aligned Comparison",
        &body,
        &player_head(),
        &format!("{}{script}", player_tail()),
    ))
}

/// The body of [`comparison`] and the script that drives it (to follow
/// [`player_tail`]), for pages that frame it themselves. `sub` is HTML put
/// under the title.
pub fn comparison_parts(
    c: &Comparison,
    labels: (&str, &str),
    video: Option<&Path>,
    sub: &str,
) -> Result<(String, String)> {
    let differences = c.differences();
    let summary = if differences.is_empty() {
        r#"<span class="word v-passed">No differences</span>"#.to_string()
    } else {
        format!(
            r#"<span class="word v-failed">{} difference{}</span>"#,
            differences.len(),
            if differences.len() == 1 { "" } else { "s" }
        )
    };
    let mut h = format!(
        r#"<div class="h-head"><div><h1 class="h-verdict">{summary}<span>{} <span class="mu">vs</span> {}</span></h1><p class="h-meta">{sub}<span>Paired commands start together; where one side was quicker it waits for the other. Keys: <kbd>space</kbd> plays, <kbd>n</kbd> / <kbd>p</kbd> next / previous difference.</span></p></div></div>"#,
        esc(labels.0),
        esc(labels.1),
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
        r#"<div class="h-bar"><vk-button size="sm" variant="secondary"><button type="button" id="prev" title="Previous difference (p)">{} Difference</button></vk-button><vk-button size="sm" variant="primary"><button type="button" id="play">{} Play</button></vk-button><vk-button size="sm" variant="secondary"><button type="button" id="next" title="Next difference (n)">Difference {}</button></vk-button><div class="h-track">{ticks}<input id="seek" type="range" min="0" max="{:.3}" step="0.01" value="0" aria-label="Position"></div><span id="clock" class="mono">0.0 / {:.1} s</span></div>"#,
        icon("prev"),
        icon("play"),
        icon("next"),
        c.duration,
        c.duration
    );
    let _ = write!(
        h,
        r#"<div class="h-grid2"><div><div class="label">{}</div><div id="before" class="h-player"></div></div><div><div class="label">{}</div><div id="after" class="h-player"></div></div></div>"#,
        esc(labels.0),
        esc(labels.1)
    );
    if let Some(v) = video.and_then(|v| v.file_name()).and_then(|n| n.to_str()) {
        let _ = write!(
            h,
            r#"<p>Side-by-side video: <a href="{0}">{0}</a></p>"#,
            esc(v)
        );
    }

    let _ = write!(
        h,
        r#"<section class="h-section"><h2>Commands <span class="n">{n}</span></h2><vk-table hover><table><thead><tr><th></th><th>Command</th><th class="num">{a} exit</th><th class="num">{a} took</th><th class="num">{b} exit</th><th class="num">{b} took</th><th>Output</th></tr></thead><tbody>"#,
        n = c.rows.len(),
        a = esc(labels.0),
        b = esc(labels.1)
    );
    for r in &c.rows {
        let (mark, title) = match r.status {
            Status::Same => (
                format!(r#"<span class="ok">{}</span>"#, icon("check")),
                "same",
            ),
            Status::Different => (
                format!(r#"<span class="bad">{}</span>"#, icon("x")),
                "differs",
            ),
            Status::OnlyBefore => (
                format!(r#"<span class="warn">{}</span>"#, icon("minus")),
                "only before",
            ),
            Status::OnlyAfter => (
                format!(r#"<span class="warn">{}</span>"#, icon("minus")),
                "only after",
            ),
        };
        let side = |s: &Option<crate::cast::Recorded>| match s {
            Some(s) => (exit(s.exit), secs(s.duration())),
            None => (
                r#"<span class="mu">not run</span>"#.to_string(),
                String::new(),
            ),
        };
        let (ae, ad) = side(&r.before);
        let (be, bd) = side(&r.after);
        let output = match (&r.before, &r.after) {
            (Some(a), Some(b)) if a.output != b.output => {
                let mut d = String::from(
                    r#"<details class="out" open><summary>Output differs</summary><pre class="diff">"#,
                );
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
                    r#"<details class="out"><summary>{}</summary><pre>{}</pre></details>"#,
                    lines(&a.output),
                    esc(&a.output)
                )
            }
            _ => r#"<span class="mu">none</span>"#.into(),
        };
        let _ = write!(
            h,
            r#"<tr tabindex="0" data-go="{}" title="{title}"><td>{mark}</td><td><code>{}</code></td><td class="num">{ae}</td><td class="num mono">{ad}</td><td class="num">{be}</td><td class="num mono">{bd}</td><td>{output}</td></tr>"#,
            r.diverges_at.unwrap_or(r.at),
            esc(&r.command)
        );
    }
    h.push_str("</tbody></table></vk-table></section>");

    let diffs = serde_json::to_string(&differences)?;
    let script = format!(
        r#"<script>
const opts = {{ fit: 'width', preload: true, controls: false, theme: 'hunt', terminalFontSize: '13px', terminalLineHeight: 1.3,
  terminalFontFamily: "'JetBrains Mono', ui-monospace, Menlo, monospace", poster: 'npt:' + {poster:.2} }};
const A = AsciinemaPlayer.create({{ data: {before} }}, document.getElementById('before'), opts);
const B = AsciinemaPlayer.create({{ data: {after} }}, document.getElementById('after'), opts);
const diffs = {diffs};
const seekEl = document.getElementById('seek'), clock = document.getElementById('clock'), playBtn = document.getElementById('play');
const PLAY = playBtn.innerHTML, PAUSE = {pause};
let playing = false, now = 0;
const time = async (p) => Number(await p.getCurrentTime()) || 0;
async function seek(t) {{
  now = Math.max(0, Math.min(t, {duration}));
  await Promise.all([A.seek(now), B.seek(now)]);
  show(now);
}}
function show(t) {{ seekEl.value = t; clock.textContent = t.toFixed(1) + ' / {duration:.1} s'; }}
async function play() {{ playing = true; playBtn.innerHTML = PAUSE; await Promise.all([A.play(), B.play()]); }}
async function pause() {{ playing = false; playBtn.innerHTML = PLAY; await Promise.all([A.pause(), B.pause()]); }}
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
document.getElementById('next').disabled = document.getElementById('prev').disabled = !diffs.length;
seekEl.oninput = () => seek(Number(seekEl.value));
document.querySelectorAll('tr[data-go]').forEach(r => {{
  r.addEventListener('click', (e) => {{ if (!e.target.closest('summary')) go(Number(r.dataset.go)); }});
  r.addEventListener('keydown', (e) => {{ if (e.key === 'Enter') go(Number(r.dataset.go)); }});
}});
A.addEventListener('ended', () => {{ playing = false; playBtn.innerHTML = PLAY; }});
document.addEventListener('keydown', e => {{
  if (e.target.tagName === 'INPUT' && e.target.type !== 'range') return;
  if (e.key === 'n') step(1); else if (e.key === 'p') step(-1);
  else if (e.key === ' ' && e.target.tagName !== 'BUTTON') {{ e.preventDefault(); playing ? pause() : play(); }}
}});
// Keep the two players in step while playing.
setInterval(async () => {{
  if (!playing) return;
  const [a, b] = await Promise.all([time(A), time(B)]);
  if (Math.abs(a - b) > 0.15) await B.seek(a);
  show(a);
}}, 200);
if (location.hash === '#diff' && diffs.length) setTimeout(() => go(diffs[0]), 300);
</script>"#,
        before = js_string(&c.before.to_v2())?,
        after = js_string(&c.after.to_v2())?,
        duration = c.duration,
        pause = js_string(&format!("{} Pause", icon("pause")))?,
        // Open on the first difference, else on the end.
        poster = differences.first().copied().unwrap_or(c.duration),
    );
    Ok((h, script))
}
