//! Hunt's browser API, served to Steps as `browser.*` core services, and the
//! agent-browser Browser Adapter behind it.
//!
//! Each Scenario run gets its own agent-browser session (an isolated browser
//! with its own cookies and tabs). Before every Step the session's extra HTTP
//! headers are set to that Step's `traceparent` and `baggage`, so every request
//! the page makes is tied to the Step that caused it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};
use tokio::process::Command;
use tokio::sync::Mutex;

use crate::protocol::RpcError;
use crate::trace::StepTrace;

/// `[browser]` in hunt.toml.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BrowserConfig {
    /// Browser Adapter. Only `agent-browser` exists in v1.
    #[serde(default = "default_adapter")]
    pub adapter: String,
    /// Command that runs agent-browser.
    #[serde(default = "default_command")]
    pub command: Vec<String>,
    /// Extra global flags for every call: the Browser Host and launch options,
    /// e.g. `["--cdp", "9222"]`, `["--headed"]`, `["--proxy", "http://..."]`.
    #[serde(default)]
    pub args: Vec<String>,
    /// Record a video of every Scenario that opens a browser. Videos are kept
    /// only on the hosted service, so without one nothing is recorded.
    #[serde(default = "default_video")]
    pub video: bool,
}

impl Default for BrowserConfig {
    fn default() -> Self {
        BrowserConfig {
            adapter: default_adapter(),
            command: default_command(),
            args: Vec::new(),
            video: default_video(),
        }
    }
}

fn default_video() -> bool {
    true
}

fn default_adapter() -> String {
    "agent-browser".into()
}
fn default_command() -> Vec<String> {
    vec!["agent-browser".into()]
}

/// How a Step points at an element. A plain string is a CSS selector.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum Target {
    Css(String),
    Role {
        role: String,
        #[serde(default)]
        name: Option<String>,
    },
    Label {
        label: String,
    },
    Text {
        text: String,
    },
    Placeholder {
        placeholder: String,
    },
    TestId {
        testid: String,
    },
    CssObj {
        css: String,
    },
}

impl Target {
    /// agent-browser arguments that perform `action` (with optional `value`)
    /// on this target.
    fn args(&self, action: &str, value: Option<&str>) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let mut find = |kind: &str, what: &str| {
            out.extend(["find".into(), kind.into(), what.into(), action.into()]);
        };
        match self {
            Target::Css(css) | Target::CssObj { css } => {
                out.extend([action.into(), css.clone()]);
            }
            Target::Role { role, .. } => find("role", role),
            Target::Label { label } => find("label", label),
            Target::Text { text } => find("text", text),
            Target::Placeholder { placeholder } => find("placeholder", placeholder),
            Target::TestId { testid } => find("testid", testid),
        }
        if let Some(v) = value {
            out.push(v.to_string());
        }
        if let Target::Role {
            name: Some(name), ..
        } = self
        {
            out.extend(["--name".into(), name.clone()]);
        }
        out
    }
}

struct Session {
    name: String,
    opened: bool,
    trace: Option<StepTrace>,
    shots: usize,
    /// The file being recorded, once recording has started.
    video: Option<PathBuf>,
}

/// Starting and stopping a recording must not hold a Scenario up for long.
const VIDEO_TIMEOUT: Duration = Duration::from_secs(30);
/// Enough to follow a person's pace, and half the default's encoding work.
const VIDEO_FPS: &str = "15";

/// A finished recording of one Scenario's browser.
#[derive(Debug, Clone)]
pub struct Video {
    pub scenario_id: String,
    pub path: PathBuf,
}

/// The agent-browser Browser Adapter.
pub struct AgentBrowser {
    config: BrowserConfig,
    run_id: String,
    artifacts: PathBuf,
    sessions: Mutex<HashMap<String, Session>>,
    /// Where recordings go until they are uploaded. `None` records nothing.
    video_dir: Option<PathBuf>,
    videos: Mutex<Vec<Video>>,
    /// A machine that cannot record says so once, not once per Scenario.
    video_warned: AtomicBool,
}

