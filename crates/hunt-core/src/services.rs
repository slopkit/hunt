//! The core services a Step Host can call during a run.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::browser::{Browser, slug_str};
use crate::datasource::DataSources;
use crate::host::CoreServices;
use crate::protocol::RpcError;
use crate::runner::LogLine;
use crate::snapshots::{IMAGE_PREFIX, InlineSite, Outcome, ScreenRecord, Snapshots, sha256_hex};
use crate::suite::ScenarioRun;
use crate::trace::StepTrace;

pub struct HuntServices {
    pub browser: Browser,
    pub snapshots: Snapshots,
    pub data: DataSources,
    /// Tapes a Step can play (`ctx.terminal.tape`): settings, hunt.toml's
    /// directory, and the run's artifacts directory.
    terminal: Option<(hunt_terminal::TerminalConfig, std::path::PathBuf, std::path::PathBuf)>,
    /// `ctx.log` lines by Scenario, printed with the Scenario's result so
    /// parallel Scenarios do not interleave.
    logs: Mutex<HashMap<String, Vec<LogLine>>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MatchParams {
    scenario_id: String,
    name: Option<String>,
    value: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TapeParams {
    scenario_id: String,
    path: String,
}

#[derive(Deserialize)]
struct InlineParams {
    file: String,
    line: usize,
    column: usize,
    value: String,
    expected: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScreenParams {
    scenario_id: String,
    name: String,
    state: Option<String>,
    #[serde(default)]
    mask: Vec<String>,
    #[serde(default)]
    full: bool,
    /// `false` keeps the screenshot without making it a Snapshot.
    #[serde(default = "yes")]
    compare: bool,
}

fn yes() -> bool {
    true
}

fn failure(message: String) -> RpcError {
    RpcError {
        code: RpcError::INTERNAL,
        message,
        data: None,
    }
}

fn params<T: for<'de> Deserialize<'de>>(v: Value) -> Result<T, RpcError> {
    serde_json::from_value(v).map_err(|e| RpcError {
        code: RpcError::INVALID_PARAMS,
        message: e.to_string(),
        data: None,
    })
}

/// How long a page that failed may take to be drawn.
const FAILURE_PICTURE: std::time::Duration = std::time::Duration::from_secs(10);

/// Why a changed screenshot whose Baseline image is missing fails its Step.
fn missing_baseline(screen: &str, hash: &str, media: &Path, shot: &Path) -> String {
    format!(
        "Screen \"{screen}\" changed, and its Baseline image {} is not in {}, so Hunt cannot compare them. \
         Set [server] in hunt.toml to fetch Baseline images, copy the image there, \
         or accept this screenshot with hunt run -u: {}",
        &hash[..hash.len().min(12)],
        media.display(),
        shot.display()
    )
}

impl HuntServices {
    pub fn new(browser: Browser, snapshots: Snapshots, data: DataSources) -> Self {
        Self {
            browser,
            snapshots,
            data,
            terminal: None,
            logs: Mutex::default(),
        }
    }

    /// Lets Steps play Tapes, writing recordings under `artifacts`.
    pub fn with_terminal(
        mut self,
        config: hunt_terminal::TerminalConfig,
        root: std::path::PathBuf,
        artifacts: std::path::PathBuf,
    ) -> Self {
        self.terminal = Some((config, root, artifacts));
        self
    }

    /// `terminal.tape`: runs a Tape for a Step and returns its result.
    async fn tape(&self, p: TapeParams) -> Result<Value, RpcError> {
        let Some((config, root, artifacts)) = &self.terminal else {
            return Err(failure("Tapes are not available here".into()));
        };
        let path = root.join(&p.path);
        let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("tape");
        let step = self.snapshots.current_step(&p.scenario_id);
        let dir = artifacts
            .join(crate::browser::slug(&p.scenario_id))
            .join("tapes")
            .join(format!("{step:02}-{}", hunt_terminal::slug(name)));
        let run = hunt_terminal::record::run(config, root, &path, &dir)
            .await
            .map_err(|e| failure(format!("{e:#}")))?;
        serde_json::to_value(&run).map_err(|e| failure(e.to_string()))
    }

    /// The lines a Scenario logged, oldest first.
    pub fn take_logs(&self, scenario_id: &str) -> Vec<LogLine> {
        self.logs.lock().unwrap().remove(scenario_id).unwrap_or_default()
    }

    fn log(&self, params: &Value) -> bool {
        let (Some(id), Some(message)) = (
            params.get("scenarioId").and_then(Value::as_str),
            params.get("message").and_then(Value::as_str),
        ) else {
            return false;
        };
        let step = self.snapshots.current_step(id);
        self.logs.lock().unwrap().entry(id.to_string()).or_default().push(LogLine {
            step,
            message: message.to_string(),
        });
        true
    }

    pub async fn scenario_started(&self, scenario: &ScenarioRun) {
        self.snapshots.scenario_started(scenario);
    }

    pub async fn step_started(
        &self,
        scenario_id: &str,
        index: usize,
        trace_id: &str,
        trace: &StepTrace,
    ) {
        self.snapshots.step_started(scenario_id, index);
        self.browser
            .step_started(scenario_id, index, trace_id, trace)
            .await;
    }

    /// Keeps a picture of what the browser shows when a Step or hook failed,
    /// and says where it is. A picture that cannot be taken hides no failure.
    pub async fn failed(&self, scenario_id: &str) {
        if !self.browser.is_open(scenario_id).await {
            return;
        }
        let path = self.browser.failure_path(scenario_id);
        let picture = self
            .browser
            .capture_screen(scenario_id, &path, &[], false, None);
        if let Ok(Ok(_)) = tokio::time::timeout(FAILURE_PICTURE, picture).await {
            self.log(&json!({ "scenarioId": scenario_id, "message": format!("the page when it failed: {}", path.display()) }));
        }
    }

    pub async fn scenario_ended(&self, scenario_id: &str) {
        self.browser.scenario_ended(scenario_id).await;
        self.snapshots.scenario_ended(scenario_id);
    }

    /// `snapshot.match`: a serialized data Snapshot against the Baseline.
    fn match_text(&self, p: MatchParams) -> Result<Value, RpcError> {
        let slot = self
            .snapshots
            .slot(&p.scenario_id, p.name.as_deref())
            .map_err(failure)?;
        let equal = slot.expected.as_deref() == Some(p.value.as_str());
        let outcome = self.snapshots.settle(&slot, &p.value, equal);
        Ok(json!({ "outcome": outcome, "key": slot.key, "expected": slot.expected }))
    }

    /// `snapshot.inline`: a data Snapshot whose Baseline is in the Step file.
    fn match_inline(&self, p: InlineParams) -> Result<Value, RpcError> {
        let site = InlineSite {
            file: p.file.into(),
            line: p.line,
            column: p.column,
        };
        let key = site.to_string();
        let outcome = self
            .snapshots
            .inline(site, &p.value, p.expected.as_deref())
            .map_err(failure)?;
        Ok(json!({ "outcome": outcome, "key": key, "expected": p.expected }))
    }

    /// `screen.reached`: records the Screen and, when the Scenario has a
    /// browser, its screenshot Snapshot.
    async fn screen(&self, p: ScreenParams) -> Result<Value, RpcError> {
        let step = self.snapshots.current_step(&p.scenario_id);
        let label = match &p.state {
            Some(s) => format!("{} · {s}", p.name),
            None => p.name.clone(),
        };
        let mut record = ScreenRecord {
            scenario_id: p.scenario_id.clone(),
            step,
            screen: p.name.clone(),
            state: p.state.clone(),
            screenshot: None,
            outcome: None,
        };
        if !self.browser.is_open(&p.scenario_id).await {
            self.snapshots.record_screen(record);
            return Ok(json!({ "screen": label, "outcome": null }));
        }
        if !p.compare {
            let slug = slug_str(&format!("screen {label}"));
            let mut path = self
                .browser
                .screen_path(&p.scenario_id, &format!("{slug}.png"));
            let mut n = 1;
            while path.exists() {
                n += 1;
                path = self
                    .browser
                    .screen_path(&p.scenario_id, &format!("{slug}-{n}.png"));
            }
            self.browser
                .capture_screen(&p.scenario_id, &path, &p.mask, p.full, None)
                .await?;
            record.screenshot = Some(path.clone());
            self.snapshots.record_screen(record);
            return Ok(json!({ "screen": label, "outcome": null, "screenshot": path }));
        }

        let slot = self
            .snapshots
            .slot(&p.scenario_id, Some(&format!("screen {label}")))
            .map_err(failure)?;
        let file = format!("{}.png", slug_str(&slot.key));
        let path = self.browser.screen_path(&p.scenario_id, &file);
        let baseline_hash = slot
            .expected
            .as_deref()
            .and_then(|e| e.strip_prefix(IMAGE_PREFIX))
            .map(String::from);
        let baseline_image = baseline_hash
            .as_deref()
            .map(|h| self.snapshots.media_path(h))
            .filter(|p| p.is_file());
        let diff_path = path.with_extension("diff.png");
        let compared = self
            .browser
            .capture_screen(
                &p.scenario_id,
                &path,
                &p.mask,
                p.full,
                baseline_image.as_deref().map(|b| (b, diff_path.as_path())),
            )
            .await?;

        let bytes = std::fs::read(&path)
            .map_err(|e| failure(format!("cannot read screenshot {}: {e}", path.display())))?;
        let hash = sha256_hex(&bytes);
        let actual = format!("{IMAGE_PREFIX}{hash}");
        let tolerance = self.snapshots.tolerance_percent;

        let (outcome, mismatch) = match (&baseline_hash, compared) {
            (Some(h), _) if *h == hash => (self.snapshots.settle(&slot, &actual, true), None),
            // Within tolerance: keep the Baseline image, do not churn the file.
            (Some(_), Some((m, pct, _))) if m || pct <= tolerance => {
                (self.snapshots.settle(&slot, &actual, true), None)
            }
            (Some(_), Some((_, pct, diff))) => (
                self.snapshots.settle(&slot, &actual, false),
                Some((pct, diff)),
            ),
            // The Baseline's image is not here to compare with.
            (Some(_), None) if self.snapshots.update != crate::snapshots::Update::All => {
                (self.snapshots.unverified(), None)
            }
            _ => (self.snapshots.settle(&slot, &actual, false), None),
        };
        if matches!(outcome, Outcome::Written | Outcome::Updated) {
            self.snapshots
                .store_media(&hash, &path)
                .map_err(|e| failure(format!("{e:#}")))?;
        }
        record.screenshot = Some(path.clone());
        record.outcome = Some(outcome);
        self.snapshots.record_screen(record);
        if outcome == Outcome::Unverified {
            // Failing here, not in the SDK, so every SDK version fails the Step.
            return Err(failure(missing_baseline(
                &label,
                baseline_hash.as_deref().unwrap_or_default(),
                &self.snapshots.media,
                &path,
            )));
        }
        Ok(json!({
            "screen": label,
            "key": slot.key,
            "outcome": outcome,
            "screenshot": path,
            "mismatchPercent": mismatch.as_ref().map(|m| m.0),
            "diff": mismatch.map(|m| m.1),
        }))
    }
}

impl CoreServices for HuntServices {
    async fn handle(&self, method: &str, params_value: Value) -> Result<Value, RpcError> {
        if method.starts_with("browser.") {
            return self.browser.handle(method, params_value).await;
        }
        match method {
            "db.query" => self.data.handle(params_value).await,
            "log" if self.log(&params_value) => Ok(Value::Null),
            "snapshot.match" => self.match_text(params(params_value)?),
            "snapshot.inline" => self.match_inline(params(params_value)?),
            "screen.reached" => self.screen(params(params_value)?).await,
            "terminal.tape" => self.tape(params(params_value)?).await,
            _ => {
                crate::host::BasicServices
                    .handle(method, params_value)
                    .await
            }
        }
    }
}
