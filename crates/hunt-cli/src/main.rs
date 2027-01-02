use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use std::collections::BTreeMap;
use std::io::Write;

mod page_cmd;
mod select_cmd;
mod sensors;
mod tape_cmd;
use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use hunt_core::config::Config;
use hunt_core::browser::Browser;
use hunt_core::host::{CoreServices, StepHost};
use hunt_core::services::HuntServices;
use hunt_core::snapshots::{ScreenRecord, Snapshots, Update};
use hunt_core::protocol::{StepDefinition, StepStatus};
use hunt_core::scaffold;
use hunt_core::suite::{self, ScenarioRun};
use hunt_core::tags::TagFilter;
use hunt_core::datasource::DataSources;
use hunt_core::explore;
use hunt_core::mapping;
use hunt_core::messages::MessageWriter;
use hunt_core::page_files::{self, Files};
use hunt_core::runner::{RunOptions, ScenarioOutcome};
use hunt_core::{report, runner};
use sensors::Receiver;
use slopkit_analytics::cli::{CliTelemetry, command_path};

/// Hunt: end-to-end tests for deployed products.
#[derive(Parser)]
#[command(name = "hunt", version)]
struct Cli {
    /// Directory to work in; hunt.toml is searched in it and its parents.
    #[arg(long, short = 'C', global = true, default_value = ".")]
    dir: PathBuf,