impl AgentBrowser {
    pub fn new(config: BrowserConfig, run_id: &str, artifacts: &Path) -> Self {
        AgentBrowser {
            config,
            run_id: run_id.to_string(),
            artifacts: artifacts.to_path_buf(),
            sessions: Mutex::default(),
            video_dir: None,
            videos: Mutex::default(),
            video_warned: AtomicBool::new(false),
        }
    }

    /// Records every Scenario's browser into `dir`. The caller owns the
    /// directory: it uploads the files and deletes them.
    pub fn with_video(mut self, dir: PathBuf) -> Self {
        self.video_dir = Some(dir);
        self
    }

    /// The recordings of the Scenarios that ended so far.
    pub async fn take_videos(&self) -> Vec<Video> {
        std::mem::take(&mut *self.videos.lock().await)
    }

    fn warn_video(&self, message: &str) {
        if !self.video_warned.swap(true, Ordering::Relaxed) {
            eprintln!("hunt: no browser video: {message}");
        }
    }

    /// Runs `record <args>`, giving up after [`VIDEO_TIMEOUT`].
    async fn record(&self, session: &str, args: &[&str]) -> Result<Value, RpcError> {
        let args: Vec<String> = std::iter::once("record")
            .chain(args.iter().copied())
            .map(String::from)
            .collect();
        tokio::time::timeout(VIDEO_TIMEOUT, self.exec(session, &args))
            .await
            .unwrap_or_else(|_| Err(failure("agent-browser record timed out".into())))
    }

    /// Starts recording a session. A failure never fails the Step.
    async fn start_video(&self, session: &str) -> Option<PathBuf> {
        let path = self.video_dir.as_ref()?.join(format!("{session}.mp4"));
        match self
            .record(
                session,
                &["start", &path.display().to_string(), "--fps", VIDEO_FPS],
            )
            .await
        {
            Ok(_) => Some(path),
            Err(e) => {
                self.warn_video(&e.message);
                None
            }
        }
    }

    /// Called by the runner before every Step: remembers the trace and, if the
    /// Scenario already has a browser, points its headers at the new Step.
    pub async fn step_started(&self, scenario_id: &str, trace_id: &str, trace: &StepTrace) {
        let session = {
            let mut sessions = self.sessions.lock().await;
            let s = sessions
                .entry(scenario_id.to_string())
                .or_insert_with(|| Session {
                    name: format!("hunt-{}-{}", self.run_id, &trace_id[..12]),
                    opened: false,
                    trace: None,
                    shots: 0,
                    video: None,
                });
            s.trace = Some(trace.clone());
            s.opened.then(|| s.name.clone())
        };
        if let Some(name) = session {
            if let Err(e) = self.set_headers(&name, trace).await {
                eprintln!(
                    "hunt: cannot set trace headers on browser {name}: {}",
                    e.message
                );
            }
        }
    }

    /// Called by the runner after a Scenario ends.
    pub async fn scenario_ended(&self, scenario_id: &str) {
        let session = self.sessions.lock().await.remove(scenario_id);
        if let Some(Session {
            name,
            opened: true,
            video,
            ..
        }) = session
        {
            if let Some(path) = video {
                match self.record(&name, &["stop"]).await {
                    Ok(_) if path.is_file() => self.videos.lock().await.push(Video {
                        scenario_id: scenario_id.to_string(),
                        path,
                    }),
                    Ok(_) => self.warn_video("agent-browser wrote no file"),
                    Err(e) => self.warn_video(&e.message),
                }
            }
            let _ = self.exec(&name, &["close".into()]).await;
        }
    }

