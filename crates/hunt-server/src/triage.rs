//! What a run means against main: which failures are new and which were
//! already failing there, which Scenarios and Tapes are flaky, and which
//! Recordings differ from main's.
//!
//! - **New failure**: it failed in this run, and the latest earlier main run
//!   that ran it passed it (or no earlier main run ran it).
//! - **Known failure**: it failed in this run and in the latest earlier main
//!   run that ran it.
//! - **Flaky**: across its last [`HISTORY`] results on main, plus this run,
//!   it went from passed to failed or back at least twice.

use std::sync::Arc;

use hunt_terminal::{Cast, align};

use crate::model::{RunRecord, Status, TapeRecord};

/// How many earlier main runs the history covers.
pub const HISTORY: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Scenario,
    Tape,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Novelty {
    New,
    Known,
}

/// One Scenario or Tape of the run, with what main says about it.
#[derive(Debug, Clone)]
pub struct Item {
    pub kind: Kind,
    /// The Scenario's key, or `tape:` and the Tape's key.
    pub key: String,
    /// Index into the run's `scenarios` or `tapes`.
    pub index: usize,
    pub name: String,
    pub status: Status,
    /// Set when the item failed.
    pub novelty: Option<Novelty>,
    /// Earlier results on main, oldest first: `(status, run id)`.
    pub history: Vec<(Status, String)>,
    pub flaky: bool,
}

impl Item {
    /// The HTML id of its row.
    pub fn anchor(&self) -> String {
        let prefix = match self.kind {
            Kind::Scenario => "s",
            Kind::Tape => "t",
        };
        format!("{prefix}{}", self.index)
    }

    pub fn mark(&self) -> hunt_view::Mark {
        status_mark(self.status, self.novelty, self.flaky)
    }
}

pub fn status_mark(status: Status, novelty: Option<Novelty>, flaky: bool) -> hunt_view::Mark {
    use hunt_view::Mark;
    match status {
        Status::Failed if novelty == Some(Novelty::Known) => Mark::KnownFailure,
        Status::Failed => Mark::NewFailure,
        Status::Passed if flaky => Mark::Flaky,
        Status::Passed => Mark::Passed,
        Status::Unknown => Mark::None,
    }
}

#[derive(Debug, Clone, Default)]
pub struct Triage {
    pub items: Vec<Item>,
}

impl Triage {
    pub fn new_failures(&self) -> impl Iterator<Item = &Item> {
        self.items
            .iter()
            .filter(|i| i.novelty == Some(Novelty::New))
    }
    pub fn known_failures(&self) -> impl Iterator<Item = &Item> {
        self.items
            .iter()
            .filter(|i| i.novelty == Some(Novelty::Known))
    }
    pub fn flaky(&self) -> impl Iterator<Item = &Item> {
        self.items.iter().filter(|i| i.flaky)
    }
    pub fn get(&self, kind: Kind, index: usize) -> Option<&Item> {
        self.items
            .iter()
            .find(|i| i.kind == kind && i.index == index)
    }
}

fn tape_key(t: &TapeRecord) -> String {
    format!("tape:{}", t.key)
}

fn tape_status(t: &TapeRecord) -> Status {
    if t.passed {
        Status::Passed
    } else {
        Status::Failed
    }
}

/// Main-branch runs uploaded before `run`, newest first, at most [`HISTORY`].
pub fn earlier_main(run: &RunRecord, runs: &[Arc<RunRecord>], main: &str) -> Vec<Arc<RunRecord>> {
    runs.iter()
        .filter(|r| r.branch == main && r.id != run.id && r.uploaded_at_ms <= run.uploaded_at_ms)
        .take(HISTORY)
        .cloned()
        .collect()
}

/// `earlier` is newest first, as [`earlier_main`] gives it.
pub fn triage(run: &RunRecord, earlier: &[Arc<RunRecord>]) -> Triage {
    let find = |r: &RunRecord, key: &str| -> Option<Status> {
        match key.strip_prefix("tape:") {
            Some(k) => r.tapes.iter().find(|t| t.key == k).map(tape_status),
            None => r.scenarios.iter().find(|s| s.key == key).map(|s| s.status),
        }
    };
    let mut items = Vec::new();
    let mut push = |kind: Kind, key: String, index: usize, name: String, status: Status| {
        // Oldest first.
        let history: Vec<(Status, String)> = earlier
            .iter()
            .rev()
            .filter_map(|r| {
                find(r, &key)
                    .filter(|s| *s != Status::Unknown)
                    .map(|s| (s, r.id.clone()))
            })
            .collect();
        let novelty = (status == Status::Failed).then(|| match history.last() {
            Some((Status::Failed, _)) => Novelty::Known,
            _ => Novelty::New,
        });
        let mut seq: Vec<Status> = history.iter().map(|(s, _)| *s).collect();
        if status != Status::Unknown {
            seq.push(status);
        }
        let flips = seq.windows(2).filter(|w| w[0] != w[1]).count();
        items.push(Item {
            kind,
            key,
            index,
            name,
            status,
            novelty,
            history,
            flaky: flips >= 2,
        });
    };
    for (i, s) in run.scenarios.iter().enumerate() {
        push(Kind::Scenario, s.key.clone(), i, s.name.clone(), s.status);
    }
    for (i, t) in run.tapes.iter().enumerate() {
        push(Kind::Tape, tape_key(t), i, t.name.clone(), tape_status(t));
    }
    Triage { items }
}

