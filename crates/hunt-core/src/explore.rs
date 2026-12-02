//! Explorations: Steps given on the command line, run once against the same
//! Step definitions as a Scenario, without a `.feature` file.
//!
//! The Steps are wrapped in a Scenario of a made-up Feature so everything
//! downstream (Step Host, Stubs, browser, clock) behaves as in a run. The
//! Scenario carries the tag `@exploration`, and Snapshots are never written
//! (see `Update::Explore`).

use std::path::Path;

use anyhow::{Result, bail};

use crate::suite::{ScenarioRun, load_str};

/// The path an Exploration's Feature pretends to have.
pub const FEATURE_PATH: &str = "exploration.feature";
pub const TAG: &str = "exploration";

const KEYWORDS: [&str; 6] = ["Given", "When", "Then", "And", "But", "*"];

fn starts_step(line: &str) -> bool {
    if line.starts_with(' ') {
        return false;
    }
    let first = line.split_whitespace().next().unwrap_or("");
    KEYWORDS.contains(&first)
}

/// Steps as Gherkin lines. A line that does not start with a keyword is a
/// Step of its own, written with `*`; tables and doc strings stay with the
/// Step above them.
pub fn normalize(input: &str) -> Result<Vec<String>> {
    let mut lines: Vec<String> = Vec::new();
    // A doc string being read: its lines, before they are indented.
    let mut doc: Option<Vec<&str>> = None;
    for raw in input.lines() {
        let line = raw.trim_end();
        let trimmed = line.trim_start();
        let delimiter = trimmed.starts_with("\"\"\"") || trimmed.starts_with("```");
        match (&mut doc, delimiter) {
            (Some(body), true) => {
                let indent = body
                    .iter()
                    .filter(|l| !l.trim().is_empty())
                    .map(|l| l.len() - l.trim_start().len())
                    .min()
                    .unwrap_or(0);
                lines.push("  \"\"\"".into());
                lines.extend(body.iter().map(|l| format!("  {}", l.get(indent..).unwrap_or("")).trim_end().to_string()));
                lines.push("  \"\"\"".into());
                doc = None;
            }
            (Some(body), false) => body.push(line),
            (None, true) => doc = Some(Vec::new()),
            (None, false) if trimmed.is_empty() => {}
            (None, false) if trimmed.starts_with('|') => lines.push(format!("  {trimmed}")),
            (None, false) if starts_step(trimmed) => lines.push(trimmed.to_string()),
            (None, false) => lines.push(format!("* {trimmed}")),
        }
    }
    if doc.is_some() {
        bail!("a doc string is not closed");
    }
    if !lines.iter().any(|l| starts_step(l)) {
        bail!("no Steps given");
    }
    Ok(lines)
}

/// The `.feature` text for an Exploration (also what `--save` writes, minus
/// the tag).
pub fn feature_text(name: &str, steps: &[String], tag: bool) -> String {
    let mut out = String::new();
    if tag {
        out.push_str(&format!("@{TAG}\n"));
    }
    out.push_str(&format!("Feature: {name}\n\n  Scenario: {name}\n"));
    for line in steps {
        out.push_str(&format!("    {line}\n"));
    }
    out
}

/// Builds the one Scenario of an Exploration.
pub fn compile(name: &str, steps: &[String]) -> Result<ScenarioRun> {
    let source = feature_text(name, steps, true);
    let mut feature = load_str(Path::new(FEATURE_PATH), &source)?;
    let Some(scenario) = feature.scenarios.pop() else {
        bail!("no Steps given");
    };
    Ok(scenario)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_steps_in_a_tagged_scenario() {
        let steps = normalize("Given an Account \"Ada\"\nI sign in\nWhen I add:\n  | a | b |\n  | 1 | 2 |\n\nThen it works").unwrap();
        let s = compile("Try it", &steps).unwrap();
        assert_eq!(s.tags, vec![TAG]);
        let text: Vec<_> = s.steps.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(text, ["an Account \"Ada\"", "I sign in", "I add:", "it works"]);
        assert_eq!(s.steps[2].table.as_ref().unwrap().len(), 2);
    }

    #[test]
    fn keeps_doc_strings_together() {
        let steps = normalize("When I write:\n\"\"\"\nGiven not a step\n\"\"\"").unwrap();
        let s = compile("Doc", &steps).unwrap();
        assert_eq!(s.steps.len(), 1);
        assert_eq!(s.steps[0].doc_string.as_deref(), Some("Given not a step"));
    }

    #[test]
    fn refuses_empty_input() {
        assert!(normalize("  \n\n").is_err());
        assert!(normalize("When x:\n\"\"\"\nopen").is_err());
    }
}
