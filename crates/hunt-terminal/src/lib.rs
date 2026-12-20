//! Hunt's command-line testing: Tapes, their Recordings, and Aligned
//! Comparisons of two Recordings. See `docs/terminal.md` and the ADR
//! `2026-12-20-tapes-vhs-asciinema-osc133-adr.md`.
//!
//! The crate knows nothing of Scenarios or Step Hosts: `hunt-core` exposes
//! [`record::run`] to Steps as the `terminal.tape` core service, and
//! `hunt-cli` wraps the rest as `hunt tape`.
//!
//! - [`tape`]: VHS `.tape` files with Hunt's `Expect`, `ExpectNot`, `ExpectExit`.
//! - [`record`]: runs a Tape through VHS with the shell recorded by asciinema.
//! - [`cast`]: asciicast files and the commands found in them (OSC 133 marks).
//! - [`align`]: pairs the commands of two Recordings and re-times both so
//!   paired commands start together.
//! - [`html`]: pages that play a Recording, or two of them in step.

pub mod align;
pub mod cast;
pub mod html;
pub mod record;
pub mod screen;
pub mod shim;
pub mod tape;

use std::path::{Path, PathBuf};
use std::process::Stdio;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

pub use align::{Comparison, Status};
pub use cast::Cast;
pub use record::TapeRun;

/// `[terminal]` in hunt.toml.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TerminalConfig {
    /// Where `hunt tape run` looks for `*.tape` files (directory or file).
    #[serde(default = "default_tapes")]
    pub tapes: PathBuf,
    /// Video formats VHS renders when a Tape has no `Output` of its own:
    /// `mp4`, `webm`, `gif`.
    #[serde(default = "default_outputs")]
    pub outputs: Vec<String>,
    /// Directory the Tape's shell starts in, relative to hunt.toml. Default:
    /// the Tape's own directory.
    #[serde(default)]
    pub workdir: Option<PathBuf>,
    /// Timeout of the `Wait` Hunt inserts before a command's expectations
    /// (0: insert none).
    #[serde(default = "default_wait")]
    pub wait_secs: u64,
    /// Longest a whole Tape may run.
    #[serde(default = "default_timeout")]
    pub timeout_secs: u64,
    #[serde(default = "default_vhs")]
    pub vhs: Vec<String>,
    #[serde(default = "default_asciinema")]
    pub asciinema: Vec<String>,
    /// Renders recordings to GIF for side-by-side videos.
    #[serde(default = "default_agg")]
    pub agg: Vec<String>,
    #[serde(default = "default_ffmpeg")]
    pub ffmpeg: Vec<String>,
}

impl Default for TerminalConfig {
    fn default() -> Self {
        TerminalConfig {
            tapes: default_tapes(),
            outputs: default_outputs(),
            workdir: None,
            wait_secs: default_wait(),
            timeout_secs: default_timeout(),
            vhs: default_vhs(),
            asciinema: default_asciinema(),
            agg: default_agg(),
            ffmpeg: default_ffmpeg(),
        }
    }
}

fn default_tapes() -> PathBuf {
    "tapes".into()
}
fn default_outputs() -> Vec<String> {
    vec!["mp4".into()]
}
fn default_wait() -> u64 {
    15
}
fn default_timeout() -> u64 {
    600
}
fn default_vhs() -> Vec<String> {
    vec!["vhs".into()]
}
fn default_asciinema() -> Vec<String> {
    vec!["asciinema".into()]
}
fn default_agg() -> Vec<String> {
    vec!["agg".into()]
}
fn default_ffmpeg() -> Vec<String> {
    vec!["ffmpeg".into()]
}

/// The `*.tape` files under `path` (or `path` itself), sorted.
pub fn discover(path: &Path) -> Result<Vec<PathBuf>> {
    if path.is_file() {
        return Ok(vec![path.to_path_buf()]);
    }
    if !path.is_dir() {
        bail!("no Tapes: {} does not exist", path.display());
    }
    let pattern = path.join("**/*.tape");
    let mut out: Vec<PathBuf> = glob::glob(pattern.to_str().context("path is not UTF-8")?)?
        .filter_map(Result::ok)
        .collect();
    out.sort();
    Ok(out)
}