/// The same Tape's Recording in the latest earlier main run that has one.
pub fn baseline_recording<'a>(
    tape: &TapeRecord,
    earlier: &'a [Arc<RunRecord>],
) -> Option<(&'a RunRecord, &'a TapeRecord)> {
    earlier.iter().find_map(|r| {
        r.tapes
            .iter()
            .find(|t| t.key == tape.key && t.cast.is_some())
            .map(|t| (r.as_ref(), t))
    })
}

/// A Tape's Recording lined up against main's.
pub struct RecordingDiff {
    /// The main run the baseline Recording comes from.
    pub baseline_run: String,
    pub baseline_commit: String,
    /// Moments where the two differ; empty when they match.
    pub differences: usize,
    pub comparison: align::Comparison,
}

/// Compares a Tape's Recording with main's. `None` when either Recording is
/// missing or unreadable.
pub fn recording_diff(
    tape: &TapeRecord,
    earlier: &[Arc<RunRecord>],
    read: impl Fn(&str) -> Option<Vec<u8>>,
) -> Option<RecordingDiff> {
    let (base_run, base) = baseline_recording(tape, earlier)?;
    let parse = |hash: &str| -> Option<Cast> {
        let bytes = read(hash)?;
        let mut c = Cast::parse(std::str::from_utf8(&bytes).ok()?).ok()?;
        c.settle_size();
        Some(c)
    };
    let before = parse(base.cast.as_deref()?)?;
    let after = parse(tape.cast.as_deref()?)?;
    let comparison = align::compare(&before, &after);
    Some(RecordingDiff {
        baseline_run: base_run.id.clone(),
        baseline_commit: base_run.commit.clone(),
        differences: comparison.differences().len(),
        comparison,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ScenarioResult;

    fn run(
        id: &str,
        at: u64,
        branch: &str,
        results: &[(&str, Status)],
        tapes: &[(&str, bool)],
    ) -> Arc<RunRecord> {
        Arc::new(RunRecord {
            id: id.into(),
            project: "p".into(),
            branch: branch.into(),
            commit: format!("c{id}"),
            environment: None,
            uploaded_at_ms: at,
            has_messages: true,
            has_map: false,
            screens: vec![],
            videos: vec![],
            scenarios: results
                .iter()
                .map(|(k, s)| ScenarioResult {
                    key: (*k).into(),
                    name: (*k).into(),
                    status: *s,
                    steps: vec![],
                    error: None,
                    duration_ms: None,
                })
                .collect(),
            tapes: tapes
                .iter()
                .map(|(k, passed)| TapeRecord {
                    key: (*k).into(),
                    name: (*k).into(),
                    tape: format!("{k}.tape"),
                    passed: *passed,
                    error: None,
                    duration_ms: 0.0,
                    commands: vec![],
                    expectations: vec![],
                    cast: None,
                })
                .collect(),
        })
    }

    use Status::{Failed as F, Passed as P};

    #[test]
    fn failures_are_new_or_known_by_the_latest_main_run_that_ran_them() {
        let m1 = run(
            "m1",
            1,
            "main",
            &[("a", F), ("b", P)],
            &[("tapes/t", false)],
        );
        let m2 = run("m2", 2, "main", &[("b", P)], &[]);
        let feat = run(
            "f",
            3,
            "feat",
            &[("a", F), ("b", F), ("c", F)],
            &[("tapes/t", false)],
        );
        let all = vec![feat.clone(), m2, m1];
        let earlier = earlier_main(&feat, &all, "main");
        assert_eq!(
            earlier.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["m2", "m1"]
        );
        let t = triage(&feat, &earlier);
        let novelty = |k: &str| t.items.iter().find(|i| i.key == k).unwrap().novelty;
        assert_eq!(
            novelty("a"),
            Some(Novelty::Known),
            "m2 did not run a; m1 failed it"
        );
        assert_eq!(novelty("b"), Some(Novelty::New));
        assert_eq!(novelty("c"), Some(Novelty::New), "no history is new");
        assert_eq!(novelty("tape:tapes/t"), Some(Novelty::Known));
        assert_eq!(t.new_failures().count(), 2);
    }

    #[test]
    fn two_flips_make_a_scenario_flaky() {
        let runs: Vec<_> = [P, F, P, P]
            .iter()
            .enumerate()
            .map(|(i, s)| run(&format!("m{i}"), i as u64, "main", &[("a", *s)], &[]))
            .rev()
            .collect();
        let now = run("now", 10, "main", &[("a", P)], &[]);
        let t = triage(&now, &earlier_main(&now, &runs, "main"));
        let a = &t.items[0];
        assert!(a.flaky);
        assert_eq!(
            a.history.iter().map(|h| h.0).collect::<Vec<_>>(),
            [P, F, P, P],
            "oldest first"
        );
        assert_eq!(a.mark(), hunt_view::Mark::Flaky);

        let steady = run("now", 10, "main", &[("a", P)], &[]);
        let t = triage(&steady, &[run("m", 1, "main", &[("a", F)], &[])]);
        assert!(!t.items[0].flaky, "one flip is not flaky");
    }
}
