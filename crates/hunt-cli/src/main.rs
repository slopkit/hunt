use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use std::collections::BTreeMap;
use std::io::Write;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use hunt_core::config::Config;
use hunt_core::browser::AgentBrowser;
use hunt_core::host::{CoreServices, StepHost};
use hunt_core::services::HuntServices;
use hunt_core::snapshots::{Snapshots, Update};
use hunt_core::protocol::StepStatus;
use hunt_core::suite::{self, ScenarioRun};
use hunt_core::tags::TagFilter;
use hunt_core::messages::MessageWriter;
use hunt_core::runner::{RunOptions, ScenarioOutcome};
use hunt_core::{report, runner};

/// Hunt: end-to-end tests for deployed products.
#[derive(Parser)]
#[command(name = "hunt", version)]
struct Cli {
    /// Directory containing hunt.toml (or a child of it).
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
    /// List Features, Scenarios and Steps.
    List {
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
    /// Run Scenarios.
    Run {
        #[arg(long, short)]
        tags: Option<String>,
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
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli).await {
        Ok(code) => code,
        Err(e) => {
            eprintln!("hunt: {e:#}");
            ExitCode::from(2)
        }
    }
}

async fn run(cli: Cli) -> Result<ExitCode> {
    let mut config = Config::find(&cli.dir)?;
    if let Some(runtime) = &cli.runtime {
        config.runtime = runtime.split_whitespace().map(String::from).collect();
    }
    match cli.command {
        Command::List { tags, json } => {
            let scenarios = selected(&config, tags.as_deref())?;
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
            Ok(ExitCode::SUCCESS)
        }
        Command::Steps { json } => {
            let services = Arc::new(services(&config, "steps", Update::None));
            let host = start_host(&config, services).await?;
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
            Ok(ExitCode::SUCCESS)
        }
        Command::Run { tags, json, format, messages, workers, update, ci } => {
            let format = format.unwrap_or(if json { Format::Json } else { Format::Text });
            let scenarios = selected(&config, tags.as_deref())?;
            let run_id = hunt_core::trace::random_hex(8);
            let mode = if update {
                Update::All
            } else if ci {
                Update::None
            } else {
                Update::New
            };
            let services = Arc::new(services(&config, &run_id, mode));
            let workers = workers.unwrap_or(config.workers);
            if workers == 0 {
                bail!("workers must be at least 1");
            }
            let workers = workers.min(scenarios.len()).max(1);
            let hosts = start_hosts(&config, &services, workers).await?;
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

            // Results are shown in Scenario order, each as one block.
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
                    finished.insert(index, outcome.clone());
                    while let Some(o) = finished.remove(&next) {
                        next += 1;
                        match format {
                            Format::Json => println!("{}", serde_json::to_string(&o).unwrap_or_default()),
                            _ => say(&report::scenario(&o)),
                        }
                        if let Some(w) = &mut writer {
                            if let Err(e) = w.scenario(&o) {
                                write_error.get_or_insert(e);
                            }
                        }
                    }
                },
            )
            .await?;
            debug_assert_eq!(next, total);
            for host in hosts {
                host.shutdown().await?;
            }
            let ok = outcomes.iter().all(|o| o.status() == StepStatus::Passed);
            if let Some(w) = &mut writer {
                w.finish(ok)?;
            }
            if let Some(e) = write_error {
                return Err(e.context("writing Cucumber Messages"));
            }
            // Obsolete Snapshots are only known after a full, passing run.
            let complete = tags.is_none() && ok;
            let snaps = services.snapshots.finish(update && complete, complete)?;
            let mut screens = services.snapshots.screens();
            screens.sort_by_key(|r| (order.iter().position(|id| *id == r.scenario_id), r.step));
            let artifacts = config.root.join(&config.artifacts).join(&run_id);
            if !screens.is_empty() {
                std::fs::create_dir_all(&artifacts)?;
                std::fs::write(artifacts.join("screens.json"), serde_json::to_string_pretty(&screens)?)?;
            }
            if format == Format::Json {
                println!("{}", serde_json::json!({ "snapshots": snaps, "screens": screens }));
            } else {
                say(&format!("\n{}\n", report::summary(&outcomes)));
                if let Some(line) = snaps.line() {
                    say(&format!("{line}\n"));
                }
                if !screens.is_empty() {
                    say(&format!(
                        "Screens: {} reached ({})\n",
                        screens.len(),
                        artifacts.join("screens.json").display()
                    ));
                }
            }
            Ok(if ok { ExitCode::SUCCESS } else { ExitCode::FAILURE })
        }
    }
}

fn selected(config: &Config, tags: Option<&str>) -> Result<Vec<ScenarioRun>> {
    let filter = tags.map(TagFilter::parse).transpose()?;
    let mut out = Vec::new();
    for path in suite::discover(&config.features_path())? {
        let feature = suite::load(&path)?;
        for s in feature.scenarios {
            if filter.as_ref().is_none_or(|f| f.matches(&s.tags)) {
                out.push(s);
            }
        }
    }
    Ok(out)
}

fn services(config: &Config, run_id: &str, update: Update) -> HuntServices {
    let artifacts = config.root.join(&config.artifacts).join(run_id);
    HuntServices::new(
        AgentBrowser::new(config.browser.clone(), run_id, &artifacts),
        Snapshots::new(
            update,
            config.root.join(&config.snapshots.media),
            config.snapshots.tolerance_percent,
        ),
    )
}

/// Starts `n` Step Hosts at once; each is its own process with its own state.
async fn start_hosts(config: &Config, services: &Arc<HuntServices>, n: usize) -> Result<Vec<StepHost>> {
    let mut starting = tokio::task::JoinSet::new();
    for i in 0..n {
        let (config, services) = (config.clone(), services.clone());
        starting.spawn(async move { (i, start_host(&config, services).await) });
    }
    let mut hosts = Vec::with_capacity(n);
    while let Some(joined) = starting.join_next().await {
        let (i, host) = joined?;
        hosts.push((i, host?));
    }
    hosts.sort_by_key(|(i, _)| *i);
    Ok(hosts.into_iter().map(|(_, h)| h).collect())
}

async fn start_host<S: CoreServices>(config: &Config, services: Arc<S>) -> Result<StepHost> {
    let command = config.host_command()?;
    let files = config.step_files()?;
    StepHost::start(&command, &config.root, &files, services)
        .await
        .context("starting the Step Host")
}
