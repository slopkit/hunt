//! Running a Tape: VHS types it into a recorded shell, then Hunt checks the
//! recording against the Tape's expectations.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use tokio::process::Command;

use crate::cast::{Cast, Recorded};
use crate::tape::{self, ExpectKind, Tape};
use crate::{TerminalConfig, html, shim};

/// The outcome of one Tape run.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TapeRun {
    pub name: String,
    pub tape: PathBuf,
    pub passed: bool,
    /// Why the run itself failed (VHS error, a command that never finished...).
    pub error: Option<String>,
    pub duration_ms: f64,
    pub commands: Vec<CommandResult>,
    pub expectations: Vec<ExpectationResult>,
    /// The directory holding everything below.
    pub dir: PathBuf,
    /// The recording (asciicast v2), hidden commands squashed out.
    pub cast: Option<PathBuf>,
    /// Videos, screenshots and other VHS outputs.
    pub outputs: Vec<PathBuf>,
    /// A page that plays the recording, with its commands and expectations.
    pub page: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandResult {
    pub index: usize,
    pub command: String,
    pub hidden: bool,
    /// Start in the recording, seconds.
    pub at: Option<f64>,
    pub duration: Option<f64>,
    pub exit: Option<i32>,
    pub output: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExpectationResult {
    pub command: usize,
    pub expectation: String,
    pub at: String,
    pub passed: bool,
    /// What was found instead, when it failed.
    pub message: Option<String>,
    /// Where to look in the recording: the end of the command, seconds.
    pub time: Option<f64>,
}

/// Runs the Tape at `path`, writing the recording and its page to `dir`.
pub async fn run(config: &TerminalConfig, root: &Path, path: &Path, dir: &Path) -> Result<TapeRun> {
    let started = Instant::now();
    let mut tape = tape::load(path, config.wait_secs)?;
    // Paths in reports are relative to hunt.toml.
    let prefix = format!("{}/", root.display());
    let rel = |s: &str| s.strip_prefix(&prefix).unwrap_or(s).to_string();
    for e in &mut tape.expectations {
        e.at = rel(&e.at);
    }
    for c in &mut tape.commands {
        c.at = rel(&c.at);
    }
    let marked = shim::MARKED.contains(&tape.shell.as_str());
    if !tape.expectations.is_empty() && !marked {
        bail!(
            "{}: Hunt cannot check expectations in {}; use `Set Shell` with one of: {}",
            path.display(),
            tape.shell,
            shim::MARKED.join(", ")
        );
    }
    std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let dir = dir.canonicalize()?;
    let slug = crate::slug(&tape.name);

    // Outputs: the Tape's own, or the configured defaults, all in `dir`.
    let mut outputs = tape.outputs.clone();
    if !outputs.iter().any(|o| !o.ends_with(".cast")) {
        outputs.extend(
            config
                .outputs
                .iter()
                .map(|ext| format!("{slug}.{}", ext.trim_start_matches('.'))),
        );
    }
    let mut script = String::new();
    for o in outputs.iter().filter(|o| !o.ends_with(".cast")) {
        let p = dir.join(o);
        let shown = p.to_str().context("output path is not UTF-8")?;
        if shown.contains('"') {
            bail!("VHS cannot write to a path with quotes: {shown}");
        }
        // Quoted: VHS would read an unquoted `/home/...` as a regex.
        script.push_str(&format!(
            "Output \"{shown}{}\"\n",
            if o.ends_with('/') { "/" } else { "" }
        ));
    }
    for line in &tape.lines {
        script.push_str(&line.replace(tape::DIR, &dir.to_string_lossy()));
        script.push('\n');
    }
    let compiled = dir.join("tape.vhs.tape");
    std::fs::write(&compiled, &script)?;

    // The shell VHS starts is Hunt's shim, which records it with asciinema.
    let shim_dir = dir.join(".shim");
    let _ = std::fs::remove_dir_all(&shim_dir);
    std::fs::create_dir_all(&shim_dir)?;
    let exe = std::env::current_exe().context("cannot find the hunt binary")?;
    std::os::unix::fs::symlink(&exe, shim_dir.join(&tape.shell))?;
    let path_var = std::env::var("PATH").unwrap_or_default();
    let real_shell =
        which(&tape.shell, &path_var).with_context(|| format!("{} is not on PATH", tape.shell))?;
    let raw_cast = shim_dir.join("raw.cast");
    let asciinema = resolve(&config.asciinema, &path_var)?;
    let settings = shim::Shim {
        cast: raw_cast.clone(),
        shell: real_shell,
        path: path_var.clone(),
        asciinema,
        config_home: shim_dir.join("asciinema-config"),
        zdotdir: shim_dir.join("zdotdir"),
    };
    settings.prepare()?;

    let workdir = match &config.workdir {
        Some(w) => root.join(w),
        None => path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| root.to_path_buf()),
    };
    let vhs = resolve(&config.vhs, &path_var)?;
    let mut cmd = Command::new(&vhs[0]);
    cmd.args(&vhs[1..])
        .arg(&compiled)
        .current_dir(&workdir)
        .env("PATH", format!("{}:{path_var}", shim_dir.display()))
        .env(shim::ENV, serde_json::to_string(&settings)?)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let child = cmd
        .spawn()
        .with_context(|| format!("cannot start {}", vhs.join(" ")))?;
    let limit = Duration::from_secs(config.timeout_secs);
    let mut error = match tokio::time::timeout(limit, child.wait_with_output()).await {
        Err(_) => Some(format!(
            "VHS did not finish within {}s",
            config.timeout_secs
        )),
        Ok(Err(e)) => Some(format!("VHS failed: {e}")),
        Ok(Ok(out)) if !out.status.success() => {
            let text = String::from_utf8_lossy(&out.stderr).to_string()
                + &String::from_utf8_lossy(&out.stdout);
            let tail: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
            let tail = tail[tail.len().saturating_sub(4)..].join("\n");
            Some(format!("VHS failed ({}): {tail}", out.status))
        }
        Ok(Ok(_)) => None,
    };

    // The recording, with hidden commands squashed out and each command marked.
    let mut commands = Vec::new();
    let mut expectations = Vec::new();
    let mut cast_path = None;
    match std::fs::read_to_string(&raw_cast) {
        Err(e) => {
            error.get_or_insert(format!("no recording: {e} (is asciinema on PATH?)"));
        }
        Ok(text) => {
            let mut cast = Cast::parse(&text)?;
            cast.settle_size();
            let recorded = cast.commands();
            if marked && recorded.len() != tape.commands.len() {
                error.get_or_insert(format!(
                    "the Tape submits {} commands but the recording has {}",
                    tape.commands.len(),
                    recorded.len()
                ));
            }
            let spans = hidden_spans(&tape, &recorded);
            cast.squash(&spans);
            let recorded = cast.commands();
            for (c, r) in tape.commands.iter().zip(&recorded) {
                if !c.hidden {
                    cast.mark(r.start, &format!("$ {}", c.label()));
                }
            }
            commands = command_results(&tape, &recorded);
            expectations = check(&tape, &recorded);
            let file = dir.join(format!("{slug}.cast"));
            std::fs::write(&file, cast.to_v2())?;
            for o in tape.outputs.iter().filter(|o| o.ends_with(".cast")) {
                if dir.join(o) != file {
                    std::fs::copy(&file, dir.join(o))?;
                }
            }
            cast_path = Some(file);
        }
    }

    let passed = error.is_none() && expectations.iter().all(|e| e.passed);
    let outputs = outputs
        .iter()
        .map(|o| dir.join(o.trim_end_matches('/')))
        .filter(|p| p.exists() && Some(p) != cast_path.as_ref())
        .collect();
    let mut run = TapeRun {
        name: tape.name.clone(),
        tape: PathBuf::from(rel(&path.to_string_lossy())),
        passed,
        error,
        duration_ms: started.elapsed().as_secs_f64() * 1000.0,
        commands,
        expectations,
        dir: dir.clone(),
        cast: cast_path,
        outputs,
        page: dir.join("index.html"),
    };
    std::fs::write(&run.page, html::recording(&run)?)?;
    std::fs::write(dir.join("result.json"), serde_json::to_string_pretty(&run)?)?;
    let _ = std::fs::remove_dir_all(&shim_dir);
    run.dir = dir;
    Ok(run)
}

