//! The Run Overview: one image that sums up a run for its merge request. A
//! cell per Scenario and Tape, the numbers, the new failures before the
//! known ones, Recordings that differ from main, and before-and-after
//! thumbnails of the Snapshots that changed.
//! Drawn as SVG (thumbnails embedded as data URIs, so it stands alone);
//! rendered to PNG with resvg when a font is available.

use std::fmt::Write as _;
use std::sync::Arc;

use base64::Engine;
use resvg::tiny_skia::{self, FilterQuality, Pixmap, PixmapPaint, Transform};

use hunt_view::Mark;

use crate::model::{RunRecord, Status, TapeRecord, Totals};
use crate::triage::{Item, Kind, Triage};

const W: f32 = 840.0;
const PAD: f32 = 24.0;
const THUMB_W: f32 = 250.0;
const THUMB_H: f32 = 140.0;
const ROW_H: f32 = 176.0;
pub const MAX_CHANGES: usize = 5;
const MAX_FAILED: usize = 4;

/// A Snapshot that changed in the run.
pub struct Change {
    pub label: String,
    pub outcome: String,
    pub before: Option<Vec<u8>>,
    pub after: Option<Vec<u8>>,
}

/// The Screens whose screenshots are new or changed, with the Baseline image
/// before (the latest on the main branch before this run) and the run's own.
pub fn changes(
    run: &RunRecord,
    baseline: impl Fn(&str) -> Option<String>,
    image: impl Fn(&str) -> Option<Vec<u8>>,
) -> Vec<Change> {
    run.screens
        .iter()
        .filter(|s| {
            matches!(
                s.outcome.as_deref(),
                Some("mismatch" | "updated" | "written")
            )
        })
        .map(|s| Change {
            label: s.key(),
            outcome: s.outcome.clone().unwrap_or_default(),
            before: baseline(&s.key())
                .filter(|h| Some(h) != s.hash.as_ref())
                .and_then(|h| image(&h)),
            after: s.hash.as_deref().and_then(&image),
        })
        .collect()
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        format!("{}...", s.chars().take(max - 3).collect::<String>())
    }
}

/// `(png bytes, width, height)` fitting in the box, drawn at twice the size
/// for sharp edges on dense screens.
fn thumbnail(png: &[u8], max_w: f32, max_h: f32) -> Option<(Vec<u8>, f32, f32)> {
    let src = Pixmap::decode_png(png).ok()?;
    let scale = (max_w / src.width() as f32)
        .min(max_h / src.height() as f32)
        .min(1.0);
    let (w, h) = (src.width() as f32 * scale, src.height() as f32 * scale);
    let px = (w * 2.0).round().max(1.0).min(src.width() as f32);
    let py = (h * 2.0).round().max(1.0).min(src.height() as f32);
    let k = px / src.width() as f32;
    let mut out = Pixmap::new(px as u32, py as u32)?;
    out.draw_pixmap(
        0,
        0,
        src.as_ref(),
        &PixmapPaint {
            quality: FilterQuality::Bicubic,
            ..Default::default()
        },
        Transform::from_scale(k, py / src.height() as f32),
        None,
    );
    Some((out.encode_png().ok()?, w, h))
}