/// `s` as a file name: lowercase ASCII letters and digits joined by `-`.
pub fn slug(s: &str) -> String {
    let s = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>()
        .split('-')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    if s.is_empty() { "tape".into() } else { s }
}

/// The Tapes under each of `roots` (files or directories), in order.
pub fn tapes(roots: &[PathBuf]) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    for r in roots {
        out.extend(discover(r)?);
    }
    if out.is_empty() {
        bail!("no .tape files found");
    }
    Ok(out)
}

/// Where a run puts one Tape's files: `<run_dir>/<tape path under tapes_root>`,
/// with `/` written as `__` so nested Tapes stay one directory deep.
pub fn tape_dir(run_dir: &Path, tapes_root: &Path, tape: &Path) -> PathBuf {
    let rel = tape
        .strip_prefix(tapes_root)
        .unwrap_or(tape)
        .with_extension("");
    run_dir.join(rel.to_string_lossy().replace('/', "__"))
}

/// A recording named on the command line: a `.cast` file, a Tape run's
/// directory, or `RUN/TAPE` in `artifacts` (runs keep Tapes in `RUN/tapes/`).
pub fn find_recording(artifacts: Option<&Path>, arg: &str) -> Result<PathBuf> {
    let path = Path::new(arg);
    if path.exists() {
        return find_cast(path);
    }
    if let (Some(artifacts), Some((run, tape))) = (artifacts, arg.split_once('/')) {
        let dir = artifacts
            .join(run)
            .join("tapes")
            .join(tape.trim_end_matches(".tape").replace('/', "__"));
        if dir.is_dir() {
            return find_cast(&dir);
        }
    }
    bail!("no recording at {arg} (give a .cast file, a Tape run's directory, or RUN/TAPE)")
}

/// Default directory of a comparison: `<base>/compare/<before>-vs-<after>`.
pub fn compare_dir(base: &Path, before: &str, after: &str) -> PathBuf {
    let name = |s: &str| s.trim_end_matches(".cast").replace(['/', '.'], "-");
    base.join("compare")
        .join(format!("{}-vs-{}", name(before), name(after)))
}

/// A Tape's commands and expectations as text, for `hunt tape list`.
pub fn listing(tape: &tape::Tape, shown: impl Fn(&Path) -> String) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    let _ = writeln!(out, "Tape: {}", shown(&tape.path));
    for c in &tape.commands {
        let _ = writeln!(
            out,
            "  $ {}{}",
            c.label(),
            if c.hidden { "  (hidden)" } else { "" }
        );
        for e in tape.expectations.iter().filter(|e| e.command == c.index) {
            let _ = writeln!(out, "      {}", e.kind);
        }
    }
    out
}

/// A Tape's commands and expectations as JSON, for `hunt tape list --json`.
pub fn listing_json(tape: &tape::Tape) -> serde_json::Value {
    serde_json::json!({
        "tape": tape.path,
        "shell": tape.shell,
        "outputs": tape.outputs,
        "commands": tape.commands,
        "expectations": tape.expectations,
    })
}

/// A comparison as text: one line per command, differences with a link
/// into the page.
pub fn compare_report(c: &Compared, shown: impl Fn(&Path) -> String) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    let took = |s: &Option<cast::Recorded>| match s {
        Some(s) => format!(
            "exit {}, {}",
            s.exit.map(|e| e.to_string()).unwrap_or_else(|| "—".into()),
            s.duration()
                .map(|d| format!("{d:.1} s"))
                .unwrap_or_else(|| "—".into())
        ),
        None => "not run".into(),
    };
    for r in &c.comparison.rows {
        let mark = match r.status {
            Status::Same => "=",
            Status::Different => "≠",
            Status::OnlyBefore => "−",
            Status::OnlyAfter => "+",
        };
        let _ = writeln!(
            out,
            "{mark} {:>7.1} s  $ {}   [{} | {}]",
            r.at,
            r.command,
            took(&r.before),
            took(&r.after)
        );
        if r.status != Status::Same {
            let _ = writeln!(
                out,
                "              jump: {}#t={:.2}",
                shown(&c.page),
                r.diverges_at.unwrap_or(r.at)
            );
        }
    }
    let _ = writeln!(
        out,
        "\n{} command(s), {} difference(s), {:.1} s aligned",
        c.comparison.rows.len(),
        c.comparison.differences().len(),
        c.comparison.duration
    );
    let _ = writeln!(out, "Page:    {}#diff", shown(&c.page));
    let _ = writeln!(out, "Aligned: {}  {}", shown(&c.before), shown(&c.after));
    if let Some(v) = &c.video {
        let _ = writeln!(out, "Video:   {}", shown(v));
    }
    out
}

