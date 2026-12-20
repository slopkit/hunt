//! Recordings: asciicast files, and the commands found in them.
//!
//! Hunt records a Tape's shell with asciinema, so the cast holds the real
//! terminal output. The shell marks every command with OSC 133 sequences
//! (the "semantic prompt" marks terminals use for shell integration):
//! `ESC ] 133 ; C BEL` when a command starts running and `ESC ] 133 ; D ; <exit> BEL`
//! when it finished. Terminals and players ignore them; Hunt finds the
//! commands, their output and exit statuses by them.

use anyhow::{Context, Result, bail};
use serde::Serialize;
use serde_json::{Value, json};

use crate::screen;

/// An asciicast recording, in memory with absolute event times (seconds).
#[derive(Debug, Clone)]
pub struct Cast {
    pub width: u32,
    pub height: u32,
    /// Header fields other than version, size and timing.
    pub meta: serde_json::Map<String, Value>,
    pub events: Vec<Event>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub time: f64,
    /// `o` output, `i` input, `r` resize, `m` marker, `x` exit.
    pub kind: String,
    pub data: String,
}

impl Cast {
    /// Reads asciicast v2 or v3.
    pub fn parse(text: &str) -> Result<Cast> {
        let mut lines = text
            .lines()
            .filter(|l| !l.trim().is_empty() && !l.starts_with('#'));
        let header: Value = serde_json::from_str(lines.next().context("empty recording")?)
            .context("the first line of a recording is its JSON header")?;
        let version = header.get("version").and_then(Value::as_u64).unwrap_or(0);
        let (width, height) = match version {
            2 => (header.get("width"), header.get("height")),
            3 => (header.pointer("/term/cols"), header.pointer("/term/rows")),
            v => bail!("unsupported asciicast version {v}"),
        };
        let width = width.and_then(Value::as_u64).unwrap_or(80) as u32;
        let height = height.and_then(Value::as_u64).unwrap_or(24) as u32;
        let mut meta = header.as_object().cloned().unwrap_or_default();
        for key in [
            "version",
            "width",
            "height",
            "term",
            "duration",
            "idle_time_limit",
            "command",
        ] {
            meta.remove(key);
        }
        let mut events = Vec::new();
        let mut clock = 0.0;
        for (n, line) in lines.enumerate() {
            let v: Value = serde_json::from_str(line)
                .with_context(|| format!("event {} is not JSON", n + 1))?;
            let (Some(t), Some(kind)) = (
                v.get(0).and_then(Value::as_f64),
                v.get(1).and_then(Value::as_str),
            ) else {
                bail!("event {} is not [time, type, data]", n + 1);
            };
            // v3 stores the interval since the previous event.
            let time = if version == 3 {
                clock += t;
                clock
            } else {
                t
            };
            let data = match v.get(2) {
                Some(Value::String(s)) => s.clone(),
                Some(Value::Object(o)) if kind == "m" => o
                    .get("label")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                Some(other) => other.to_string(),
                None => String::new(),
            };
            events.push(Event {
                time,
                kind: kind.to_string(),
                data,
            });
        }
        Ok(Cast {
            width,
            height,
            meta,
            events,
        })
    }

    /// Writes asciicast v2, which every player reads.
    pub fn to_v2(&self) -> String {
        let mut header = self.meta.clone();
        header.insert("version".into(), json!(2));
        header.insert("width".into(), json!(self.width));
        header.insert("height".into(), json!(self.height));
        let mut out = Value::Object(header).to_string();
        out.push('\n');
        for e in &self.events {
            out.push_str(&json!([round(e.time), e.kind, e.data]).to_string());
            out.push('\n');
        }
        out
    }

    pub fn duration(&self) -> f64 {
        self.events.last().map(|e| e.time).unwrap_or(0.0)
    }

    /// VHS sizes its terminal once, right after the shell started. Takes that
    /// size into the header so players and `agg` start at the right size.
    pub fn settle_size(&mut self) {
        let sizes: Vec<(u32, u32)> = self
            .events
            .iter()
            .filter(|e| e.kind == "r")
            .filter_map(|e| {
                let (w, h) = e.data.split_once('x')?;
                Some((w.trim().parse().ok()?, h.trim().parse().ok()?))
            })
            .collect();
        if let Some(&(w, h)) = sizes.first()
            && sizes.iter().all(|s| *s == (w, h))
        {
            self.width = w;
            self.height = h;
            self.events.retain(|e| e.kind != "r");
        }
    }