/// Colours live in classes: light by default, dark under
/// `prefers-color-scheme: dark`. Outside the card the image is transparent,
/// so it sits on GitLab's light and dark themes alike. resvg ignores the
/// media query, so the PNG is the light card.
const STYLE: &str = "
.card{fill:#f4f6f9;fill-opacity:.97;stroke:#c9ced6}
.fg{fill:#0a0d14}.mu{fill:#5a6272}.acc{stroke:#795c04}
.rule{stroke:#d7dbe1}.frame{fill:none;stroke:#b4bac4}.empty{fill:#e9edf3;stroke:#b4bac4}
.ok{fill:#1a7f37}.bad{fill:#c62828}.warn{fill:#a15c07}
.cp{fill:#2f9e4f}.cn{fill:#d93636}.ck{fill:none;stroke:#d93636;stroke-width:2}.cf{fill:#d18f0c}.cx{fill:#b4bac4}
@media (prefers-color-scheme: dark){
.card{fill:#131824;stroke:#2a3242}
.fg{fill:#e9edf3}.mu{fill:#8891a1}.acc{stroke:#eab308}
.rule{stroke:#2a3242}.frame{stroke:#3a4356}.empty{fill:#0a0d14;stroke:#3a4356}
.ok{fill:#4ade80}.bad{fill:#f87171}.warn{fill:#fbbf24}
.cp{fill:#22a55a}.cn{fill:#ef4444}.ck{stroke:#ef4444}.cf{fill:#eab308}.cx{fill:#3a4356}
}";

const CELL: f32 = 14.0;
const GAP: f32 = 3.0;

fn cell_class(m: Mark) -> &'static str {
    match m {
        Mark::Passed => "cp",
        Mark::NewFailure => "cn",
        Mark::KnownFailure => "ck",
        Mark::Flaky => "cf",
        Mark::None => "cx",
    }
}

fn cell(out: &mut String, x: f32, y: f32, m: Mark, title: &str) {
    let (x, y, s) = if m == Mark::KnownFailure {
        (x + 1.0, y + 1.0, CELL - 2.0)
    } else {
        (x, y, CELL)
    };
    let _ = write!(
        out,
        r#"<rect x="{x}" y="{y}" width="{s}" height="{s}" class="{}"><title>{}</title></rect>"#,
        cell_class(m),
        esc(title)
    );
}

fn thumb_box(out: &mut String, x: f32, y: f32, image: Option<&[u8]>, empty: &str) {
    match image.and_then(|b| thumbnail(b, THUMB_W, THUMB_H)) {
        Some((png, w, h)) => {
            let b64 = base64::engine::general_purpose::STANDARD.encode(png);
            let _ = write!(
                out,
                r#"<image x="{x}" y="{y}" width="{w}" height="{h}" href="data:image/png;base64,{b64}"/>
<rect x="{}" y="{}" width="{}" height="{}" class="frame"/>
"#,
                x - 0.5,
                y - 0.5,
                w + 1.0,
                h + 1.0
            );
        }
        None => {
            let _ = write!(
                out,
                r#"<rect x="{x}" y="{y}" width="{THUMB_W}" height="{THUMB_H}" class="empty" stroke-dasharray="4 4"/>
<text x="{}" y="{}" font-size="13" text-anchor="middle" class="mu">{}</text>
"#,
                x + THUMB_W / 2.0,
                y + THUMB_H / 2.0 + 4.0,
                esc(empty)
            );
        }
    }
}

/// Why an item failed, in a few words: the failing Step or expectation.
fn reason(run: &RunRecord, item: &Item) -> Option<String> {
    match item.kind {
        Kind::Scenario => run.scenarios[item.index]
            .steps
            .iter()
            .find(|st| matches!(st.status.as_str(), "FAILED" | "AMBIGUOUS" | "UNDEFINED"))
            .map(|st| st.text.clone()),
        Kind::Tape => {
            let t = &run.tapes[item.index];
            t.expectations
                .iter()
                .find(|e| !e.passed)
                .map(|e| e.expectation.clone())
                .or_else(|| t.error.clone())
        }
    }
}

fn failure_lines(
    out: &mut String,
    y: &mut f32,
    run: &RunRecord,
    title: &str,
    class: &str,
    items: &[&Item],
    max: usize,
) {
    if items.is_empty() {
        return;
    }
    let _ = writeln!(
        out,
        r#"<text x="{PAD}" y="{y}" font-size="14" font-weight="700" class="{class}">{}</text>"#,
        esc(title)
    );
    *y += 6.0;
    for item in items.iter().take(max) {
        *y += 22.0;
        let kind = if item.kind == Kind::Tape { "Tape " } else { "" };
        let line = match reason(run, item) {
            Some(r) => format!("{kind}{}  —  {r}", item.name),
            None => format!("{kind}{}", item.name),
        };
        cell(out, PAD, *y - 11.0, item.mark(), item.mark().label());
        let _ = writeln!(
            out,
            r#"<text x="{}" y="{y}" font-size="13" class="fg">{}</text>"#,
            PAD + CELL + 10.0,
            esc(&clip(&line, 98))
        );
    }
    if items.len() > max {
        *y += 20.0;
        let _ = writeln!(
            out,
            r#"<text x="{}" y="{y}" font-size="12" class="mu">and {} more</text>"#,
            PAD + CELL + 10.0,
            items.len() - max
        );
    }
    *y += 30.0;
}

/// `date` is the upload time, already formatted. `recordings` holds, per
/// Tape, how many moments its Recording differs from main's (`None`: no
/// Recording on main to compare with).
pub fn svg(
    run: &RunRecord,
    date: &str,
    changes: &[Change],
    triage: &Triage,
    recordings: &[Option<usize>],
) -> String {
    let t: Totals = run.totals();
    let (verdict, vclass, vmark) = match run.status() {
        Status::Passed => ("Passed", "ok", Mark::Passed),
        Status::Failed => ("Failed", "bad", Mark::NewFailure),
        Status::Unknown => ("No result", "mu", Mark::None),
    };
    let new: Vec<&Item> = triage.new_failures().collect();
    let known: Vec<&Item> = triage.known_failures().collect();
    let flaky = triage.flaky().count();
    let differing: Vec<(&TapeRecord, usize)> = run
        .tapes
        .iter()
        .zip(recordings.iter().chain(std::iter::repeat(&None)))
        .filter_map(|(tp, d)| d.filter(|n| *n > 0).map(|n| (tp, n)))
        .collect();

    let mut body = String::new();
    let mut y = 100.0;

    // The verdict strip: a cell per Scenario, then per Tape.
    let lanes = [("Scenarios", Kind::Scenario), ("Tapes", Kind::Tape)];
    let per_row = ((W - 2.0 * PAD - 84.0) / (CELL + GAP)).floor().max(1.0) as usize;
    for (label, kind) in lanes {
        let items: Vec<&Item> = triage.items.iter().filter(|i| i.kind == kind).collect();
        if items.is_empty() {
            continue;
        }
        let _ = writeln!(
            body,
            r#"<text x="{PAD}" y="{}" font-size="11" class="mu">{label}</text>"#,
            y + 11.0
        );
        for (n, item) in items.iter().enumerate() {
            let (row, col) = (n / per_row, n % per_row);
            let x = PAD + 84.0 + col as f32 * (CELL + GAP);
            cell(
                &mut body,
                x,
                y + row as f32 * (CELL + GAP),
                item.mark(),
                &format!("{}: {}", item.name, item.mark().label()),
            );
        }
        y += items.len().div_ceil(per_row) as f32 * (CELL + GAP) + 10.0;
    }
    if !triage.items.is_empty() {
        y += 14.0;
    }

    // The numbers.
    let mut facts: Vec<(String, &str, &str)> = Vec::new();
    if run.has_messages {
        facts.push((
            format!("{}/{}", t.passed, t.scenarios),
            "Scenarios passed",
            if t.failed > 0 { "bad" } else { "ok" },
        ));
    }
    facts.push((
        new.len().to_string(),
        if new.len() == 1 {
            "new failure"
        } else {
            "new failures"
        },
        if new.is_empty() { "fg" } else { "bad" },
    ));
    if !known.is_empty() {
        facts.push((known.len().to_string(), "also failing on main", "mu"));
    }
    if flaky > 0 {
        facts.push((flaky.to_string(), "flaky", "warn"));
    }
    if t.tapes > 0 {
        facts.push((
            format!("{}/{}", t.tapes - t.tapes_failed, t.tapes),
            "Tapes passed",
            if t.tapes_failed > 0 { "bad" } else { "ok" },
        ));
    }
    facts.push((t.screens.to_string(), "Screens reached", "fg"));
    let changed = t.written + t.updated + t.mismatch;
    facts.push((
        changed.to_string(),
        if t.unverified > 0 {
            "Snapshots changed*"
        } else {
            "Snapshots changed"
        },
        if t.mismatch > 0 {
            "bad"
        } else if changed > 0 {
            "warn"
        } else {
            "fg"
        },
    ));
    let fw = (W - 2.0 * PAD) / facts.len() as f32;
    for (i, (big, small, class)) in facts.iter().enumerate() {
        let x = PAD + i as f32 * fw;
        if i > 0 {
            let _ = writeln!(
                body,
                r#"<line x1="{}" y1="{}" x2="{}" y2="{}" class="rule"/>"#,
                x - 10.5,
                y - 2.0,
                x - 10.5,
                y + 42.0
            );
        }
        let _ = writeln!(
            body,
            r#"<text x="{x}" y="{}" font-size="24" font-weight="700" class="{class}">{}</text><text x="{x}" y="{}" font-size="11.5" class="mu">{}</text>"#,
            y + 24.0,
            esc(big),
            y + 41.0,
            esc(small)
        );
    }
    y += 76.0;

    failure_lines(
        &mut body,
        &mut y,
        run,
        &format!(
            "{} new failure{}",
            new.len(),
            if new.len() == 1 { "" } else { "s" }
        ),
        "bad",
        &new,
        MAX_FAILED,
    );
    failure_lines(
        &mut body,
        &mut y,
        run,
        "Known failures, also failing on main",
        "mu",
        &known,
        3,
    );

    if !differing.is_empty() {
        let _ = writeln!(
            body,
            r#"<text x="{PAD}" y="{y}" font-size="14" font-weight="700" class="fg">Recordings that differ from main</text>"#
        );
        y += 6.0;
        for (tp, n) in differing.iter().take(MAX_FAILED) {
            y += 22.0;
            let _ = writeln!(
                body,
                r#"<text x="{PAD}" y="{y}" font-size="13" class="fg">{}<tspan class="mu">  —  {n} difference{}</tspan></text>"#,
                esc(&clip(&tp.name, 70)),
                if *n == 1 { "" } else { "s" }
            );
        }
        y += 30.0;
    }

    if !changes.is_empty() {
        let shown = changes.len().min(MAX_CHANGES);
        let _ = writeln!(
            body,
            r#"<text x="{PAD}" y="{y}" font-size="14" font-weight="700" class="fg">Changed Snapshots</text>"#
        );
        let _ = writeln!(
            body,
            r#"<text x="{}" y="{y}" font-size="12" class="mu">Baseline on main, then this run</text>"#,
            PAD + 190.0
        );
        y += 8.0;
        for c in changes.iter().take(shown) {
            let (name, class) = match c.outcome.as_str() {
                "mismatch" => ("FAILING", "bad"),
                "written" => ("NEW", "warn"),
                _ => ("UPDATED", "warn"),
            };
            let before_x = PAD + 190.0;
            let after_x = before_x + THUMB_W + 44.0;
            let _ = writeln!(
                body,
                r#"<text x="{PAD}" y="{}" font-size="13" font-weight="600" class="fg">{}</text>
<text x="{PAD}" y="{}" font-size="11" font-weight="700" letter-spacing=".06em" class="{class}">{name}</text>"#,
                y + 24.0,
                esc(&clip(&c.label, 26)),
                y + 42.0
            );
            thumb_box(
                &mut body,
                before_x,
                y + 10.0,
                c.before.as_deref(),
                if c.outcome == "written" {
                    "new Snapshot"
                } else {
                    "not stored"
                },
            );
            let ay = y + 10.0 + THUMB_H / 2.0;
            let ax = before_x + THUMB_W + 14.0;
            let _ = writeln!(
                body,
                r#"<path d="M{ax} {ay}h16m-6 -6 6 6-6 6" fill="none" stroke-width="2" class="acc"/>"#
            );
            thumb_box(&mut body, after_x, y + 10.0, c.after.as_deref(), "no image");
            y += ROW_H;
        }
        if changes.len() > shown {
            let _ = writeln!(
                body,
                r#"<text x="{PAD}" y="{}" font-size="12" class="mu">and {} more changed Snapshots</text>"#,
                y + 10.0,
                changes.len() - shown
            );
            y += 28.0;
        }
        if t.unverified > 0 {
            let _ = writeln!(
                body,
                r#"<text x="{PAD}" y="{}" font-size="12" class="mu">* {} more Screens were not compared (unverified).</text>"#,
                y + 10.0,
                t.unverified
            );
            y += 28.0;
        }
    } else if new.is_empty()
        && known.is_empty()
        && differing.is_empty()
        && (t.screens > 0 || run.has_messages || t.tapes > 0)
    {
        let _ = writeln!(
            body,
            r#"<text x="{PAD}" y="{y}" font-size="13.5" class="ok">Nothing changed: every check passed and no Snapshot or Recording differs.</text>"#
        );
        y += 30.0;
    }

    let height = y + 4.0;
    let sub = format!(
        "{}  ·  {}  ·  {}  ·  {}",
        run.project,
        run.branch,
        run.commit.chars().take(8).collect::<String>(),
        date
    );
    let mut head = String::new();
    cell(&mut head, W - PAD - 92.0, 30.0, vmark, verdict);
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{W}" height="{height}" viewBox="0 0 {W} {height}" font-family="'Schibsted Grotesk', Inter, 'DejaVu Sans', Arial, sans-serif">
<title>Hunt run {id}: {verdict}</title>
<style>{STYLE}</style>
<rect x="0.5" y="0.5" width="{cw}" height="{ch}" class="card"/>
<g transform="translate({PAD} 22) scale({k})" fill="none" stroke-width="46" stroke-linecap="round" stroke-linejoin="round" class="acc">{mark}</g>
<text x="{tx}" y="41" font-size="20" font-weight="700" class="fg">Run {id}</text>
<text x="{PAD}" y="74" font-size="12.5" class="mu">{sub}</text>
{head}<text x="{vx}" y="43" font-size="16" font-weight="700" text-anchor="end" class="{vclass}">{verdict}</text>
<line x1="{PAD}" y1="86.5" x2="{rx}" y2="86.5" class="rule"/>
{body}</svg>
"#,
        id = esc(&run.id),
        sub = esc(&sub),
        cw = W - 1.0,
        ch = height - 1.0,
        k = 28.0 / 512.0,
        mark = hunt_view::MARK_PATHS,
        tx = PAD + 40.0,
        vx = W - PAD,
        rx = W - PAD,
    )
}

/// Renders the SVG to PNG. `None` when no font is loaded (text would be
/// missing).
pub fn png(svg: &str, fonts: &Arc<resvg::usvg::fontdb::Database>) -> Option<Vec<u8>> {
    if fonts.is_empty() {
        return None;
    }
    let opt = resvg::usvg::Options {
        fontdb: fonts.clone(),
        ..Default::default()
    };
    let tree = resvg::usvg::Tree::from_str(svg, &opt).ok()?;
    let size = tree.size().to_int_size().scale_by(2.0)?;
    let mut pixmap = tiny_skia::Pixmap::new(size.width(), size.height())?;
    resvg::render(&tree, Transform::from_scale(2.0, 2.0), &mut pixmap.as_mut());
    pixmap.encode_png().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ScenarioResult, ScreenEntry, StepResult};
    use crate::triage::triage;

    fn solid(w: u32, h: u32, rgba: [u8; 4]) -> Vec<u8> {
        let mut p = Pixmap::new(w, h).unwrap();
        p.fill(tiny_skia::Color::from_rgba8(
            rgba[0], rgba[1], rgba[2], rgba[3],
        ));
        p.encode_png().unwrap()
    }

    fn sample() -> RunRecord {
        RunRecord {
            id: "r1".into(),
            project: "shop".into(),
            branch: "feat <x>".into(),
            commit: "abcdef1234567890".into(),
            environment: None,
            uploaded_at_ms: 0,
            videos: vec![],
            has_messages: true,
            has_map: false,
            scenarios: vec![ScenarioResult {
                key: "f:1".into(),
                name: "Pay & go".into(),
                status: Status::Failed,
                error: None,
                duration_ms: None,
                steps: vec![StepResult {
                    text: "I pay".into(),
                    kind: "Action".into(),
                    status: "FAILED".into(),
                    duration_ms: None,
                }],
            }],
            screens: vec![ScreenEntry {
                scenario_id: "f:1".into(),
                scenario: None,
                step: 0,
                step_text: None,
                screen: "checkout".into(),
                state: Some("declined".into()),
                outcome: Some("mismatch".into()),
                hash: Some("a".repeat(64)),
                status: Status::Failed,
            }],
            tapes: vec![],
        }
    }

    #[test]
    fn draws_the_strip_new_failures_and_both_thumbnails() {
        let run = sample();
        let img = |h: &str| {
            Some(solid(
                if h == "b" { 400 } else { 800 },
                600,
                [200, 30, 30, 255],
            ))
        };
        let c = changes(&run, |_| Some("b".into()), img);
        assert_eq!(c.len(), 1);
        assert!(c[0].before.is_some() && c[0].after.is_some());
        let svg = svg(&run, "2026-12-03 10:00 UTC", &c, &triage(&run, &[]), &[]);
        assert!(svg.contains(">Failed<"));
        assert!(svg.contains("1 new failure<") && svg.contains("Pay &amp; go"));
        assert!(svg.contains(r#"class="cn""#), "a cell for the new failure");
        assert!(svg.contains("checkout · declined"));
        assert!(svg.contains("feat &lt;x&gt;"), "text is escaped");
        assert_eq!(svg.matches("data:image/png;base64,").count(), 2);
        assert!(svg.contains("prefers-color-scheme: dark"));
        assert!(
            !svg.contains(r##"fill="#ffffff""##),
            "no opaque white page behind the card"
        );
        assert!(
            resvg::usvg::Tree::from_str(&svg, &Default::default()).is_ok(),
            "valid SVG"
        );
    }

    #[test]
    fn a_new_snapshot_has_no_before_image() {
        let mut run = sample();
        run.screens[0].outcome = Some("written".into());
        let c = changes(&run, |_| None, |_| Some(solid(10, 10, [0, 0, 0, 255])));
        assert!(c[0].before.is_none());
        let svg = svg(&run, "d", &c, &triage(&run, &[]), &[]);
        assert!(svg.contains("new Snapshot") && svg.contains("NEW"));
    }

    #[test]
    fn the_png_is_the_light_card_on_a_transparent_page() {
        let mut fonts = resvg::usvg::fontdb::Database::new();
        fonts.load_system_fonts();
        let run = sample();
        let svg = svg(&run, "d", &[], &triage(&run, &[]), &[]);
        assert!(
            png(&svg, &Arc::new(Default::default())).is_none(),
            "no font, no PNG"
        );
        if fonts.is_empty() {
            return;
        }
        let png = png(&svg, &Arc::new(fonts)).unwrap();
        let p = Pixmap::decode_png(&png).unwrap();
        // A pixel inside the card, clear of text: the light card colour.
        let inside = p.pixel(10, p.height() - 6).unwrap();
        assert!(
            inside.red() > 200 && inside.alpha() > 200,
            "light card, got {inside:?}"
        );
    }
}