    async fn set_headers(&self, session: &str, trace: &StepTrace) -> Result<Value, RpcError> {
        let headers = json!({ "traceparent": trace.traceparent, "baggage": trace.baggage });
        self.exec(
            session,
            &["set".into(), "headers".into(), headers.to_string()],
        )
        .await
    }

    /// Runs one agent-browser command in `session` and returns its `data`.
    async fn exec(&self, session: &str, args: &[String]) -> Result<Value, RpcError> {
        let (program, base) = self
            .config
            .command
            .split_first()
            .ok_or_else(|| failure("empty browser command".into()))?;
        let output = Command::new(program)
            .args(base)
            .args(&self.config.args)
            .args(["--session", session, "--json"])
            .args(args)
            .stdin(Stdio::null())
            .output()
            .await
            .map_err(|e| failure(format!("cannot run {program}: {e}")))?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        let parsed: Option<Value> = stdout
            .lines()
            .rev()
            .find_map(|l| serde_json::from_str(l.trim()).ok());
        match parsed {
            Some(v) if v.get("success").and_then(Value::as_bool) == Some(true) => {
                Ok(v.get("data").cloned().unwrap_or(Value::Null))
            }
            Some(v) => Err(failure(
                v.get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("agent-browser failed")
                    .to_string(),
            )),
            None => Err(failure(format!(
                "agent-browser {} failed: {}{}",
                args.first().map(String::as_str).unwrap_or(""),
                stdout.trim(),
                String::from_utf8_lossy(&output.stderr).trim()
            ))),
        }
    }

    /// The session for a Scenario, opening the browser (with the current
    /// Step's headers) on first use.
    async fn session(&self, scenario_id: &str) -> Result<String, RpcError> {
        let (name, needs_open, trace) = {
            let sessions = self.sessions.lock().await;
            let s = sessions
                .get(scenario_id)
                .ok_or_else(|| failure(format!("no running Scenario {scenario_id}")))?;
            (s.name.clone(), !s.opened, s.trace.clone())
        };
        if needs_open {
            if let Some(trace) = &trace {
                self.set_headers(&name, trace).await?;
            }
            let video = self.start_video(&name).await;
            if let Some(s) = self.sessions.lock().await.get_mut(scenario_id) {
                s.opened = true;
                s.video = video;
            }
        }
        Ok(name)
    }

    async fn screenshot_path(&self, scenario_id: &str, name: Option<&str>) -> PathBuf {
        let mut sessions = self.sessions.lock().await;
        let n = sessions.get_mut(scenario_id).map(|s| {
            s.shots += 1;
            s.shots
        });
        let slug = slug(scenario_id);
        let file = match name {
            Some(name) => format!("{}.png", slug_str(name)),
            None => format!("{:03}.png", n.unwrap_or(0)),
        };
        self.artifacts.join(slug).join(file)
    }

    /// Whether the Scenario has opened its browser.
    pub async fn is_open(&self, scenario_id: &str) -> bool {
        self.sessions
            .lock()
            .await
            .get(scenario_id)
            .is_some_and(|s| s.opened)
    }

    /// Replaces the text of `mask` selectors with a fixed placeholder on a
    /// grey box (or restores it), so values that change every run (emails,
    /// dates) change neither the pixels nor the layout of the screenshot.
    async fn set_mask(&self, session: &str, mask: &[String], on: bool) -> Result<(), RpcError> {
        if mask.is_empty() {
            return Ok(());
        }
        let selector = serde_json::to_string(&mask.join(", ")).unwrap_or_default();
        let js = if on {
            format!(
                "(() => {{ for (const e of document.querySelectorAll({selector})) {{ \
                 if (e.hasAttribute('data-hunt-mask')) continue; \
                 e.setAttribute('data-hunt-mask', e.textContent); \
                 e.setAttribute('data-hunt-mask-style', e.getAttribute('style') ?? ''); \
                 e.textContent = '••••••'; \
                 e.style.background = '#808080'; e.style.color = '#808080'; }} return true; }})()"
            )
        } else {
            "(() => { for (const e of document.querySelectorAll('[data-hunt-mask]')) { \
             e.textContent = e.getAttribute('data-hunt-mask'); \
             const st = e.getAttribute('data-hunt-mask-style'); \
             if (st) e.setAttribute('style', st); else e.removeAttribute('style'); \
             e.removeAttribute('data-hunt-mask'); e.removeAttribute('data-hunt-mask-style'); } return true; })()"
                .to_string()
        };
        self.exec(session, &["eval".into(), js]).await.map(|_| ())
    }