/// What `compare` wrote.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Compared {
    #[serde(flatten)]
    pub comparison: Comparison,
    pub dir: PathBuf,
    pub page: PathBuf,
    pub before: PathBuf,
    pub after: PathBuf,
    pub video: Option<PathBuf>,
}

/// A recording given on the command line: a `.cast` file, or a directory
/// holding one (a Tape run's directory).
pub fn find_cast(path: &Path) -> Result<PathBuf> {
    if path.is_file() {
        return Ok(path.to_path_buf());
    }
    if path.is_dir() {
        let mut casts: Vec<PathBuf> = std::fs::read_dir(path)?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "cast"))
            .collect();
        casts.sort();
        if let Some(c) = casts.into_iter().next() {
            return Ok(c);
        }
        bail!("no .cast recording in {}", path.display());
    }
    bail!("{} does not exist", path.display())
}

/// Compares two recordings and writes the aligned casts, the side-by-side
/// page and, with `video`, a side-by-side MP4 to `dir`.
pub async fn compare(
    config: &TerminalConfig,
    before: &Path,
    after: &Path,
    labels: (&str, &str),
    dir: &Path,
    video: bool,
) -> Result<Compared> {
    let read = |p: &Path| -> Result<Cast> {
        let text =
            std::fs::read_to_string(p).with_context(|| format!("cannot read {}", p.display()))?;
        let mut c = Cast::parse(&text)
            .with_context(|| format!("{} is not an asciicast recording", p.display()))?;
        c.settle_size();
        Ok(c)
    };
    let comparison = align::compare(&read(before)?, &read(after)?);
    std::fs::create_dir_all(dir)?;
    let before_path = dir.join("before.cast");
    let after_path = dir.join("after.cast");
    std::fs::write(&before_path, comparison.before.to_v2())?;
    std::fs::write(&after_path, comparison.after.to_v2())?;
    let video = if video {
        Some(side_by_side(config, &comparison, dir).await?)
    } else {
        None
    };
    let page = dir.join("index.html");
    std::fs::write(
        &page,
        html::comparison(&comparison, labels, video.as_deref())?,
    )?;
    std::fs::write(
        dir.join("comparison.json"),
        serde_json::to_string_pretty(&comparison)?,
    )?;
    Ok(Compared {
        comparison,
        dir: dir.to_path_buf(),
        page,
        before: before_path,
        after: after_path,
        video,
    })
}

/// Renders both aligned recordings with agg at one size and puts them next to
/// each other with ffmpeg.
async fn side_by_side(config: &TerminalConfig, c: &Comparison, dir: &Path) -> Result<PathBuf> {
    let cols = c.before.width.max(c.after.width).to_string();
    let rows = c.before.height.max(c.after.height).to_string();
    for side in ["before", "after"] {
        let mut cmd = tokio::process::Command::new(&config.agg[0]);
        cmd.args(&config.agg[1..])
            .args(["--quiet", "--cols", &cols, "--rows", &rows])
            // The recordings are aligned in time: never shorten pauses.
            .args([
                "--idle-time-limit",
                "100000",
                "--last-frame-duration",
                "0",
                "--fps-cap",
                "15",
            ])
            .arg(dir.join(format!("{side}.cast")))
            .arg(dir.join(format!("{side}.gif")));
        run_tool(cmd, "agg").await?;
    }
    let out = dir.join("side-by-side.mp4");
    let mut cmd = tokio::process::Command::new(&config.ffmpeg[0]);
    cmd.args(&config.ffmpeg[1..])
        .args(["-y", "-loglevel", "error", "-i"])
        .arg(dir.join("before.gif"))
        .arg("-i")
        .arg(dir.join("after.gif"))
        .args([
            "-filter_complex",
            "[0:v]pad=iw+16:ih:0:0:color=white[l];[l][1:v]hstack=inputs=2,scale=trunc(iw/2)*2:trunc(ih/2)*2",
            "-pix_fmt",
            "yuv420p",
            "-movflags",
            "+faststart",
        ])
        .arg(&out);
    run_tool(cmd, "ffmpeg").await?;
    Ok(out)
}