    /// Override the Step Host runtime command from hunt.toml, e.g. "bun" or "deno run -A".
    #[arg(long, global = true)]
    runtime: Option<String>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
enum Format {
    Text,
    Json,
    Message,
}

#[derive(Subcommand)]
enum Command {
    /// Write a hunt.toml in the project, asking about the project first.
    Init {
        /// Accept every default without asking.
        #[arg(long, short)]
        yes: bool,
        /// Overwrite an existing hunt.toml.
        #[arg(long)]
        force: bool,
    },
    /// Create a Scenario (.feature file) or a Step definition file.
    Create {
        #[command(subcommand)]
        what: CreateCommand,
    },
    /// List Features, Scenarios and Steps.
    List {
        /// Only these Feature files or directories; `FILE:LINE` is one Scenario.
        #[arg(value_name = "FEATURE")]
        features: Vec<String>,
        /// Only Scenarios matching this tag expression, e.g. "@smoke and not @slow".
        #[arg(long, short)]
        tags: Option<String>,
        /// Print JSON instead of text.
        #[arg(long)]
        json: bool,
    },
    /// List the Step definitions the Step Host loads.
    Steps {
        #[arg(long)]
        json: bool,
    },
    /// Check the Data Sources in hunt.toml: connect and verify the role cannot write.
    Db {
        /// Only this Data Source.
        name: Option<String>,
    },
    /// Run Steps once, without a .feature file: an Exploration. Nothing is
    /// recorded in the Baseline. Steps are arguments ("When I sign up as \"Ada\""),
    /// or lines on stdin when there are none (or the argument is `-`). A line
    /// without a keyword is a Step too; tables and doc strings follow their Step.
    Explore {
        /// The Steps, one per argument (an argument may span lines).
        steps: Vec<String>,
        /// Name of the Exploration, shown in the output and used by --save.
        #[arg(long, default_value = "Exploration")]
        name: String,
        /// Write the Steps as a new Scenario in this .feature file (promote the Exploration).
        #[arg(long, value_name = "FILE")]
        save: Option<PathBuf>,
        /// Print the outcome as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Run the hosted service (media storage, Experience Map, Run Overview). See docs/hosted.md.
    Serve(hunt_server::ServeArgs),
    /// Send a run to the hosted service: screenshots, Cucumber Messages, Screens and a Mapping
    /// Run's map.json when there is one. Needs `[server]` in hunt.toml and the token in the
    /// environment (HUNT_TOKEN).
    Upload {
        /// The run id (a directory in the artifacts directory). Default: the newest run.
        run: Option<String>,
        /// Branch the run belongs to (default: CI_COMMIT_REF_NAME, GITHUB_REF_NAME or PILE_BRANCH, else git).
        #[arg(long)]
        branch: Option<String>,
        /// Commit the run belongs to (default: CI_COMMIT_SHA, GITHUB_SHA or PILE_COMMIT, else git).
        #[arg(long)]
        commit: Option<String>,
        /// Name of the Environment the run was against.
        #[arg(long)]
        environment: Option<String>,
        /// Cucumber Messages file (default: messages.ndjson in the run's directory).
        #[arg(long, value_name = "FILE")]
        messages: Option<PathBuf>,
        /// A Mapping Run's map.json (default: map.json in the run's directory, if present).
        #[arg(long, value_name = "FILE")]
        map: Option<PathBuf>,
        /// Print the result as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Write a run as one page, with a picture of each failed Scenario beside it: for a
    /// Thread in Pile, or anywhere else that keeps files. See docs/ci.md.
    Page(page_cmd::Args),
    /// Choose the Scenarios a code change can affect, for `hunt run --scenarios-from`. See docs/ci.md.
    Select(select_cmd::Args),
    /// Show or change anonymous usage telemetry. See the README's Telemetry section.
    Analytics {
        /// Turn telemetry on or off; without it, print the current setting.
        #[arg(value_parser = ["on", "off"])]
        action: Option<String>,
    },
    /// Command-line programs: run Tapes (VHS scripts with expectations), and
    /// compare two recordings side by side. See docs/terminal.md.
    Tape {
        #[command(subcommand)]
        what: tape_cmd::Command,
    },
    /// Run Scenarios.
    Run {
        /// Only these Feature files or directories; `FILE:LINE` is one Scenario.
        #[arg(value_name = "FEATURE")]
        features: Vec<String>,
        /// Only Scenarios matching this tag expression, e.g. "@smoke and not @slow".
        #[arg(long, short)]
        tags: Option<String>,
        /// Only the Scenarios whose ids are listed in this file, one per line (from `hunt select`).
        #[arg(long, value_name = "FILE")]
        scenarios_from: Option<PathBuf>,
        /// Print one JSON result per Scenario instead of text (same as `--format json`).
        #[arg(long, conflicts_with = "format")]
        json: bool,
        /// Output format: text (default), json, or message (Cucumber Messages, NDJSON, on stdout).
        #[arg(long, value_enum)]
        format: Option<Format>,
        /// Also write Cucumber Messages (NDJSON) to this file.
        #[arg(long, value_name = "FILE")]
        messages: Option<PathBuf>,
        /// Step Hosts running Scenarios in parallel (default: `workers` in hunt.toml, else 1).
        /// `@controlled` Scenarios always run alone.
        #[arg(long, short = 'j')]
        workers: Option<usize>,
        /// Accept changed Snapshots and remove obsolete ones.
        #[arg(long, short = 'u', conflicts_with = "ci")]
        update: bool,
        /// Write no Snapshots: a missing one fails (for CI).
        #[arg(long)]
        ci: bool,
        /// A Mapping Run: record which code each Step uses, in the browser and in servers with a Stalker Sensor,
        /// and write `map.json` next to the run's other artifacts.
        #[arg(long, conflicts_with = "workers")]
        map: bool,
    },
}

#[derive(Subcommand)]
enum CreateCommand {
    /// Write a new .tape file under the Tapes directory.
    Tape {
        /// Tape name, or a path under the Tapes directory (cli/download).
        name: String,
        #[arg(long, short)]
        force: bool,
    },
    /// Write a new .feature file with one Scenario.
    Scenario {
        /// Scenario name, or a path under the features directory (auth/login).
        name: String,
        /// Overwrite the file if it exists.
        #[arg(long, short)]
        force: bool,
    },
    /// Write a new Step definition file under the steps directory.
    Step {
        /// Step file name, or a path under the steps directory (auth/login).
        name: String,
        /// Overwrite the file if it exists.
        #[arg(long, short)]
        force: bool,
    },
}

/// Public write key for the hosted SlopKit Analytics collector.
const ANALYTICS_WRITE_KEY: &str = "sk_6740c26539eaf391f80516df050c67942dfa337077a076b1";

/// Every command path telemetry may report. Arguments are never reported.
const KNOWN_PATHS: &[&str] = &[
    "init",
    "create",
    "create scenario",
    "create step",
    "create tape",
    "list",
    "steps",
    "db",
    "explore",
    "serve",
    "upload",
    "page",
    "select",
    "tape",
    "tape run",
    "tape list",
    "tape compare",
    "run",
];

/// Global flags that take a value; they are dropped before the command path
/// is looked up, so `hunt -C dir run` reports `run`.
const VALUE_FLAGS: &[&str] = &["-C", "--dir", "--runtime"];

/// `args` without the global flags and their values.
fn telemetry_args(args: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(args.len());
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        let joined = arg.starts_with("--dir=")
            || arg.starts_with("--runtime=")
            || (arg.starts_with("-C") && arg.len() > 2);
        if VALUE_FLAGS.contains(&arg.as_str()) {
            iter.next();
        } else if !joined {
            out.push(arg.clone());
        }
    }
    out
}

fn main() -> ExitCode {
    // Inside a Tape run, VHS starts its shell through this binary.
    if let Some(error) = hunt_terminal::shim::run_if_shim() {
        eprintln!("{error}");
        return ExitCode::from(127);
    }
    // rustls on ring for every HTTPS client (telemetry, hosted service, Postgres).
    slopkit_analytics::ensure_crypto_provider();
    let cli = Cli::parse();
    let telemetry =
        CliTelemetry::new("hunt", env!("CARGO_PKG_VERSION"), ANALYTICS_WRITE_KEY);
    if let Command::Analytics { action } = &cli.command {
        return exit_code(telemetry.command(action.as_deref()));
    }
    let args = telemetry_args(&std::env::args().skip(1).collect::<Vec<_>>());
    let command = command_path(&args, KNOWN_PATHS);
    exit_code(telemetry.run(&args, &command, || {
        let runtime = match tokio::runtime::Runtime::new() {
            Ok(runtime) => runtime,
            Err(e) => {
                eprintln!("hunt: cannot start the async runtime: {e}");
                return 2;
            }
        };
        match runtime.block_on(run(cli)) {
            Ok(code) => code,
            Err(e) => {
                eprintln!("hunt: {e:#}");
                2
            }
        }
    }))
}

fn exit_code(code: i32) -> ExitCode {
    ExitCode::from(u8::try_from(code).unwrap_or(1))
}

async fn run(cli: Cli) -> Result<i32> {
    if let Command::Init { yes, force } = cli.command {
        init(&cli.dir, yes, force)?;
        return Ok(0);
    }
    if let Command::Serve(args) = cli.command {
        hunt_server::serve(args).await?;
        return Ok(0);
    }
    if let Command::Tape { what } = cli.command {
        // Comparing recordings needs no hunt.toml; the other commands do.
        return tape_cmd::run(&cli.dir, Config::find(&cli.dir), what).await;
    }
    let mut config = Config::find(&cli.dir)?;
    if let Some(runtime) = &cli.runtime {
        config.runtime = runtime.split_whitespace().map(String::from).collect();
    }
    match cli.command {
        Command::Init { .. } => unreachable!("handled above"),
        Command::Analytics { .. } => unreachable!("handled in main"),
        Command::Create { what } => {
            match what {
                CreateCommand::Scenario { name, force } => write_created(scaffold::scenario(&config, &name)?, force)?,
                CreateCommand::Step { name, force } => write_created(scaffold::step(&config, &name)?, force)?,
                CreateCommand::Tape { name, force } => write_created(scaffold::tape(&config, &name)?, force)?,
            }
            Ok(0)
        }
        Command::List { features, tags, json } => {
            let scenarios = selected(&config, tags.as_deref(), &features, &cli.dir)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&scenarios)?);
            } else {
                let mut feature = None;
                for s in &scenarios {
                    if feature.as_deref() != Some(s.feature.as_str()) {
                        println!("Feature: {}", s.feature);
                        feature = Some(s.feature.clone());
                    }
                    let tags = s.tags.iter().map(|t| format!("@{t}")).collect::<Vec<_>>();
                    println!("  Scenario: {}  {}  [{}]", s.name, tags.join(" "), s.id);
                    for step in &s.steps {
                        println!("    {}{}", step.keyword, step.text);
                    }
                }
            }
            Ok(0)
        }
        Command::Steps { json } => {
            let services = Arc::new(services(&config, "steps", Update::None, None, false)?);
            let host = start_host(&config, &[], services).await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&host.info.definitions)?);
            } else {
                println!("Step Host: {}", host.info.runtime);
                for d in &host.info.definitions {
                    let at = d.location.as_deref().unwrap_or("");
                    println!("  {} {}  {}", d.keyword, d.pattern, at);
                }
            }
            host.shutdown().await?;
            Ok(0)
        }
        Command::Serve(_) | Command::Tape { .. } => unreachable!("handled above"),
        Command::Upload { run, branch, commit, environment, messages, map, json } => {
            let client = hunt_remote::Client::from_config(&config)
                .map_err(anyhow::Error::msg)?
                .context("no [server] in hunt.toml")?;
            let run_id = match run {
                Some(r) => r,
                None => hunt_remote::sync::latest_run(&config)?,
            };
            let meta = hunt_remote::sync::RunMeta { branch, commit, environment, messages, map };
            let (receipt, sent, files) = tokio::task::spawn_blocking(move || -> Result<_> {
                let files = hunt_remote::sync::build_upload(&config, &run_id, meta)?;
                let (receipt, sent) = hunt_remote::sync::upload(&client, &files, &config)?;
                Ok((receipt, sent, (client, files)))
            })
            .await??;
            let (client, files) = files;
            let abs = |p: &str| client.absolute(p);
            if json {
                println!("{}", serde_json::json!({
                    "run": receipt.run_id,
                    "runUrl": abs(&receipt.run_url),
                    "overviewSvg": abs(&receipt.overview_svg),
                    "overviewPng": abs(&receipt.overview_png),
                    "map": abs(&receipt.map_url),
                    "mediaSent": sent,
                }));
            } else {
                println!(
                    "Uploaded run {} ({} Screens, {} images sent{}{})",
                    receipt.run_id,
                    files.upload.screens.len(),
                    sent,
                    if files.upload.messages.is_some() { "" } else { ", no Cucumber Messages" },
                    if files.upload.map.is_some() { ", with map.json" } else { "" },
                );
                println!("Run:           {}", abs(&receipt.run_url));
                println!("Run Overview:  {}", abs(&receipt.overview_svg));
                println!("Experience Map: {}", abs(&receipt.map_url));
                println!("Markdown:      ![Run Overview]({})", abs(&receipt.overview_svg));
            }
            Ok(0)
        }
        Command::Db { name } => {
            let sources = DataSources::new(&config.data_sources)?;
            let names = match name {
                Some(n) => vec![n],
                None => sources.names(),
            };
            if names.is_empty() {
                bail!("no [data_sources.<name>] in hunt.toml");
            }
            let mut ok = true;
            for n in names {
                match sources.get(Some(&n)).map_err(|e| anyhow::anyhow!(e.message))?.check().await {
                    Ok(()) => println!("✓ {n}: connected, the role cannot write"),
                    Err(e) => {
                        ok = false;
                        println!("✗ {e:#}");
                    }
                }
            }
            Ok(if ok { 0 } else { 1 })
        }
        Command::Explore { steps, name, save, json } => {
            let input = if steps.is_empty() || steps == ["-"] {
                let mut text = String::new();
                std::io::Read::read_to_string(&mut std::io::stdin(), &mut text)?;
                text
            } else {
                steps.join("\n")
            };
            let lines = explore::normalize(&input)?;
            let scenario = explore::compile(&name, &lines)?;
            if let Some(path) = &save
                && path.exists() {
                    bail!("{} exists; --save writes a new file", path.display());
                }
            let run_id = hunt_core::trace::random_hex(8);
            fetch_baseline(&config).await;
            let services = Arc::new(services(&config, &run_id, Update::Explore, None, false)?);
            let host = start_host(&config, &[], services.clone()).await?;
            let timeout = Duration::from_secs(config.step_timeout_secs);
            let options = RunOptions { capture_values: true };
            let outcome = runner::run_scenario(&host, &services, &run_id, &scenario, timeout, options).await?;
            host.shutdown().await?;
            let ok = outcome.status() == StepStatus::Passed;
            let snaps = services.snapshots.finish(false, false)?;
            let screens = services.snapshots.screens();
            if json {
                println!("{}", serde_json::json!({ "outcome": outcome, "snapshots": snaps, "screens": screens }));
            } else {
                println!("Exploration (nothing is recorded in the Baseline)");
                print!("{}", report::scenario(&outcome));
                if let Some(line) = snaps.line() {
                    println!("{line}");
                }
                for s in &screens {
                    let state = s.state.as_deref().map(|st| format!(" · {st}")).unwrap_or_default();
                    println!("Screen: {}{state}{}", s.screen, s.screenshot.as_ref().map(|p| format!("  {}", p.display())).unwrap_or_default());
                }
            }
            if let Some(path) = &save {
                if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
                    std::fs::create_dir_all(dir)?;
                }
                std::fs::write(path, explore::feature_text(&name, &lines, false))?;
                eprintln!("hunt: saved the Steps as a Scenario in {}", path.display());
            }
            Ok(if ok { 0 } else { 1 })
        }
        Command::Page(args) => {
            page_cmd::run(&config, args)?;
            Ok(0)
        }
        Command::Select(args) => {
            select_cmd::run(config, args).await?;
            Ok(0)
        }
        Command::Run { features, tags, scenarios_from, json, format, messages, workers, update, ci, map } => {
            let format = format.unwrap_or(if json { Format::Json } else { Format::Text });
            let mut scenarios = selected(&config, tags.as_deref(), &features, &cli.dir)?;
            if let Some(file) = &scenarios_from {
                let text = std::fs::read_to_string(file).with_context(|| format!("cannot read {}", file.display()))?;
                let want: std::collections::BTreeSet<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
                scenarios.retain(|s| want.contains(s.id.as_str()));
                eprintln!("hunt: {} Scenario(s) from {}", scenarios.len(), file.display());
            }
            let run_id = hunt_core::trace::random_hex(8);
            let mode = if update {
                Update::All
            } else if ci {
                Update::None
            } else {
                Update::New
            };
            fetch_baseline(&config).await;
            // Videos are kept on the hosted service only: without one there is
            // nowhere to put them, so nothing is recorded.
            let video_client = if config.browser.video { hunt_remote::Client::from_config(&config).ok().flatten() } else { None };
            let video_dir = video_client.as_ref().map(|_| VideoDir::new(&run_id)).transpose()?;
            let services = Arc::new(services(&config, &run_id, mode, video_dir.as_ref().map(|d| d.0.clone()), map)?);
            // With a hosted service configured, keep the run's messages next to
            // its screens so `hunt upload` can send them.
            let messages = match messages {
                None if config.server.is_some() && format != Format::Message => {
                    let dir = config.root.join(&config.artifacts).join(&run_id);
                    std::fs::create_dir_all(&dir)?;
                    Some(dir.join("messages.ndjson"))
                }
                other => other,
            };
            // Function Coverage per request is exact only when measured requests
            // do not overlap, so a Mapping Run has one Worker unless hunt.toml says more.
            let workers = if map { config.mapping.workers } else { workers.unwrap_or(config.workers) };
            if workers == 0 {
                bail!("workers must be at least 1");
            }
            let workers = workers.min(scenarios.len()).max(1);
            // The Sensors send to Hunt, unless somebody named a rat.
            let receiver = match map && !config.mapping.names_rat() {
                true => Some(Receiver::start(&config.mapping.listen).await?),
                false => None,
            };
            let env = receiver.as_ref().map(|r| sensor_env(&config, &r.url)).unwrap_or_default();
            let hosts = start_hosts(&config, &services, &env, workers).await?;
            let timeout = Duration::from_secs(config.step_timeout_secs);

            // Where Cucumber Messages go: stdout (then human output goes to
            // stderr) or a file.
            let to_stdout = format == Format::Message;
            let mut writer = match (&messages, to_stdout) {
                (Some(path), _) => Some(MessageWriter::new(
                    Box::new(std::io::BufWriter::new(std::fs::File::create(path)?)) as Box<dyn Write + Send>,
                    &config.root,
                )),
                (None, true) => Some(MessageWriter::new(
                    Box::new(std::io::stdout()) as Box<dyn Write + Send>,
                    &config.root,
                )),
                (None, false) => None,
            };
            if let Some(w) = &mut writer {
                w.start(&scenarios, &hosts[0].info.definitions, &hosts[0].info.runtime)?;
            }
            let say = |text: &str| {
                if to_stdout {
                    eprint!("{text}");
                } else {
                    print!("{text}");
                }
            };
            if workers > 1 {
                say(&format!("Running {} Scenarios on {workers} workers\n", scenarios.len()));
            }

            // For people, results are in Scenario order, each as one block. As JSON each one comes when it is there.
            let mut finished: BTreeMap<usize, ScenarioOutcome> = BTreeMap::new();
            let mut next = 0;
            let mut write_error = None;
            let total = scenarios.len();
            let order: Vec<String> = scenarios.iter().map(|s| s.id.clone()).collect();
            let (outcomes, hosts) = runner::run_all(
                hosts,
                services.clone(),
                &run_id,
                scenarios,
                timeout,
                RunOptions::default(),
                |index, outcome| {
                    if format == Format::Json {
                        println!("{}", outcome_line(outcome, &services.snapshots.screens()));
                    }
                    finished.insert(index, outcome.clone());
                    while let Some(o) = finished.remove(&next) {
                        next += 1;
                        if format != Format::Json {
                            say(&report::scenario(&o));
                        }
                        if let Some(w) = &mut writer
                            && let Err(e) = w.scenario(&o) {
                                write_error.get_or_insert(e);
                            }
                    }
                },
            )
            .await?;
            debug_assert_eq!(next, total);
            let definitions = hosts.first().map(|h| h.info.definitions.clone()).unwrap_or_default();
            for host in hosts {
                host.shutdown().await?;
            }
            if let Some(client) = video_client {
                let artifacts = config.root.join(&config.artifacts).join(&run_id);
                push_videos(client, artifacts, services.browser.take_videos().await).await;
            }
            drop(video_dir);
            let ok = outcomes.iter().all(|o| o.status() == StepStatus::Passed);
            if let Some(w) = &mut writer {
                w.finish(ok)?;
            }
            if let Some(e) = write_error {
                return Err(e.context("writing Cucumber Messages"));
            }
            // Obsolete Snapshots are only known after a full, passing run.
            let complete = features.is_empty() && tags.is_none() && scenarios_from.is_none() && ok;
            let snaps = services.snapshots.finish(update && complete, complete)?;
            if mode != Update::None && (update || snaps.written + snaps.updated > 0) {
                push_baseline(&config).await;
            }
            let mut screens = services.snapshots.screens();
            let mut map_summary = None;
            screens.sort_by_key(|r| (order.iter().position(|id| *id == r.scenario_id), r.step));
            let artifacts = config.root.join(&config.artifacts).join(&run_id);
            if !screens.is_empty() {
                std::fs::create_dir_all(&artifacts)?;
                std::fs::write(artifacts.join("screens.json"), serde_json::to_string_pretty(&screens)?)?;
            }
            if map {
                let built = mapping_run(&config, &services, &run_id, &outcomes, &screens, &definitions, receiver).await?;
                std::fs::create_dir_all(&artifacts)?;
                let path = artifacts.join("map.json");
                std::fs::write(&path, serde_json::to_string(&built)?)?;
                map_summary = Some(format!("{}\n  {}", built.summary(), path.display()));
            }
            if format == Format::Json {
                println!("{}", serde_json::json!({ "snapshots": snaps, "screens": screens, "map": map_summary }));
            } else {
                say(&format!("\n{}\n", report::summary(&outcomes)));
                if let Some(line) = snaps.line() {
                    say(&format!("{line}\n"));
                }
                if let Some(text) = &map_summary {
                    say(&format!("{text}\n"));
                }
                if !screens.is_empty() {
                    say(&format!(
                        "Screens: {} reached ({})\n",
                        screens.len(),
                        artifacts.join("screens.json").display()
                    ));
                }
            }
            Ok(if ok { 0 } else { 1 })
        }
    }
}