    /// Takes a Screen's screenshot to `path` with `mask` applied, and, when
    /// `baseline` is given, compares the page with it. Returns
    /// `(matches, mismatch percent, diff image)` for the comparison.
    pub async fn capture_screen(
        &self,
        scenario_id: &str,
        path: &Path,
        mask: &[String],
        full: bool,
        baseline: Option<(&Path, &Path)>,
    ) -> Result<Option<(bool, f64, PathBuf)>, RpcError> {
        let session = self.session(scenario_id).await?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|e| failure(format!("cannot create {}: {e}", dir.display())))?;
        }
        self.set_mask(&session, mask, true).await?;
        let result = async {
            let mut args = vec!["screenshot".to_string(), path.display().to_string()];
            if full {
                args.push("--full".into());
            }
            self.exec(&session, &args).await?;
            let Some((baseline, diff_out)) = baseline else {
                return Ok(None);
            };
            let mut args = vec![
                "diff".to_string(),
                "screenshot".into(),
                "--baseline".into(),
                baseline.display().to_string(),
                "--output".into(),
                diff_out.display().to_string(),
            ];
            if full {
                args.push("--full".into());
            }
            let data = self.exec(&session, &args).await?;
            let same_size = data.get("dimensionMismatch").is_none_or(Value::is_null);
            let percent = data
                .get("mismatchPercentage")
                .and_then(Value::as_f64)
                .unwrap_or(100.0);
            let matched = data.get("match").and_then(Value::as_bool) == Some(true);
            Ok(Some((
                matched && same_size,
                if same_size { percent } else { 100.0 },
                diff_out.to_path_buf(),
            )))
        }
        .await;
        let _ = self.set_mask(&session, mask, false).await;
        result
    }

    /// Where a Screen's screenshot goes for this run.
    pub fn screen_path(&self, scenario_id: &str, file: &str) -> PathBuf {
        self.artifacts
            .join(slug(scenario_id))
            .join("screens")
            .join(file)
    }

    /// Handles a `browser.*` call from a Step.
    pub async fn handle(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        let scenario = params
            .get("scenarioId")
            .and_then(Value::as_str)
            .ok_or_else(|| failure("browser call without scenarioId".into()))?
            .to_string();
        let session = self.session(&scenario).await?;
        let target = || -> Result<Target, RpcError> {
            serde_json::from_value(params.get("target").cloned().unwrap_or(Value::Null))
                .map_err(|e| failure(format!("bad target: {e}")))
        };
        let str_param = |key: &str| -> Result<String, RpcError> {
            params
                .get(key)
                .and_then(Value::as_str)
                .map(String::from)
                .ok_or_else(|| failure(format!("missing {key}")))
        };

        match method {
            "browser.open" => {
                let url = str_param("url")?;
                self.exec(&session, &["open".into(), url]).await
            }
            "browser.click" => self.exec(&session, &target()?.args("click", None)).await,
            "browser.fill" => {
                let value = str_param("value")?;
                self.exec(&session, &target()?.args("fill", Some(&value)))
                    .await
            }
            "browser.press" => {
                let key = str_param("key")?;
                self.exec(&session, &["press".into(), key]).await
            }
            "browser.text" => {
                let data = match target()? {
                    Target::Css(css) | Target::CssObj { css } => {
                        self.exec(&session, &["get".into(), "text".into(), css])
                            .await?
                    }
                    other => self.exec(&session, &other.args("text", None)).await?,
                };
                Ok(json!(pick_text(&data)))
            }
            "browser.url" => {
                let data = self.exec(&session, &["get".into(), "url".into()]).await?;
                Ok(json!(pick_text(&data)))
            }
            "browser.waitFor" => {
                let mut args = vec!["wait".into()];
                if let Ok(text) = str_param("text") {
                    args.extend(["--text".into(), text]);
                } else if let Ok(url) = str_param("url") {
                    args.extend(["--url".into(), url]);
                } else if let Ok(css) = str_param("css") {
                    args.push(css);
                } else {
                    return Err(failure("waitFor needs text, url or css".into()));
                }
                self.exec(&session, &args).await
            }
            "browser.eval" => {
                let js = str_param("js")?;
                self.exec(&session, &["eval".into(), js]).await
            }
            "browser.snapshot" => {
                let mut args = vec!["snapshot".to_string()];
                if params.get("interactive").and_then(Value::as_bool) == Some(true) {
                    args.push("-i".into());
                }
                self.exec(&session, &args).await
            }
            "browser.screenshot" => {
                let name = params.get("name").and_then(Value::as_str);
                let path = self.screenshot_path(&scenario, name).await;
                if let Some(dir) = path.parent() {
                    std::fs::create_dir_all(dir)
                        .map_err(|e| failure(format!("cannot create {}: {e}", dir.display())))?;
                }
                let mut args = vec!["screenshot".to_string(), path.display().to_string()];
                if params.get("full").and_then(Value::as_bool) == Some(true) {
                    args.push("--full".into());
                }
                self.exec(&session, &args).await?;
                Ok(json!({ "path": path }))
            }
            "browser.vitals" => {
                self.exec(&session, &["vitals".into(), "--json".into()])
                    .await
            }
            "browser.a11y" => self.exec(&session, &["a11y".into(), "--json".into()]).await,
            other => Err(RpcError {
                code: RpcError::METHOD_NOT_FOUND,
                message: format!("unknown browser method {other}"),
                data: None,
            }),
        }
    }
}

