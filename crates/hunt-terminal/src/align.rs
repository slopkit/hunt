//! Comparing two recordings of the same Tape, command by command.
//!
//! Commands are paired by their text (a longest common subsequence, so a
//! command only one side ran does not shift the rest). Every paired command
//! then starts, and ends, at the same moment on both sides: where one side
//! was quicker it holds its last frame until the other catches up. With
//! `mycli --download` slower "before" than "after", the `rm out.txt` that
//! follows still starts at the same instant in both.

use serde::Serialize;

use crate::cast::{Cast, Event, Recorded};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Comparison {
    /// Both recordings, re-timed onto one timeline of this length.
    pub duration: f64,
    pub rows: Vec<Row>,
    #[serde(skip)]
    pub before: Cast,
    #[serde(skip)]
    pub after: Cast,
}

impl Comparison {
    /// Times (on the shared timeline) where the recordings differ, in order.
    pub fn differences(&self) -> Vec<f64> {
        self.rows
            .iter()
            .filter(|r| r.status != Status::Same)
            .map(|r| r.diverges_at.unwrap_or(r.at))
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    Same,
    /// Different output or exit status.
    Different,
    OnlyBefore,
    OnlyAfter,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    pub command: String,
    /// When the command starts on the shared timeline.
    pub at: f64,
    pub status: Status,
    /// The first moment both sides show where its output differs, on the
    /// shared timeline.
    pub diverges_at: Option<f64>,
    pub before: Option<Recorded>,
    pub after: Option<Recorded>,
}

/// Pairs commands and re-times both recordings so paired commands line up.
pub fn compare(before: &Cast, after: &Cast) -> Comparison {
    let a = before.commands();
    let b = after.commands();
    let pairs = lcs(&a, &b);

    // Anchors: moments that must coincide. The start of both recordings, the
    // start and end of every paired command, the end of both recordings.
    let mut anchors: Vec<(f64, f64)> = vec![(0.0, 0.0)];
    let push = |x: f64, y: f64, anchors: &mut Vec<(f64, f64)>| {
        let (px, py) = anchors.last().copied().unwrap_or((0.0, 0.0));
        if x >= px && y >= py {
            anchors.push((x, y));
        }
    };
    for &(i, j) in &pairs {
        push(a[i].typed_at, b[j].typed_at, &mut anchors);
        push(a[i].start, b[j].start, &mut anchors);
        if let (Some(x), Some(y)) = (a[i].end, b[j].end) {
            push(x, y, &mut anchors);
        }
    }
    push(before.duration(), after.duration(), &mut anchors);
    let mut shared = vec![0.0];
    let mut total = 0.0;
    for w in anchors.windows(2) {
        total += (w[1].0 - w[0].0).max(w[1].1 - w[0].1);
        shared.push(total);
    }
    let map_a = Retime {
        from: anchors.iter().map(|p| p.0).collect(),
        to: shared.clone(),
    };
    let map_b = Retime {
        from: anchors.iter().map(|p| p.1).collect(),
        to: shared.clone(),
    };
    let duration = total;

    let mut rows = Vec::new();
    let (mut i, mut j) = (0, 0);
    let mut paired = pairs.iter().peekable();
    loop {
        let next = paired.peek().copied();
        if let Some(&(pi, pj)) = next.filter(|&&(pi, pj)| pi == i && pj == j) {
            rows.push(pair_row(&a[pi], &b[pj], &map_a, &map_b));
            paired.next();
            i += 1;
            j += 1;
            continue;
        }
        let (stop_i, stop_j) = next.map(|&(pi, pj)| (pi, pj)).unwrap_or((a.len(), b.len()));
        if i < stop_i {
            rows.push(lone_row(&a[i], &map_a, Status::OnlyBefore));
            i += 1;
        } else if j < stop_j {
            rows.push(lone_row(&b[j], &map_b, Status::OnlyAfter));
            j += 1;
        } else {
            break;
        }
    }
    rows.sort_by(|x, y| x.at.total_cmp(&y.at));

    let mut before = map_a.cast(before, duration);
    let mut after = map_b.cast(after, duration);
    for row in &rows {
        let label = match row.status {
            Status::Same => format!("$ {}", row.command),
            _ => format!("≠ {}", row.command),
        };
        before.mark(row.at, &label);
        after.mark(row.at, &label);
    }
    Comparison {
        duration,
        rows,
        before,
        after,
    }
}

fn pair_row(a: &Recorded, b: &Recorded, map_a: &Retime, map_b: &Retime) -> Row {
    let at = map_a.map(a.start);
    let same_output = a.output == b.output;
    let status = if same_output && a.exit == b.exit && a.end.is_some() == b.end.is_some() {
        Status::Same
    } else {
        Status::Different
    };
    let diverges_at = (status == Status::Different).then(|| {
        if same_output {
            // Only the exit status differs: the moment the command ended.
            return a
                .end
                .map(|e| map_a.map(e))
                .or(b.end.map(|e| map_b.map(e)))
                .unwrap_or(at);
        }
        let k = a
            .timeline
            .iter()
            .zip(&b.timeline)
            .take_while(|(x, y)| x.1 == y.1)
            .count();
        let ta = a.timeline.get(k).map(|t| map_a.map(t.0));
        let tb = b.timeline.get(k).map(|t| map_b.map(t.0));
        match (ta, tb) {
            // When both sides show it, so a jump there shows the difference.
            (Some(x), Some(y)) => x.max(y),
            (Some(x), None) | (None, Some(x)) => x,
            // Same characters, laid out differently (cursor moves): its start.
            (None, None) => at,
        }
    });
    Row {
        command: a.name.clone(),
        at,
        status,
        diverges_at,
        before: Some(a.clone()),
        after: Some(b.clone()),
    }
}

fn lone_row(r: &Recorded, map: &Retime, status: Status) -> Row {
    let at = map.map(r.start);
    let (before, after) = match status {
        Status::OnlyBefore => (Some(r.clone()), None),
        _ => (None, Some(r.clone())),
    };
    Row {
        command: r.name.clone(),
        at,
        status,
        diverges_at: Some(at),
        before,
        after,
    }
}

/// Longest common subsequence of command names: the paired indices.
fn lcs(a: &[Recorded], b: &[Recorded]) -> Vec<(usize, usize)> {
    let (n, m) = (a.len(), b.len());
    let mut len = vec![vec![0usize; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            len[i][j] = if a[i].name == b[j].name {
                len[i + 1][j + 1] + 1
            } else {
                len[i + 1][j].max(len[i][j + 1])
            };
        }
    }
    let (mut i, mut j, mut out) = (0, 0, Vec::new());
    while i < n && j < m {
        if a[i].name == b[j].name {
            out.push((i, j));
            i += 1;
            j += 1;
        } else if len[i + 1][j] >= len[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

/// A piecewise map from one recording's times to the shared timeline: between
/// two anchors time runs at normal speed, then holds until the next anchor.
struct Retime {
    from: Vec<f64>,
    to: Vec<f64>,
}

impl Retime {
    fn map(&self, t: f64) -> f64 {
        let k = self.from.partition_point(|&a| a <= t).saturating_sub(1);
        let mapped = self.to[k] + (t - self.from[k]);
        match self.to.get(k + 1) {
            Some(&next) => mapped.min(next),
            None => mapped,
        }
    }

    fn cast(&self, cast: &Cast, duration: f64) -> Cast {
        let mut out = cast.clone();
        out.events = cast
            .events
            .iter()
            .filter(|e| e.kind != "m" && e.kind != "x")
            .map(|e| Event {
                time: self.map(e.time),
                ..e.clone()
            })
            .collect();
        // Both sides last as long as the shared timeline.
        out.events.push(Event {
            time: duration,
            kind: "o".into(),
            data: String::new(),
        });
        out
    }
}

/// A line diff of two outputs: `(' ' | '-' | '+', line)`.
pub fn diff_lines<'a>(before: &'a str, after: &'a str) -> Vec<(char, &'a str)> {
    let a: Vec<&str> = before.lines().collect();
    let b: Vec<&str> = after.lines().collect();
    let (n, m) = (a.len(), b.len());
    let mut len = vec![vec![0usize; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            len[i][j] = if a[i] == b[j] {
                len[i + 1][j + 1] + 1
            } else {
                len[i + 1][j].max(len[i][j + 1])
            };
        }
    }
    let (mut i, mut j, mut out) = (0, 0, Vec::new());
    while i < n || j < m {
        if i < n && j < m && a[i] == b[j] {
            out.push((' ', a[i]));
            i += 1;
            j += 1;
        } else if i < n && (j == m || len[i + 1][j] >= len[i][j + 1]) {
            out.push(('-', a[i]));
            i += 1;
        } else {
            out.push(('+', b[j]));
            j += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cast(download_secs: f64, saved: &str) -> Cast {
        let d = download_secs;
        let text = format!(
            "{{\"version\":2,\"width\":40,\"height\":10}}\n\
             [0.0, \"o\", \"\\u001b]133;D;0\\u0007> \"]\n\
             [1.0, \"o\", \"mycli --download\\r\\n\\u001b]133;C\\u0007\"]\n\
             [{t1}, \"o\", \"{saved}\\r\\n\"]\n\
             [{t2}, \"o\", \"\\u001b]133;D;0\\u0007> \"]\n\
             [{t3}, \"o\", \"rm out.txt\\r\\n\\u001b]133;C\\u0007\"]\n\
             [{t4}, \"o\", \"\\u001b]133;D;0\\u0007> \"]\n",
            t1 = 1.0 + d * 0.9,
            t2 = 1.0 + d,
            t3 = 2.0 + d,
            t4 = 2.1 + d,
        );
        Cast::parse(&text).unwrap()
    }

    #[test]
    fn the_command_after_a_slow_one_starts_together() {
        let before = cast(5.0, "saved out.txt");
        let after = cast(1.0, "saved out.txt");
        let c = compare(&before, &after);
        assert_eq!(c.rows.len(), 2);
        assert!(c.rows.iter().all(|r| r.status == Status::Same));
        // `rm out.txt` starts at 7.0 before and 3.0 after; on the shared
        // timeline both start at 7.0.
        assert_eq!(c.rows[1].command, "rm out.txt");
        assert!((c.rows[1].at - 7.0).abs() < 1e-9);
        let start = |cast: &Cast| {
            cast.events
                .iter()
                .find(|e| e.data.starts_with("rm out.txt"))
                .unwrap()
                .time
        };
        assert!((start(&c.before) - 7.0).abs() < 1e-9);
        assert!((start(&c.after) - 7.0).abs() < 1e-9);
        assert!((c.before.duration() - c.after.duration()).abs() < 1e-9);
        assert!(c.differences().is_empty());
    }

    #[test]
    fn output_differences_point_at_the_first_differing_character() {
        let before = cast(5.0, "saved out.txt");
        let after = cast(1.0, "saved OUT.txt");
        let c = compare(&before, &after);
        assert_eq!(c.rows[0].status, Status::Different);
        // "saved " matches; "o"/"O" differ. after printed it at 1.9 (1.9 on
        // the shared timeline), before at 5.5: both show it from 5.5.
        assert!((c.rows[0].diverges_at.unwrap() - 5.5).abs() < 1e-9);
        assert_eq!(c.differences().len(), 1);
    }

    #[test]
    fn a_command_only_one_side_ran() {
        let before = cast(1.0, "ok");
        let text = before.to_v2().replace("rm out.txt", "ls");
        let after = Cast::parse(&text).unwrap();
        let c = compare(&before, &after);
        let statuses: Vec<_> = c.rows.iter().map(|r| r.status).collect();
        assert_eq!(
            statuses,
            [Status::Same, Status::OnlyBefore, Status::OnlyAfter]
        );
    }

    #[test]
    fn line_diff() {
        let d = diff_lines("a\nb\nc", "a\nB\nc");
        assert_eq!(d, [(' ', "a"), ('-', "b"), ('+', "B"), (' ', "c")]);
    }
}
