//! `hunt.toml`: where a product's Features and Step definitions live and which
//! JavaScript runtime runs its Step Host.
//!
//! ```toml
//! features = "features"            # directory or file, relative to hunt.toml
//! steps = ["steps/**/*.ts"]        # Step definition globs
//! runtime = ["node"]               # or ["bun"], ["deno", "run", "-A"]
//! # host = "node_modules/@slopkit/hunt/dist/host.js"   # default
//! # step_timeout_secs = 30
//! # workers = 1                     # Step Hosts running Scenarios in parallel
//! # artifacts = ".hunt/runs"
//!
//! [snapshots]                      # optional
//! media = ".hunt/media"            # local cache of the hosted service's media
//! tolerance_percent = 0.0          # differing pixels a screenshot may have
//!
//! [server]                         # optional: the hosted service (docs/hosted.md)
//! url = "https://hunt.example.com"
//! project = "shop"
//! # token_env = "HUNT_TOKEN"       # where the project token is read from
//!
//! [data_sources.app]               # optional: read-only Postgres, MySQL or MariaDB for Steps (ctx.db)
//! url_env = "APP_DATABASE_URL"     # or `url = "postgres://readonly@host/db"`
//! # statement_timeout_secs = 10    # max_rows = 1000    tls_ca_file = "ca.pem"
//!
//! [mapping]                        # optional, for `hunt run --map`
//! # listen = "127.0.0.1:0"         # where Hunt listens for Stalker's Sensors
//! # rat_url = "http://127.0.0.1:7410"  # or a rat that they send to. Default: $STALKER_ENDPOINT
//! # write_key_env = "RAT_WRITE_KEY"  # if rat needs a write key
//! # keys = ["hunt.run", "hunt.scenario", "hunt.step"]   # the Sensors' STALKER_COVERAGE_KEYS
//! # workers = 1                    # more only when every Scenario has processes of its own
//!
//! [select]                         # optional, for `hunt select`
//! ignore = ["tests/**"]            # changed files that no Scenario can see
//! full_on = ["Dockerfile"]         # changed files that play everything
//! service_prefix = { api = "services/api/" }   # where a service's coverage paths start
//!
//! [browser]                        # optional
//! adapter = "agent-browser"        # or "playwright", with engine = "chromium", "firefox" or "webkit"
//! args = ["--headed"]              # Browser Host and launch flags
//! # video = true                   # Scenario Videos, kept on the hosted service only
//!
//! [terminal]                       # optional: Tapes (docs/terminal.md)
//! tapes = "tapes"                  # directory of *.tape files
//! outputs = ["mp4"]                # videos VHS renders when a Tape has no Output
//! # workdir = "."                  # where the shell starts (default: the Tape's directory)
//! # wait_secs = 15                 # timeout of the Wait inserted before expectations
//! ```

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::browser::BrowserConfig;

pub const FILE_NAME: &str = "hunt.toml";

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default = "default_features")]
    pub features: PathBuf,
    #[serde(default = "default_steps")]
    pub steps: Vec<String>,
    #[serde(default = "default_runtime")]
    pub runtime: Vec<String>,
    #[serde(default = "default_host")]
    pub host: PathBuf,
    #[serde(default = "default_step_timeout")]
    pub step_timeout_secs: u64,
    /// Step Hosts that run Scenarios in parallel (`hunt run --workers`).
    #[serde(default = "default_workers")]
    pub workers: usize,
    /// Where screenshots and other run artifacts go.
    #[serde(default = "default_artifacts")]
    pub artifacts: PathBuf,
    #[serde(default)]
    pub select: SelectSettings,
    #[serde(default)]
    pub browser: BrowserConfig,
    #[serde(default)]
    pub snapshots: SnapshotSettings,
    /// The hosted service that stores media and recorded runs.
    #[serde(default)]
    pub server: Option<ServerSettings>,
    /// Read-only databases Steps can query, by name.
    #[serde(default)]
    pub data_sources: std::collections::BTreeMap<String, crate::datasource::DataSourceConfig>,
    /// Mapping Runs (`hunt run --map`): where Function Coverage is read from.
    #[serde(default)]
    pub mapping: crate::mapping::MappingConfig,
    /// Tapes: command-line programs driven by VHS (`hunt tape`).
    #[serde(default)]
    pub terminal: hunt_terminal::TerminalConfig,
    /// Directory holding `hunt.toml`; everything else is relative to it.
    #[serde(skip)]
    pub root: PathBuf,
}