/// agent-browser returns text in a few shapes; take the first string.
fn pick_text(data: &Value) -> String {
    match data {
        Value::String(s) => s.clone(),
        Value::Object(map) => ["text", "result", "url", "value"]
            .iter()
            .find_map(|k| map.get(*k).and_then(Value::as_str).map(String::from))
            .unwrap_or_else(|| data.to_string()),
        other => other.to_string(),
    }
}

fn failure(message: String) -> RpcError {
    RpcError {
        code: RpcError::INTERNAL,
        message,
        data: None,
    }
}

pub(crate) fn slug(scenario_id: &str) -> String {
    let file = Path::new(scenario_id)
        .file_name()
        .map(|f| f.to_string_lossy().to_string())
        .unwrap_or_else(|| scenario_id.to_string());
    slug_str(&file)
}

pub(crate) fn slug_str(s: &str) -> String {
    s.chars()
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
        .join("-")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_targets_to_agent_browser_args() {
        let t: Target =
            serde_json::from_value(json!({"role": "button", "name": "Sign up"})).unwrap();
        assert_eq!(
            t.args("click", None),
            ["find", "role", "button", "click", "--name", "Sign up"]
        );
        let t: Target = serde_json::from_value(json!({"label": "Email"})).unwrap();
        assert_eq!(
            t.args("fill", Some("a@b.c")),
            ["find", "label", "Email", "fill", "a@b.c"]
        );
        let t: Target = serde_json::from_value(json!("button.primary")).unwrap();
        assert_eq!(t.args("click", None), ["click", "button.primary"]);
    }

    #[test]
    fn slugs_scenario_ids() {
        assert_eq!(slug("/x/features/Sign Up.feature:12"), "sign-up-feature-12");
    }
}
