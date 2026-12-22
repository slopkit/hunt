//! The Run Overview: one image that sums up a run. Its numbers, the failed
//! Scenarios, and before-and-after thumbnails of the Snapshots that changed.
//! Drawn as SVG (thumbnails embedded as data URIs, so it stands alone);
//! rendered to PNG with resvg when a font is available.

use std::fmt::Write as _;
use std::sync::Arc;

use base64::Engine;
use resvg::tiny_skia::{self, FilterQuality, Pixmap, PixmapPaint, Transform};

use crate::model::{RunRecord, Status, Totals};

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
        .filter(|s| matches!(s.outcome.as_deref(), Some("mismatch" | "updated" | "written")))
        .map(|s| Change {
            label: s.key(),
            outcome: s.outcome.clone().unwrap_or_default(),
            before: baseline(&s.key()).filter(|h| Some(h) != s.hash.as_ref()).and_then(|h| image(&h)),
            after: s.hash.as_deref().and_then(&image),
        })
        .collect()
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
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
    let scale = (max_w / src.width() as f32).min(max_h / src.height() as f32).min(1.0);
    let (w, h) = (src.width() as f32 * scale, src.height() as f32 * scale);
    let px = (w * 2.0).round().max(1.0).min(src.width() as f32);
    let py = (h * 2.0).round().max(1.0).min(src.height() as f32);
    let k = px / src.width() as f32;
    let mut out = Pixmap::new(px as u32, py as u32)?;
    out.draw_pixmap(
        0,
        0,
        src.as_ref(),
        &PixmapPaint { quality: FilterQuality::Bicubic, ..Default::default() },
        Transform::from_scale(k, py / src.height() as f32),
        None,
    );
    Some((out.encode_png().ok()?, w, h))
}

fn tile(out: &mut String, x: f32, y: f32, w: f32, big: &str, small: &str, color: &str) {
    let _ = write!(
        out,
        r##"<rect x="{x}" y="{y}" width="{w}" height="64" rx="8" fill="#f4f5f7" stroke="#dde0e5"/>
<text x="{tx}" y="{y1}" font-size="26" font-weight="700" fill="{color}">{}</text>
<text x="{tx}" y="{y2}" font-size="12" fill="#5b6270">{}</text>
"##,
        esc(big),
        esc(small),
        tx = x + 14.0,
        y1 = y + 34.0,
        y2 = y + 53.0,
    );
}

fn thumb_box(out: &mut String, x: f32, y: f32, image: Option<&[u8]>, empty: &str) {
    match image.and_then(|b| thumbnail(b, THUMB_W, THUMB_H)) {
        Some((png, w, h)) => {
            let b64 = base64::engine::general_purpose::STANDARD.encode(png);
            let _ = write!(
                out,
                r##"<rect x="{}" y="{}" width="{}" height="{}" fill="#fff" stroke="#c9ced6"/>
<image x="{x}" y="{y}" width="{w}" height="{h}" href="data:image/png;base64,{b64}"/>
"##,
                x - 0.5,
                y - 0.5,
                w + 1.0,
                h + 1.0
            );
        }
        None => {
            let _ = write!(
                out,
                r##"<rect x="{x}" y="{y}" width="{THUMB_W}" height="{THUMB_H}" fill="#f4f5f7" stroke="#c9ced6" stroke-dasharray="4 4"/>
<text x="{}" y="{}" font-size="13" text-anchor="middle" fill="#5b6270">{}</text>
"##,
                x + THUMB_W / 2.0,
                y + THUMB_H / 2.0 + 4.0,
                esc(empty)
            );
        }
    }
}