/// `[select]`: what `hunt select` cannot know by itself.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SelectSettings {
    /// Changed files that no Scenario can see (globs from the top of the repository).
    #[serde(default)]
    pub ignore: Vec<String>,
    /// Changed files that play everything.
    #[serde(default)]
    pub full_on: Vec<String>,
    /// Service -> what to put in front of its coverage paths.
    #[serde(default)]
    pub service_prefix: std::collections::BTreeMap<String, String>,
}

/// `[server]`: where `hunt run` fetches missing Baseline images from and
/// `hunt upload` sends runs. The token is never in the file.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerSettings {
    pub url: String,
    pub project: String,
    /// Name of the environment variable holding the project token.
    #[serde(default = "default_token_env")]
    pub token_env: String,
}

fn default_token_env() -> String {
    "HUNT_TOKEN".into()
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotSettings {
    /// Where screenshot images are stored, by hash: a local directory, ignored by git.
    #[serde(default = "default_media")]
    pub media: PathBuf,
    /// Percent of pixels a screenshot may differ from its Baseline and still
    /// match (after the Browser Adapter's color threshold).
    #[serde(default)]
    pub tolerance_percent: f64,
}

impl Default for SnapshotSettings {
    fn default() -> Self {
        Self {
            media: default_media(),
            tolerance_percent: 0.0,
        }
    }
}

fn default_media() -> PathBuf {
    ".hunt/media".into()
}

fn default_features() -> PathBuf {
    "features".into()
}
fn default_steps() -> Vec<String> {
    vec!["steps/**/*.ts".into(), "steps/**/*.js".into()]
}
fn default_runtime() -> Vec<String> {
    vec!["node".into()]
}
fn default_host() -> PathBuf {
    "node_modules/@slopkit/hunt/dist/host.js".into()
}
fn default_artifacts() -> PathBuf {
    ".hunt/runs".into()
}
fn default_workers() -> usize {
    1
}
fn default_step_timeout() -> u64 {
    30
}

impl Config {
    /// Reads `hunt.toml` from `dir` or the nearest parent.
    pub fn find(dir: &Path) -> Result<Self> {
        let dir = dir
            .canonicalize()
            .with_context(|| format!("no such directory {}", dir.display()))?;
        for candidate in dir.ancestors() {
            let path = candidate.join(FILE_NAME);
            if path.is_file() {
                return Self::read(&path);
            }
        }
        bail!("no {FILE_NAME} in {} or its parents; run `hunt init` to create one", dir.display())
    }

    pub fn read(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("cannot read {}", path.display()))?;
        let mut config: Config =
            toml::from_str(&text).with_context(|| format!("invalid {}", path.display()))?;
        config.root = path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        Ok(config)
    }

    pub fn tapes_path(&self) -> PathBuf {
        self.root.join(&self.terminal.tapes)
    }

    pub fn features_path(&self) -> PathBuf {
        self.root.join(&self.features)
    }

    /// Step definition files matched by `steps`, sorted and de-duplicated.
    pub fn step_files(&self) -> Result<Vec<PathBuf>> {
        let mut files = Vec::new();
        for pattern in &self.steps {
            let full = self.root.join(pattern);
            let full = full.to_str().context("step glob is not UTF-8")?;
            for entry in glob::glob(full).with_context(|| format!("bad glob {pattern}"))? {
                let path = entry?;
                if !path.components().any(|c| c.as_os_str() == "node_modules") {
                    files.push(path);
                }
            }
        }
        files.sort();
        files.dedup();
        Ok(files)
    }

    /// The full command that starts the Step Host.
    pub fn host_command(&self) -> Result<Vec<String>> {
        let host = self.root.join(&self.host);
        if !host.is_file() {
            bail!(
                "Step Host entry {} not found; install @slopkit/hunt or set `host` in {FILE_NAME}",
                host.display()
            );
        }
        let mut cmd = self.runtime.clone();
        cmd.push(host.display().to_string());
        Ok(cmd)
    }
}