async fn run_tool(mut cmd: tokio::process::Command, name: &str) -> Result<()> {
    let out = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .with_context(|| format!("cannot start {name} (is it on PATH?)"))?;
    if !out.status.success() {
        bail!(
            "{name} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

/// A Tape run as text, like a Scenario's block in `hunt run`.
pub fn report(run: &TapeRun, shown: impl Fn(&Path) -> String) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    let mark = |ok: bool| if ok { "✓" } else { "✗" };
    let _ = writeln!(
        out,
        "{} {}  ({:.1} s)",
        mark(run.passed),
        shown(&run.tape),
        run.duration_ms / 1000.0
    );
    for c in run.commands.iter().filter(|c| !c.hidden) {
        let checks: Vec<_> = run
            .expectations
            .iter()
            .filter(|e| e.command == c.index)
            .collect();
        let ok = checks.iter().all(|e| e.passed);
        let exit = c
            .exit
            .map(|e| format!("exit {e}"))
            .unwrap_or_else(|| "no exit".into());
        let took = c
            .duration
            .map(|d| format!("{d:.1} s"))
            .unwrap_or_else(|| "—".into());
        let _ = writeln!(out, "    {} $ {}  ({exit}, {took})", mark(ok), c.command);
        for e in checks {
            let _ = writeln!(out, "        {} {}", mark(e.passed), e.expectation);
            if let Some(m) = &e.message {
                for line in m.lines() {
                    let _ = writeln!(out, "          │ {line}");
                }
            }
            if let (false, Some(t)) = (e.passed, e.time) {
                let _ = writeln!(out, "          jump: {}#t={t:.2}", shown(&run.page));
            }
        }
    }
    if let Some(e) = &run.error {
        for line in e.lines() {
            let _ = writeln!(out, "    ! {line}");
        }
    }
    if let Some(c) = &run.cast {
        let _ = writeln!(out, "    Recording: {}  (asciinema play)", shown(c));
    }
    for o in &run.outputs {
        let _ = writeln!(out, "    Output:    {}", shown(o));
    }
    let _ = writeln!(out, "    Player:    {}", shown(&run.page));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_directories() {
        assert_eq!(slug("CLI: Download!"), "cli-download");
        assert_eq!(slug("…"), "tape");
        let dir = tape_dir(
            Path::new("/r/tapes"),
            Path::new("/p/tapes"),
            Path::new("/p/tapes/cli/download.tape"),
        );
        assert_eq!(dir, Path::new("/r/tapes/cli__download"));
        assert_eq!(
            compare_dir(Path::new("/a"), "1e6f/download", "x.cast"),
            Path::new("/a/compare/1e6f-download-vs-x")
        );
    }

    #[test]
    fn recordings_by_run_and_tape() {
        let root = std::env::temp_dir().join(format!("hunt-terminal-find-{}", std::process::id()));
        let dir = root.join("abc/tapes/cli__download");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("download.cast"), "{}").unwrap();
        let found = find_recording(Some(&root), "abc/cli/download").unwrap();
        assert_eq!(found, dir.join("download.cast"));
        assert_eq!(
            find_recording(None, dir.to_str().unwrap()).unwrap(),
            dir.join("download.cast")
        );
        assert!(find_recording(Some(&root), "abc/missing").is_err());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