    /// Collapses each `[start, end]` span to no time at all: the events stay,
    /// so the screen looks the same afterwards, but playback skips them.
    /// Spans must be sorted and disjoint.
    pub fn squash(&mut self, spans: &[(f64, f64)]) {
        for e in &mut self.events {
            let mut removed = 0.0;
            let mut t = e.time;
            for &(s, end) in spans {
                if e.time >= end {
                    removed += end - s;
                } else if e.time > s {
                    t = s;
                    break;
                } else {
                    break;
                }
            }
            e.time = (t - removed).max(0.0);
        }
    }

    /// Adds a marker (shown on a player's timeline, `[`/`]` jump between them).
    pub fn mark(&mut self, time: f64, label: &str) {
        // Before the events of the same moment: the marker names what follows.
        let at = self.events.partition_point(|e| e.time < time);
        self.events.insert(
            at,
            Event {
                time,
                kind: "m".into(),
                data: label.into(),
            },
        );
    }

    /// All output, and the time each byte offset of it appeared.
    fn stream(&self) -> Stream {
        let mut text = String::new();
        let mut starts = Vec::new();
        for e in self.events.iter().filter(|e| e.kind == "o") {
            starts.push((text.len(), e.time));
            text.push_str(&e.data);
        }
        Stream { text, starts }
    }

    /// The commands in the recording, by their OSC 133 marks.
    pub fn commands(&self) -> Vec<Recorded> {
        let stream = self.stream();
        let markers: Vec<(f64, String)> = self
            .events
            .iter()
            .filter(|e| e.kind == "m")
            .map(|e| (e.time, e.data.clone()))
            .collect();
        let mut out: Vec<Recorded> = Vec::new();
        // Where the prompt before the next command was printed.
        let mut prompt_at = (0usize, 0.0f64);
        let mut open: Option<(usize, usize, f64)> = None; // (output start, C offset, C time)
        let mut i = 0;
        while let Some(found) = stream.text[i..].find("\x1b]133;") {
            let at = i + found;
            let body_start = at + "\x1b]133;".len();
            let Some(len) = stream.text[body_start..].find(['\x07', '\x1b']) else {
                break;
            };
            let body = &stream.text[body_start..body_start + len];
            let end = body_start
                + len
                + if stream.text[body_start + len..].starts_with('\x07') {
                    1
                } else {
                    2
                };
            let time = stream.time_at(at);
            if body == "C" {
                open = Some((end, at, time));
            } else if let Some(rest) = body.strip_prefix('D') {
                if let Some((out_start, c_at, start)) = open.take() {
                    let exit = rest.trim_start_matches(';').parse().ok();
                    let typed = &stream.text[prompt_at.0..c_at];
                    let raw = &stream.text[out_start..at];
                    out.push(Recorded {
                        index: out.len(),
                        name: label_at(&markers, start).unwrap_or_else(|| typed_command(typed)),
                        typed_at: prompt_at.1,
                        start,
                        end: Some(time),
                        exit,
                        output: screen::render(raw),
                        timeline: stream.timeline(out_start, at),
                    });
                }
                prompt_at = (end, time);
            }
            i = end;
        }
        // A command still running when the recording stopped.
        if let Some((out_start, c_at, start)) = open {
            let typed = &stream.text[prompt_at.0..c_at];
            let raw = &stream.text[out_start..];
            out.push(Recorded {
                index: out.len(),
                name: label_at(&markers, start).unwrap_or_else(|| typed_command(typed)),
                typed_at: prompt_at.1,
                start,
                end: None,
                exit: None,
                output: screen::render(raw),
                timeline: stream.timeline(out_start, stream.text.len()),
            });
        }
        out
    }
}

fn round(t: f64) -> f64 {
    (t * 1_000_000.0).round() / 1_000_000.0
}

fn label_at(markers: &[(f64, String)], time: f64) -> Option<String> {
    markers
        .iter()
        .find(|(t, _)| (t - time).abs() < 0.0005)
        .map(|(_, l)| l.trim_start_matches("$ ").to_string())
}

/// The command line as echoed, without the prompt in front of it.
fn typed_command(echo: &str) -> String {
    let text = screen::render(echo);
    let line = text
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("");
    // VHS's prompt is "> "; other prompts end in "$ " or "# ".
    for sep in ["> ", "$ ", "# ", "% "] {
        if let Some(i) = line.find(sep) {
            return line[i + sep.len()..].trim().to_string();
        }
    }
    line.trim().to_string()
}