/// `date` is the upload time, already formatted.
pub fn svg(run: &RunRecord, date: &str, changes: &[Change]) -> String {
    let t: Totals = run.totals();
    let status = run.status();
    let (pill, pill_color) = match status {
        Status::Passed => ("PASSED", "#1a7f37"),
        Status::Failed => ("FAILED", "#c62828"),
        Status::Unknown => ("NO RESULT", "#6b7280"),
    };
    let failed: Vec<_> = run.scenarios.iter().filter(|s| s.status == Status::Failed).collect();
    let shown_failed = failed.len().min(MAX_FAILED);
    let shown = changes.len().min(MAX_CHANGES);

    let mut body = String::new();
    let mut y = 96.0;
    // Numbers.
    let tw = (W - 2.0 * PAD - 4.0 * 10.0) / 5.0;
    let known = run.has_messages;
    let tiles: [(String, &str, &str); 5] = [
        (
            if known { format!("{}/{}", t.passed, t.scenarios) } else { "-".into() },
            "Scenarios passed",
            if t.failed > 0 { "#c62828" } else { "#1a7f37" },
        ),
        (t.screens.to_string(), "Screens reached", "#1f2937"),
        ((t.matched).to_string(), "Snapshots matched", "#1a7f37"),
        (
            (t.written + t.updated + t.mismatch).to_string(),
            if t.mismatch > 0 { "changed, some failing" } else { "new or changed" },
            if t.mismatch > 0 { "#c62828" } else { "#b45309" },
        ),
        (t.unverified.to_string(), "unverified", "#6b7280"),
    ];
    for (i, (big, small, color)) in tiles.iter().enumerate() {
        tile(&mut body, PAD + i as f32 * (tw + 10.0), y, tw, big, small, color);
    }
    y += 64.0 + 24.0;

    if !failed.is_empty() {
        let _ = writeln!(body, r##"<text x="{PAD}" y="{y}" font-size="15" font-weight="700" fill="#1f2937">Failed Scenarios</text>"##);
        y += 8.0;
        for s in failed.iter().take(shown_failed) {
            y += 22.0;
            let step = s.steps.iter().find(|st| matches!(st.status.as_str(), "FAILED" | "AMBIGUOUS" | "UNDEFINED"));
            let line = match step {
                Some(st) => format!("{}  -  {}", s.name, st.text),
                None => s.name.clone(),
            };
            let _ = writeln!(
                body,
                r##"<rect x="{PAD}" y="{}" width="8" height="8" rx="2" fill="#c62828"/><text x="{}" y="{y}" font-size="13" fill="#1f2937">{}</text>"##,
                y - 9.0,
                PAD + 18.0,
                esc(&clip(&line, 100))
            );
        }
        if failed.len() > shown_failed {
            y += 22.0;
            let _ = writeln!(body, r##"<text x="{}" y="{y}" font-size="13" fill="#5b6270">and {} more</text>"##, PAD + 18.0, failed.len() - shown_failed);
        }
        y += 28.0;
    }

    if !changes.is_empty() {
        let _ = writeln!(body, r##"<text x="{PAD}" y="{y}" font-size="15" font-weight="700" fill="#1f2937">Changed Snapshots</text>"##);
        let _ = writeln!(body, r##"<text x="{}" y="{y}" font-size="12" fill="#5b6270">Baseline (main) on the left, this run on the right</text>"##, PAD + 190.0);
        y += 14.0;
        for c in changes.iter().take(shown) {
            let (name, color) = match c.outcome.as_str() {
                "mismatch" => ("FAILING", "#c62828"),
                "written" => ("NEW", "#b45309"),
                _ => ("UPDATED", "#b45309"),
            };
            let label_x = PAD;
            let before_x = PAD + 190.0;
            let after_x = before_x + THUMB_W + 44.0;
            let _ = writeln!(
                body,
                r##"<text x="{label_x}" y="{}" font-size="13" font-weight="600" fill="#1f2937">{}</text>
<text x="{label_x}" y="{}" font-size="11" font-weight="700" fill="{color}">{name}</text>"##,
                y + 22.0,
                esc(&clip(&c.label, 26)),
                y + 40.0
            );
            thumb_box(&mut body, before_x, y + 8.0, c.before.as_deref(), if c.outcome == "written" { "new Snapshot" } else { "not stored" });
            let _ = writeln!(
                body,
                r##"<text x="{}" y="{}" font-size="20" text-anchor="middle" fill="#5b6270">&gt;</text>"##,
                before_x + THUMB_W + 22.0,
                y + 8.0 + THUMB_H / 2.0 + 7.0
            );
            thumb_box(&mut body, after_x, y + 8.0, c.after.as_deref(), "no image");
            y += ROW_H;
        }
        if changes.len() > shown {
            let _ = writeln!(body, r##"<text x="{PAD}" y="{}" font-size="13" fill="#5b6270">and {} more changed Snapshots</text>"##, y + 12.0, changes.len() - shown);
            y += 28.0;
        }
    } else if t.screens > 0 || run.has_messages {
        let _ = writeln!(body, r##"<text x="{PAD}" y="{y}" font-size="14" fill="#5b6270">No Snapshots changed.</text>"##);
        y += 28.0;
    }

    let height = y + 12.0;
    let sub = format!("{}  |  {}  |  {}  |  {}", run.project, run.branch, run.commit.chars().take(7).collect::<String>(), date);
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{W}" height="{height}" viewBox="0 0 {W} {height}" font-family="Inter, 'DejaVu Sans', Arial, sans-serif">
<title>Hunt run {id}</title>
<rect width="{W}" height="{height}" fill="#ffffff"/>
<rect x="0" y="0" width="{W}" height="6" fill="{pill_color}"/>
<text x="{PAD}" y="42" font-size="22" font-weight="700" fill="#1f2937">Hunt run {id}</text>
<text x="{PAD}" y="66" font-size="13" fill="#5b6270">{sub}</text>
<rect x="{px}" y="24" width="120" height="30" rx="15" fill="{pill_color}"/>
<text x="{pcx}" y="44" font-size="13" font-weight="700" text-anchor="middle" fill="#ffffff">{pill}</text>
{body}</svg>
"##,
        id = esc(&run.id),
        sub = esc(&sub),
        px = W - PAD - 120.0,
        pcx = W - PAD - 60.0,
    )
}

/// Renders the SVG to PNG. `None` when no font is loaded (text would be
/// missing).
pub fn png(svg: &str, fonts: &Arc<resvg::usvg::fontdb::Database>) -> Option<Vec<u8>> {
    if fonts.is_empty() {
        return None;
    }
    let opt = resvg::usvg::Options { fontdb: fonts.clone(), ..Default::default() };
    let tree = resvg::usvg::Tree::from_str(svg, &opt).ok()?;
    let size = tree.size().to_int_size().scale_by(2.0)?;
    let mut pixmap = tiny_skia::Pixmap::new(size.width(), size.height())?;
    resvg::render(&tree, Transform::from_scale(2.0, 2.0), &mut pixmap.as_mut());
    pixmap.encode_png().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ScreenEntry, ScenarioResult, StepResult};

    fn solid(w: u32, h: u32, rgba: [u8; 4]) -> Vec<u8> {
        let mut p = Pixmap::new(w, h).unwrap();
        p.fill(tiny_skia::Color::from_rgba8(rgba[0], rgba[1], rgba[2], rgba[3]));
        p.encode_png().unwrap()
    }

    fn sample() -> RunRecord {
        RunRecord {
            id: "r1".into(), project: "shop".into(), branch: "feat <x>".into(), commit: "abcdef1234567890".into(), environment: None,
            uploaded_at_ms: 0, videos: vec![], has_messages: true, has_map: false,
            scenarios: vec![ScenarioResult {
                key: "f:1".into(), name: "Pay & go".into(), status: Status::Failed, error: None,
                steps: vec![StepResult { text: "I pay".into(), kind: "Action".into(), status: "FAILED".into() }],
            }],
            screens: vec![ScreenEntry {
                scenario_id: "f:1".into(), scenario: None, step: 0, step_text: None, screen: "checkout".into(), state: Some("declined".into()),
                outcome: Some("mismatch".into()), hash: Some("a".repeat(64)), status: Status::Failed,
            }],
        }
    }

    #[test]
    fn draws_numbers_failures_and_both_thumbnails() {
        let run = sample();
        let img = |h: &str| Some(solid(if h == "b" { 400 } else { 800 }, 600, [200, 30, 30, 255]));
        let c = changes(&run, |_| Some("b".into()), img);
        assert_eq!(c.len(), 1);
        assert!(c[0].before.is_some() && c[0].after.is_some());
        let svg = svg(&run, "2026-12-03 10:00 UTC", &c);
        assert!(svg.contains("FAILED"));
        assert!(svg.contains("Failed Scenarios") && svg.contains("Pay &amp; go"));
        assert!(svg.contains("checkout · declined"));
        assert!(svg.contains("feat &lt;x&gt;"), "text is escaped");
        assert_eq!(svg.matches("data:image/png;base64,").count(), 2);
        assert!(resvg::usvg::Tree::from_str(&svg, &Default::default()).is_ok(), "valid SVG");
    }

    #[test]
    fn a_new_snapshot_has_no_before_image() {
        let mut run = sample();
        run.screens[0].outcome = Some("written".into());
        let c = changes(&run, |_| None, |_| Some(solid(10, 10, [0, 0, 0, 255])));
        assert!(c[0].before.is_none());
        let svg = svg(&run, "d", &c);
        assert!(svg.contains("new Snapshot") && svg.contains("NEW"));
    }

    #[test]
    fn png_needs_a_font() {
        let svg = svg(&sample(), "d", &[]);
        assert!(png(&svg, &Arc::new(Default::default())).is_none());
    }
}
