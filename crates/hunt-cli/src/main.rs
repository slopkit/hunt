use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use hunt_core::config::Config;
use hunt_core::browser::AgentBrowser;
use hunt_core::host::{CoreServices, StepHost};
use hunt_core::services::HuntServices;
use hunt_core::snapshots::{Snapshots, Update};
use hunt_core::protocol::StepStatus;
use hunt_core::suite::{self, ScenarioRun};
use hunt_core::tags::TagFilter;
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
        /// Print one JSON result per Scenario instead of text.
        #[arg(long)]
        json: bool,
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
        Command::Run { tags, json, update, ci } => {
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
            let host = start_host(&config, services.clone()).await?;
            let timeout = Duration::from_secs(config.step_timeout_secs);
            let mut outcomes = Vec::new();
            for scenario in &scenarios {
                let outcome = runner::run_scenario(&host, &services, &run_id, scenario, timeout).await?;
                if json {
                    println!("{}", serde_json::to_string(&outcome)?);
                } else {
                    print!("{}", report::scenario(&outcome));
                }
                outcomes.push(outcome);
            }
            host.shutdown().await?;
            let ok = outcomes.iter().all(|o| o.status() == StepStatus::Passed);
            // Obsolete Snapshots are only known after a full, passing run.
            let complete = tags.is_none() && ok;
            let snaps = services.snapshots.finish(update && complete, complete)?;
            let screens = services.snapshots.screens();
            let artifacts = config.root.join(&config.artifacts).join(&run_id);
            if !screens.is_empty() {
                std::fs::create_dir_all(&artifacts)?;
                std::fs::write(artifacts.join("screens.json"), serde_json::to_string_pretty(&screens)?)?;
            }
            if json {
                println!("{}", serde_json::json!({ "snapshots": snaps, "screens": screens }));
            } else {
                println!("\n{}", report::summary(&outcomes));
                if let Some(line) = snaps.line() {
                    println!("{line}");
                }
                if !screens.is_empty() {
                    println!("Screens: {} reached ({})", screens.len(), artifacts.join("screens.json").display());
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
    HuntServices {
        browser: AgentBrowser::new(config.browser.clone(), run_id, &artifacts),
        snapshots: Snapshots::new(
            update,
            config.root.join(&config.snapshots.media),
            config.snapshots.tolerance_percent,
        ),
    }
}

async fn start_host<S: CoreServices>(config: &Config, services: Arc<S>) -> Result<StepHost> {
    let command = config.host_command()?;
    let files = config.step_files()?;
    StepHost::start(&command, &config.root, &files, services)
        .await
        .context("starting the Step Host")
}