/// Writes `hunt.toml` in `dir`, asking about the project unless `yes`.
fn init(dir: &Path, yes: bool, force: bool) -> Result<()> {
    let dir = dir.canonicalize().with_context(|| format!("no such directory {}", dir.display()))?;
    let path = dir.join(hunt_core::config::FILE_NAME);
    if path.exists() && !force {
        bail!("{} exists; pass --force to overwrite", path.display());
    }

    let defaults = scaffold::InitOptions::default();
    let runtime = ask(
        "Step Host runtime (node, bun, or \"deno run -A\")",
        &defaults.runtime.join(" "),
        yes,
    )?;
    let features = ask("Features directory", &defaults.features, yes)?;
    let steps = ask("Step definition glob", &defaults.steps, yes)?;
    let url = ask("Hosted Service URL (blank for none)", "", yes)?;
    let server = if url.is_empty() {
        None
    } else {
        let project = dir.file_name().and_then(|name| name.to_str()).unwrap_or("hunt");
        let project = ask("Hosted Service project", project, yes)?;
        Some(scaffold::ServerOption { url, project })
    };
    let runtime = runtime.split_whitespace().map(String::from).collect::<Vec<_>>();
    if runtime.is_empty() {
        bail!("the Step Host runtime is empty");
    }
    if features.is_empty() {
        bail!("the Features directory is empty");
    }
    if steps.is_empty() {
        bail!("the Step definition glob is empty");
    }
    let options = scaffold::InitOptions { runtime, features, steps, server };
    std::fs::write(&path, scaffold::hunt_toml(&options))
        .with_context(|| format!("cannot write {}", path.display()))?;
    println!("Created {}", shown(&path));
    Ok(())
}