struct Stream {
    text: String,
    starts: Vec<(usize, f64)>,
}

impl Stream {
    fn time_at(&self, offset: usize) -> f64 {
        let i = self.starts.partition_point(|(o, _)| *o <= offset);
        self.starts
            .get(i.saturating_sub(1))
            .map(|s| s.1)
            .unwrap_or(0.0)
    }

    /// The visible characters printed in `[from, to)` with their times.
    fn timeline(&self, from: usize, to: usize) -> Vec<(f64, char)> {
        let mut out = Vec::new();
        let mut k = self
            .starts
            .partition_point(|(o, _)| *o <= from)
            .saturating_sub(1);
        while k < self.starts.len() && self.starts[k].0 < to {
            let (start, time) = self.starts[k];
            let end = self
                .starts
                .get(k + 1)
                .map(|s| s.0)
                .unwrap_or(self.text.len())
                .min(to);
            let piece = &self.text[start.max(from)..end];
            out.extend(
                screen::strip(piece)
                    .chars()
                    .filter(|c| !c.is_whitespace())
                    .map(|c| (time, c)),
            );
            k += 1;
        }
        out
    }
}

/// One command found in a recording.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Recorded {
    pub index: usize,
    /// The command line (from Hunt's marker, else as echoed).
    pub name: String,
    /// When the prompt before it appeared (typing starts after it).
    pub typed_at: f64,
    /// When it started running.
    pub start: f64,
    /// When it finished; `None` if it still ran when the recording stopped.
    pub end: Option<f64>,
    pub exit: Option<i32>,
    /// Its output, as rendered text.
    pub output: String,
    /// Each visible output character with the time it was printed, for
    /// finding where two recordings diverge.
    #[serde(skip)]
    pub timeline: Vec<(f64, char)>,
}

impl Recorded {
    pub fn duration(&self) -> Option<f64> {
        self.end.map(|e| e - self.start)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CAST: &str = r#"{"version":2,"width":80,"height":24}
[0.0, "o", "\u001b]133;D;0\u0007> "]
[0.2, "r", "40x10"]
[0.5, "o", "echo hi\r\n"]
[0.5, "o", "\u001b]133;C\u0007"]
[0.6, "o", "hi\r\n"]
[0.6, "o", "\u001b]133;D;0\u0007> "]
[1.0, "o", "false\r\n\u001b]133;C\u0007"]
[1.5, "o", "\u001b]133;D;1\u0007> "]
[2.0, "o", "sleep 9\r\n\u001b]133;C\u0007"]
[3.0, "o", "zz"]
"#;

    #[test]
    fn commands_by_osc_133() {
        let mut cast = Cast::parse(CAST).unwrap();
        cast.settle_size();
        assert_eq!((cast.width, cast.height), (40, 10));
        let cmds = cast.commands();
        assert_eq!(cmds.len(), 3);
        assert_eq!(cmds[0].name, "echo hi");
        assert_eq!(cmds[0].output, "hi");
        assert_eq!(
            (cmds[0].start, cmds[0].end, cmds[0].exit),
            (0.5, Some(0.6), Some(0))
        );
        assert_eq!(cmds[1].exit, Some(1));
        assert_eq!(cmds[1].typed_at, 0.6);
        assert_eq!(cmds[2].end, None);
        assert_eq!(cmds[2].output, "zz");
        assert_eq!(cmds[2].timeline, [(3.0, 'z'), (3.0, 'z')]);
    }

    #[test]
    fn squash_and_markers_round_trip() {
        let mut cast = Cast::parse(CAST).unwrap();
        cast.squash(&[(0.0, 0.6)]);
        assert_eq!(cast.events[3].time, 0.0);
        assert!((cast.events[6].time - 0.4).abs() < 1e-9);
        cast.mark(0.4, "$ false");
        let again = Cast::parse(&cast.to_v2()).unwrap();
        let cmds = again.commands();
        assert_eq!(cmds[1].name, "false");
        assert_eq!(cmds[0].duration(), Some(0.0));
    }

    #[test]
    fn reads_v3() {
        let v3 = "{\"version\":3,\"term\":{\"cols\":20,\"rows\":5}}\n[0.5, \"o\", \"a\"]\n[0.25, \"o\", \"b\"]\n";
        let cast = Cast::parse(v3).unwrap();
        assert_eq!(cast.width, 20);
        assert_eq!(cast.events[1].time, 0.75);
    }
}
