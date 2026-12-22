//! The look Hunt's pages share: the hosted viewer (`hunt serve`) and the
//! local Tape pages (`hunt tape run`, `hunt tape compare`). One stylesheet,
//! the Hunt mark, icons and the square result cell, so a run page, a
//! Recording and an Aligned Comparison read as one product.
//!
//! Both build on SlopKit UI's `vk-*` components and its Hunt palette. The
//! server's Topcoat pages bundle them; the local Tape pages are plain strings
//! that load them from https://ui.slopkit.dev (and fall back to the system
//! font stack offline).

use std::fmt::Write as _;

/// Escapes text for HTML element content and quoted attributes.
pub fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// The outcome of a Scenario, a Tape or a Step, as a cell or a mark shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Passed,
    /// Failed, and did not fail on main before.
    NewFailure,
    /// Failed, and failed on main before too.
    KnownFailure,
    /// Passed this time, but its recent results flip.
    Flaky,
    /// Skipped, not run, or no result.
    None,
}

impl Mark {
    pub fn class(self) -> &'static str {
        match self {
            Mark::Passed => "c-pass",
            Mark::NewFailure => "c-new",
            Mark::KnownFailure => "c-known",
            Mark::Flaky => "c-flaky",
            Mark::None => "c-none",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Mark::Passed => "passed",
            Mark::NewFailure => "new failure",
            Mark::KnownFailure => "known failure",
            Mark::Flaky => "flaky",
            Mark::None => "no result",
        }
    }
}

/// One square result cell. `href` makes it a link (the verdict strip),
/// `title` is its tooltip and accessible name.
pub fn cell(mark: Mark, title: &str, href: Option<&str>) -> String {
    match href {
        Some(h) => format!(
            r#"<a class="cell {}" href="{}" title="{t}" aria-label="{t}"></a>"#,
            mark.class(),
            esc(h),
            t = esc(title)
        ),
        None => format!(
            r#"<span class="cell {}" title="{t}" role="img" aria-label="{t}"></span>"#,
            mark.class(),
            t = esc(title)
        ),
    }
}

/// A row of small cells, oldest first: the recent results of one Scenario or
/// Tape. `marks` holds `(mark, title)`.
pub fn history(marks: &[(Mark, String)]) -> String {
    if marks.is_empty() {
        return r#"<span class="h-hist h-hist-empty">no history</span>"#.into();
    }
    let mut out = String::from(
        r#"<span class="h-hist" role="list" aria-label="Recent results on main, oldest first">"#,
    );
    for (m, t) in marks {
        let _ = write!(
            out,
            r#"<span role="listitem" class="hcell {}" title="{t}" aria-label="{t}"></span>"#,
            m.class(),
            t = esc(t)
        );
    }
    out.push_str("</span>");
    out
}

/// Inline icons, drawn on a 24-unit grid with a 2-unit stroke.
pub fn icon(name: &str) -> String {
    let body = match name {
        "check" => r#"<path d="M20 6 9 17l-5-5"/>"#,
        "x" => r#"<path d="M18 6 6 18M6 6l12 12"/>"#,
        "minus" => r#"<path d="M5 12h14"/>"#,
        "chevron" => r#"<path d="m9 18 6-6-6-6"/>"#,
        "arrow" => r#"<path d="M5 12h14M13 6l6 6-6 6"/>"#,
        "copy" => r#"<rect x="9" y="9" width="12" height="12"/><path d="M5 15H3V3h12v2"/>"#,
        "external" => r#"<path d="M15 3h6v6M10 14 21 3M18 13v8H3V6h8"/>"#,
        "terminal" => r#"<path d="m4 17 6-6-6-6M12 19h8"/>"#,
        "image" => {
            r#"<rect x="3" y="3" width="18" height="18"/><circle cx="9" cy="9" r="2"/><path d="m21 15-5-5L5 21"/>"#
        }
        "play" => r#"<path d="M6 4v16l14-8z"/>"#,
        "pause" => r#"<path d="M7 4v16M17 4v16"/>"#,
        "prev" => r#"<path d="m15 18-6-6 6-6"/>"#,
        "next" => r#"<path d="m9 18 6-6-6-6"/>"#,
        "flaky" => r#"<path d="M3 12h4l3-8 4 16 3-8h4"/>"#,
        _ => "",
    };
    format!(
        r#"<svg class="i" viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="square" stroke-linejoin="miter" aria-hidden="true">{body}</svg>"#
    )
}

/// The Hunt mark: an arrow in flight, amber. `size` in CSS pixels.
pub fn logo(size: u32) -> String {
    format!(
        r#"<svg class="mark" viewBox="0 0 512 512" width="{size}" height="{size}" aria-hidden="true"><g fill="none" stroke="var(--vk-color-primary, #eab308)" stroke-width="46" stroke-linecap="round" stroke-linejoin="round">{MARK_PATHS}</g></svg>"#
    )
}