fn ask(label: &str, default: &str, yes: bool) -> Result<String> {
    if yes {
        return Ok(default.to_string());
    }
    if default.is_empty() {
        print!("{label}: ");
    } else {
        print!("{label} [{default}]: ");
    }
    std::io::stdout().flush()?;
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    let answer = answer.trim();
    Ok(if answer.is_empty() { default.to_string() } else { answer.to_string() })
}

fn write_created(created: scaffold::Created, force: bool) -> Result<()> {
    if created.path.exists() && !force {
        bail!("{} exists; pass --force to overwrite", created.path.display());
    }
    if let Some(dir) = created.path.parent() {
        std::fs::create_dir_all(dir)
            .with_context(|| format!("cannot create {}", dir.display()))?;
    }
    std::fs::write(&created.path, created.contents)
        .with_context(|| format!("cannot write {}", created.path.display()))?;
    println!("Created {}", shown(&created.path));
    Ok(())
}

/// The path relative to the current directory when it is below it.
fn shown(path: &Path) -> String {
    std::env::current_dir()
        .ok()
        .and_then(|cwd| path.strip_prefix(cwd).ok().map(Path::to_path_buf))
        .unwrap_or_else(|| path.to_path_buf())
        .display()
        .to_string()
}

/// Downloads Baseline images this machine lacks from the hosted service, so
/// changed screenshots can be compared. Never fails the run itself.
async fn fetch_baseline(config: &Config) {
    let client = match hunt_remote::Client::from_config(config) {
        Ok(Some(c)) => c,
        Ok(None) => return,
        Err(warning) => return eprintln!("hunt: {warning}"),
    };
    let config = config.clone();
    let result = tokio::task::spawn_blocking(move || hunt_remote::sync::fetch_missing(&config, &client)).await;
    match result {
        Ok(Ok(r)) => {
            if r.fetched > 0 {
                eprintln!("hunt: fetched {} Baseline image(s) from the hosted service", r.fetched);
            }
            if !r.missing.is_empty() {
                eprintln!("hunt: {} Baseline image(s) are not on the hosted service; a Screen that changed fails without its image", r.missing.len());
            }
        }
        Ok(Err(e)) => eprintln!("hunt: cannot fetch Baseline images: {e:#}"),
        Err(e) => eprintln!("hunt: cannot fetch Baseline images: {e}"),
    }
}