/// Spans of the recording to squash: from the prompt before each hidden
/// command to its end (or the start of the next visible command).
fn hidden_spans(tape: &Tape, recorded: &[Recorded]) -> Vec<(f64, f64)> {
    let mut spans: Vec<(f64, f64)> = Vec::new();
    for (c, r) in tape.commands.iter().zip(recorded) {
        if !c.hidden {
            continue;
        }
        let end = r.end.unwrap_or(r.start);
        // Typing a hidden command starts at its prompt; the very first one
        // also takes the shell's start-up with it.
        let start = if c.index == 0 { 0.0 } else { r.typed_at };
        match spans.last_mut() {
            Some(last) if start <= last.1 + 1e-9 => last.1 = last.1.max(end),
            _ => spans.push((start, end)),
        }
    }
    spans
}

fn command_results(tape: &Tape, recorded: &[Recorded]) -> Vec<CommandResult> {
    tape.commands
        .iter()
        .map(|c| {
            let r = recorded.get(c.index);
            CommandResult {
                index: c.index,
                command: c.label(),
                hidden: c.hidden,
                at: r.map(|r| r.start),
                duration: r.and_then(Recorded::duration),
                exit: r.and_then(|r| r.exit),
                output: r.map(|r| r.output.clone()),
            }
        })
        .collect()
}