/// The mark's strokes in a 512-unit box, for SVG images that draw it.
pub const MARK_PATHS: &str = r#"<path d="M130 380 385 125"/><path d="M290 125h95v95"/><path d="M175 285h50v50"/><path d="M125 335h50v50"/>"#;

/// Hunt's own stylesheet, on top of slopkit-ui and its Hunt palette.
pub const CSS: &str = include_str!("../hunt.css");

/// Hunt's viewer script: diff modes, strip jumps, Recording players.
pub const JS: &str = include_str!("../hunt.js");

/// Where the slopkit-ui library is hosted, for pages that are not served by
/// `hunt serve` (the local Tape pages).
pub const UI_BASE: &str = "https://ui.slopkit.dev";

/// The `<head>` of a page that stands alone: slopkit-ui and the Hunt palette
/// from [`UI_BASE`], the faces from Google Fonts, Hunt's stylesheet inline.
pub fn standalone_head(title: &str, extra: &str) -> String {
    format!(
        r#"<meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta name="color-scheme" content="light dark"><title>{t}</title><link rel="icon" href="data:image/svg+xml,{FAVICON}"><link rel="preconnect" href="https://fonts.gstatic.com" crossorigin><link rel="stylesheet" href="https://fonts.googleapis.com/css2?family=JetBrains+Mono:wght@400;600&family=Schibsted+Grotesk:wght@400;500;600;700&display=swap"><link rel="stylesheet" href="{UI_BASE}/slopkit-ui.css"><link rel="stylesheet" href="{UI_BASE}/themes/hunt.css" data-vk-palette="hunt"><script type="module" src="{UI_BASE}/vk-all.js"></script><style>{CSS}</style>{extra}"#,
        t = esc(title)
    )
}

/// A page that stands alone: [`standalone_head`], the navbar with the mark
/// and `crumb`, `body` in `<main>`, then `tail` (scripts) and Hunt's script.
pub fn standalone_page(title: &str, crumb: &str, body: &str, head: &str, tail: &str) -> String {
    format!(
        r#"<!doctype html><html lang="en"><head>{h}</head><body><vk-navbar label="Hunt">{brand}</vk-navbar><main class="h-main">{body}</main>{tail}<script>{JS}</script></body></html>"#,
        h = standalone_head(title, head),
        brand = brand(crumb, None),
    )
}

/// The navbar's brand: the mark, "hunt", and a crumb (HTML-escaped here).
pub fn brand(crumb: &str, href: Option<&str>) -> String {
    let crumb = if crumb.is_empty() {
        String::new()
    } else {
        format!(r#"<span class="crumb">{}</span>"#, esc(crumb))
    };
    match href {
        Some(h) => format!(
            r#"<a slot="brand" class="h-brand" href="{}">{}<span class="word">hunt</span>{crumb}</a>"#,
            esc(h),
            logo(22)
        ),
        None => format!(
            r#"<span slot="brand" class="h-brand">{}<span class="word">hunt</span>{crumb}</span>"#,
            logo(22)
        ),
    }
}

/// The mark on ink as a URL-encoded SVG, for `<link rel=icon>`.
pub const FAVICON: &str = "%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 512 512'%3E%3Crect width='512' height='512' rx='96' fill='%230a0d14'/%3E%3Cg fill='none' stroke='%23eab308' stroke-width='46' stroke-linecap='round' stroke-linejoin='round'%3E%3Cpath d='M130 380 385 125'/%3E%3Cpath d='M290 125h95v95'/%3E%3Cpath d='M175 285h50v50'/%3E%3Cpath d='M125 335h50v50'/%3E%3C/g%3E%3C/svg%3E";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_html() {
        assert_eq!(
            esc(r#"<a href="x">&'"#),
            "&lt;a href=&quot;x&quot;&gt;&amp;&#39;"
        );
    }

    #[test]
    fn a_standalone_page_loads_the_library_and_escapes_the_title() {
        let p = standalone_page("a <b>", "Tape", "<p>hi</p>", "", "");
        assert!(p.starts_with("<!doctype html>"));
        assert!(p.contains("<title>a &lt;b&gt;</title>"));
        assert!(
            p.contains("https://ui.slopkit.dev/slopkit-ui.css")
                && p.contains("<vk-navbar")
                && p.contains("<p>hi</p>")
        );
    }

    #[test]
    fn cells_name_their_result() {
        let c = cell(Mark::NewFailure, "Pay & go", Some("#s1"));
        assert!(c.contains("c-new") && c.contains("href=\"#s1\"") && c.contains("Pay &amp; go"));
        assert!(history(&[]).contains("no history"));
    }
}