/// Sends new Baseline images to the hosted service. Never fails the run.
async fn push_baseline(config: &Config) {
    let Ok(Some(client)) = hunt_remote::Client::from_config(config) else { return };
    let config = config.clone();
    match tokio::task::spawn_blocking(move || hunt_remote::sync::push_baseline_media(&config, &client)).await {
        Ok(Ok(0)) => {}
        Ok(Ok(n)) => eprintln!("hunt: sent {n} new Baseline image(s) to the hosted service"),
        Ok(Err(e)) => eprintln!("hunt: cannot send Baseline images: {e:#}"),
        Err(e) => eprintln!("hunt: cannot send Baseline images: {e}"),
    }
}

/// A private temporary directory for Scenario Videos, deleted when the run is over
/// however it ends.
struct VideoDir(PathBuf);

impl VideoDir {
    fn new(run_id: &str) -> Result<Self> {
        use std::os::unix::fs::DirBuilderExt;
        let dir = std::env::temp_dir().join(format!("hunt-videos-{run_id}"));
        std::fs::DirBuilder::new().mode(0o700).create(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
        Ok(Self(dir))
    }
}

impl Drop for VideoDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Sends the run's Scenario Videos to the hosted service. Never fails the run.
async fn push_videos(client: hunt_remote::Client, artifacts: PathBuf, videos: Vec<hunt_core::browser::Video>) {
    if videos.is_empty() {
        return;
    }
    let videos: Vec<_> = videos.into_iter().map(|v| (v.scenario_id, v.path)).collect();
    match tokio::task::spawn_blocking(move || hunt_remote::sync::push_videos(&client, &artifacts, &videos)).await {
        Ok(Ok(n)) => eprintln!("hunt: sent {n} Scenario Video(s) to the hosted service"),
        Ok(Err(e)) => eprintln!("hunt: cannot send Scenario Videos: {e:#}"),
        Err(e) => eprintln!("hunt: cannot send Scenario Videos: {e}"),
    }
}

fn selected(
    config: &Config,
    tags: Option<&str>,
    features: &[String],
    dir: &Path,
) -> Result<Vec<ScenarioRun>> {
    let filter = tags.map(TagFilter::parse).transpose()?;
    let mut all = Vec::new();
    for path in suite::discover(&config.features_path())? {
        all.extend(suite::load(&path)?.scenarios);
    }
    // Tags come last: a Feature without a Scenario for them is no mistake.
    let mut out = suite::pick(all, features, dir)?;
    out.retain(|s| filter.as_ref().is_none_or(|f| f.matches(&s.tags)));
    Ok(out)
}

fn services(config: &Config, run_id: &str, update: Update, video_dir: Option<PathBuf>, map: bool) -> Result<HuntServices> {
    let artifacts = config.root.join(&config.artifacts).join(run_id);
    let mut browser = Browser::new(config.browser.clone(), &config.root, run_id, &artifacts);
    if map {
        browser = browser.with_page_code();
    }
    Ok(HuntServices::new(
        match video_dir {
            Some(dir) => browser.with_video(dir),
            None => browser,
        },
        Snapshots::new(
            update,
            config.root.join(&config.snapshots.media),
            config.snapshots.tolerance_percent,
        ),
        DataSources::new(&config.data_sources)?,
    )
    .with_terminal(config.terminal.clone(), config.root.clone(), artifacts))
}

/// One line of `hunt run --json`: how a Scenario ended, and the Screens it reached.
fn outcome_line(outcome: &ScenarioOutcome, screens: &[ScreenRecord]) -> String {
    let mut line = serde_json::to_value(outcome).unwrap_or_default();
    let mut mine: Vec<&ScreenRecord> = screens.iter().filter(|s| s.scenario_id == outcome.scenario.id).collect();
    mine.sort_by_key(|s| s.step);
    line["screens"] = serde_json::json!(mine);
    line.to_string()
}

/// What a product that the Steps start needs for its Sensor.
fn sensor_env(config: &Config, url: &str) -> Vec<(String, String)> {
    [("STALKER_ENDPOINT", url.to_string()), ("STALKER_COVERAGE", "1".into()), ("STALKER_COVERAGE_BACKGROUND", "1".into()), ("STALKER_COVERAGE_KEYS", config.mapping.keys.join(","))]
        .map(|(k, v)| (k.to_string(), v))
        .to_vec()
}

/// Brings together what the Sensors sent and what the browsers ran.
async fn mapping_run(config: &Config, services: &HuntServices, run_id: &str, outcomes: &[ScenarioOutcome], screens: &[ScreenRecord], definitions: &[StepDefinition], receiver: Option<Receiver>) -> Result<mapping::Map> {
    let mut startup = mapping::Coverage::default();
    let mut coverage = match receiver {
        Some(receiver) => {
            let (found, before) = receiver.finish(Duration::from_millis(config.mapping.settle_ms)).await;
            startup = before;
            found
        }
        None => {
            let key = match &config.mapping.write_key_env {
                Some(var) => Some(std::env::var(var).with_context(|| format!("{var} (write_key_env) is not set"))?),
                None => None,
            };
            let rat = mapping::RatClient::new(&config.mapping.rat_url(), key.as_deref())?;
            mapping::collect(&rat, &config.mapping, run_id, outcomes).await?
        }
    };
    let files = Files::of(&config.root).context("a Mapping Run needs the product's git checkout")?;
    let (steps, step_outline) = mapping::definitions(outcomes, definitions);
    for (step, found) in &steps {
        coverage.entry(step.clone()).or_default().merge(found);
    }
    for found in coverage.values_mut().chain([&mut startup]) {
        found.relative_to(files.root());
    }
    let (recordings, library) = services.browser.take_page_code().await;
    let mut whole = std::collections::HashMap::new();
    let mut incomplete = BTreeMap::new();
    for (id, recording) in recordings {
        match recording {
            Ok(r) => drop(whole.insert(id, r)),
            Err(why) => drop(incomplete.insert(id, why)),
        }
    }
    let pages = page_files::resolve(&library, &whole, &files);
    for (step, found) in &pages.steps {
        coverage.entry(step.clone()).or_default().merge(found);
    }
    let mut map = mapping::build(run_id, outcomes, screens, &coverage);
    map.workers = config.mapping.workers;
    map.commit = files.commit();
    map.startup = startup;
    map.outline(page_files::BROWSER, pages.outline, files.root());
    map.outline(mapping::STEPS, step_outline, files.root());
    for s in &mut map.scenarios {
        s.incomplete = incomplete.remove(&s.id);
        if let Some(why) = &s.incomplete {
            eprintln!("hunt: what {} ran in the browser is not in the map: {why}", s.id);
        }
    }
    if !pages.unknown.is_empty() {
        let some = pages.unknown.iter().take(5).map(|p| p.chars().take(80).collect()).collect::<Vec<String>>().join(", ");
        eprintln!("hunt: {} script(s) or stylesheet(s) are no file of the repository, and have no source map that leads to one: {some}", pages.unknown.len());
    }
    Ok(map)
}

/// Starts `n` Step Hosts at once; each is its own process with its own state.
async fn start_hosts(config: &Config, services: &Arc<HuntServices>, env: &[(String, String)], n: usize) -> Result<Vec<StepHost>> {
    let mut starting = tokio::task::JoinSet::new();
    for i in 0..n {
        let (config, services, env) = (config.clone(), services.clone(), env.to_vec());
        starting.spawn(async move { (i, start_host(&config, &env, services).await) });
    }
    let mut hosts = Vec::with_capacity(n);
    while let Some(joined) = starting.join_next().await {
        let (i, host) = joined?;
        hosts.push((i, host?));
    }
    hosts.sort_by_key(|(i, _)| *i);
    Ok(hosts.into_iter().map(|(_, h)| h).collect())
}

async fn start_host<S: CoreServices>(config: &Config, env: &[(String, String)], services: Arc<S>) -> Result<StepHost> {
    let command = config.host_command()?;
    let files = config.step_files()?;
    StepHost::start(&command, &config.root, &files, env, services)
        .await
        .context("starting the Step Host")
}

#[cfg(test)]
mod telemetry_tests {
    use super::*;

