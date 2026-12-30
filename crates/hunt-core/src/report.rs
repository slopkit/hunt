//! Human-readable output for a run.

use std::fmt::Write;

use crate::protocol::StepStatus;
use crate::runner::ScenarioOutcome;

pub fn symbol(status: StepStatus) -> &'static str {
    match status {
        StepStatus::Passed => "✓",
        StepStatus::Failed => "✗",
        StepStatus::Undefined => "?",
        StepStatus::Ambiguous => "‼",
        StepStatus::Skipped => "-",
    }
}

pub fn scenario(outcome: &ScenarioOutcome) -> String {
    let mut out = String::new();
    let s = &outcome.scenario;
    let _ = writeln!(
        out,
        "{} {} › {}  ({:.0} ms)",
        symbol(outcome.status()),
        s.feature,
        s.name,
        outcome.duration_ms
    );
    for (index, step) in outcome.steps.iter().enumerate() {
        let _ = writeln!(
            out,
            "    {} {}{}",
            symbol(step.status),
            step.step.keyword,
            step.step.text
        );
        for log in outcome.logs.iter().filter(|l| l.step == index) {
            for line in log.message.lines() {
                let _ = writeln!(out, "        │ {line}");
            }
        }
        if let Some(value) = &step.value {
            if !value.is_null() {
                let text = serde_json::to_string_pretty(value).unwrap_or_default();
                for (i, line) in text.lines().enumerate() {
                    let _ = writeln!(out, "        {}{line}", if i == 0 { "→ " } else { "  " });
                }
            }
        }
        if let Some(err) = &step.error {
            for line in err.message.lines() {
                let _ = writeln!(out, "        {line}");
            }
        }
        if step.status == StepStatus::Undefined {
            let _ = writeln!(out, "        no Step definition matches this text");
        }
        for c in &step.candidates {
            let _ = writeln!(out, "        matches: {c}");
        }
    }
    if let Some(err) = &outcome.hook_error {
        for line in err.message.lines() {
            let _ = writeln!(out, "    {line}");
        }
    }
    out
}

pub fn summary(outcomes: &[ScenarioOutcome]) -> String {
    let count = |s: StepStatus| outcomes.iter().filter(|o| o.status() == s).count();
    format!(
        "{} scenarios: {} passed, {} failed, {} undefined, {} ambiguous",
        outcomes.len(),
        count(StepStatus::Passed),
        count(StepStatus::Failed),
        count(StepStatus::Undefined),
        count(StepStatus::Ambiguous),
    )
}