fn check(tape: &Tape, recorded: &[Recorded]) -> Vec<ExpectationResult> {
    tape.expectations
        .iter()
        .map(|e| {
            let label = tape.commands[e.command].label();
            let r = recorded.get(e.command);
            let (passed, message) = match (r, &e.kind) {
                (None, _) => (false, Some(format!("`{label}` is not in the recording"))),
                (Some(r), _) if r.end.is_none() => (
                    false,
                    Some(format!("`{label}` had not finished when the Tape ended")),
                ),
                (Some(r), ExpectKind::Exit { code }) => match r.exit {
                    Some(x) if x == *code => (true, None),
                    Some(x) => (false, Some(format!("exited {x}"))),
                    None => (false, Some("no exit status recorded".into())),
                },
                (Some(r), ExpectKind::Output { pattern }) => {
                    if pattern.is_match(&r.output) {
                        (true, None)
                    } else {
                        (false, Some(format!("output was:\n{}", excerpt(&r.output))))
                    }
                }
                (Some(r), ExpectKind::NoOutput { pattern }) => {
                    if pattern.is_match(&r.output) {
                        (false, Some(format!("output was:\n{}", excerpt(&r.output))))
                    } else {
                        (true, None)
                    }
                }
            };
            ExpectationResult {
                command: e.command,
                expectation: e.kind.to_string(),
                at: e.at.clone(),
                passed,
                message,
                time: r.map(|r| r.end.unwrap_or(r.start)),
            }
        })
        .collect()
}

fn excerpt(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() {
        return "(nothing)".into();
    }
    let keep = 12;
    if lines.len() <= keep {
        return lines.join("\n");
    }
    format!("…\n{}", lines[lines.len() - keep..].join("\n"))
}

/// `command` with its program resolved on `path`.
fn resolve(command: &[String], path: &str) -> Result<Vec<String>> {
    let program = command.first().context("empty command")?;
    let found = which(program, path).with_context(|| format!("{program} is not on PATH"))?;
    let mut out = vec![found.to_string_lossy().to_string()];
    out.extend(command[1..].iter().cloned());
    Ok(out)
}

pub(crate) fn which(program: &str, path: &str) -> Option<PathBuf> {
    if program.contains('/') {
        return Some(PathBuf::from(program));
    }
    std::env::split_paths(path)
        .map(|d| d.join(program))
        .find(|p| {
            p.is_file()
                && std::fs::metadata(p).is_ok_and(|m| {
                    std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o111 != 0
                })
        })
}