    fn args(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| w.to_string()).collect()
    }

    #[test]
    fn command_path_names_the_subcommand_never_its_arguments() {
        let path = |words: &[&str]| command_path(&telemetry_args(&args(words)), KNOWN_PATHS);
        assert_eq!(path(&["run", "--tags", "@smoke"]), "run");
        assert_eq!(path(&["-C", "/secret/project", "run", "-j", "4"]), "run");
        assert_eq!(path(&["--dir=/secret", "--runtime", "bun", "list", "--json"]), "list");
        assert_eq!(path(&["-C/secret", "create", "scenario", "auth/login"]), "create scenario");
        assert_eq!(path(&["explore", "When I sign up as \"Ada\""]), "explore");
        assert_eq!(path(&["not-a-command"]), "");
    }

    #[test]
    fn every_subcommand_is_a_known_path() {
        use clap::CommandFactory;
        for sub in Cli::command().get_subcommands() {
            let name = sub.get_name();
            if name == "analytics" || name == "help" {
                continue;
            }
            assert!(KNOWN_PATHS.contains(&name), "{name} missing from KNOWN_PATHS");
            for nested in sub.get_subcommands().filter(|s| s.get_name() != "help") {
                let path = format!("{name} {}", nested.get_name());
                assert!(KNOWN_PATHS.contains(&path.as_str()), "{path} missing from KNOWN_PATHS");
            }
        }
    }
}
