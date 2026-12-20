//! `hunt tape`: Tapes and their Recordings, on top of `hunt-terminal`.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::Result;
use clap::Subcommand;
use hunt_core::config::Config;

use crate::shown;

#[derive(Subcommand)]
pub enum Command {
    /// Run Tapes: VHS types each into a recorded shell, then Hunt checks its
    /// expectations. Writes the recording (.cast), VHS's videos and a player page.
    Run {
        /// Tape files or directories (default: `tapes` from [terminal] in hunt.toml).
        tapes: Vec<PathBuf>,
        /// Print one JSON result per Tape.
        #[arg(long)]
        json: bool,
    },
    /// List the commands and expectations in Tapes, without running them.
    List {
        tapes: Vec<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Compare two recordings: pair their commands, line them up in time, and
    /// write a side-by-side page that jumps between differences.
    Compare {
        /// A .cast file, a Tape run's directory, or RUN/TAPE (a run id and a
        /// Tape name in the artifacts directory).
        before: String,
        after: String,
        /// Directory to write to (default: <artifacts>/compare/<before>-vs-<after>).
        #[arg(long, short)]
        out: Option<PathBuf>,
        /// Also render a side-by-side MP4 (needs agg and ffmpeg).
        #[arg(long)]
        video: bool,
        /// Names shown above the two sides.
        #[arg(long, num_args = 2, value_names = ["BEFORE", "AFTER"])]
        labels: Option<Vec<String>>,
        /// Exit 1 when the recordings differ.
        #[arg(long)]
        check: bool,
        #[arg(long)]
        json: bool,
    },
}

/// Runs `command`. `config` is hunt.toml, which only `compare` can do without.
pub async fn run(dir: &Path, config: Result<Config>, command: Command) -> Result<ExitCode> {
    match command {
        Command::Compare {
            before,
            after,
            out,
            video,
            labels,
            check,
            json,
        } => {
            let config = config.ok();
            let artifacts = config.as_ref().map(|c| c.root.join(&c.artifacts));
            let a = hunt_terminal::find_recording(artifacts.as_deref(), &before)?;
            let b = hunt_terminal::find_recording(artifacts.as_deref(), &after)?;
            let settings = config
                .as_ref()
                .map(|c| c.terminal.clone())
                .unwrap_or_default();
            let out = out.unwrap_or_else(|| {
                let base = artifacts.clone().unwrap_or_else(|| dir.join(".hunt/runs"));
                hunt_terminal::compare_dir(&base, &before, &after)
            });
            let labels = labels.unwrap_or_else(|| vec![before.clone(), after.clone()]);
            let compared =
                hunt_terminal::compare(&settings, &a, &b, (&labels[0], &labels[1]), &out, video)
                    .await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&compared)?);
            } else {
                print!("{}", hunt_terminal::compare_report(&compared, shown));
            }
            let differ = !compared.comparison.differences().is_empty();
            Ok(if check && differ {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            })
        }
        Command::List { tapes, json } => {
            let config = config?;
            let mut all = Vec::new();
            for f in files(&config, tapes)? {
                let tape = hunt_terminal::tape::load(&f, config.terminal.wait_secs)?;
                if json {
                    all.push(hunt_terminal::listing_json(&tape));
                } else {
                    print!("{}", hunt_terminal::listing(&tape, shown));
                }
            }
            if json {
                println!("{}", serde_json::to_string_pretty(&all)?);
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Run { tapes, json } => {
            let config = config?;
            let files = files(&config, tapes)?;
            let run_id = hunt_core::trace::random_hex(8);
            let run_dir = config
                .root
                .join(&config.artifacts)
                .join(&run_id)
                .join("tapes");
            let (mut passed, mut failed) = (0, 0);
            for f in &files {
                let dir = hunt_terminal::tape_dir(&run_dir, &config.tapes_path(), f);
                let run =
                    hunt_terminal::record::run(&config.terminal, &config.root, f, &dir).await?;
                if run.passed {
                    passed += 1;
                } else {
                    failed += 1;
                }
                if json {
                    println!("{}", serde_json::to_string(&run)?);
                } else {
                    print!("{}", hunt_terminal::report(&run, shown));
                }
            }
            if !json {
                println!(
                    "\n{} Tape(s): {passed} passed, {failed} failed  (run {run_id})",
                    files.len()
                );
            }
            Ok(if failed == 0 {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            })
        }
    }
}

/// The given Tape files and directories, else `[terminal] tapes`.
fn files(config: &Config, given: Vec<PathBuf>) -> Result<Vec<PathBuf>> {
    let roots = if given.is_empty() {
        vec![config.tapes_path()]
    } else {
        given
    };
    hunt_terminal::tapes(&roots)
}
