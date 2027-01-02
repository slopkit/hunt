//! Hunt's browser API, served to Steps as `browser.*` core services, and the
//! Browser Adapters behind it: agent-browser (a command per call) and
//! Playwright ([`crate::playwright`], one process per run). Both take
//! agent-browser's commands, so everything above [`Browser::exec`] is shared.
//!
//! Each Scenario run gets its own browser session (an isolated browser with
//! its own cookies and tabs). Before every Step the session's extra HTTP
//! headers are set to that Step's `traceparent` and `baggage`, so every request
//! the page makes is tied to the Step that caused it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};
use tokio::process::Command;
use tokio::sync::Mutex;

use crate::page_clock::{self, Cdp, PageClock};
use crate::page_code::{Library, Recorder, Recording};
use crate::playwright::Playwright;
use crate::protocol::RpcError;
use crate::trace::StepTrace;

/// `[browser]` in hunt.toml.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BrowserConfig {
    #[serde(default)]
    pub adapter: Adapter,
    /// Command that runs agent-browser, or the Node.js that runs Playwright.
    /// Default: `agent-browser` or `node`.
    #[serde(default)]
    pub command: Vec<String>,
    /// Which browser Playwright drives.
    #[serde(default)]
    pub engine: Option<Engine>,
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
            adapter: Adapter::default(),
            command: Vec::new(),
            engine: None,
            args: Vec::new(),
            video: default_video(),
        }
    }
}

fn default_video() -> bool {
    true
}

/// `[browser] adapter`: what drives the browser.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Adapter {
    #[default]
    AgentBrowser,
    Playwright,
}

/// `[browser] engine`, for Playwright.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    #[default]
    Chromium,
    Firefox,
    Webkit,
}

impl Engine {
    pub fn name(self) -> &'static str {
        match self {
            Engine::Chromium => "chromium",
            Engine::Firefox => "firefox",
            Engine::Webkit => "webkit",
        }
    }
}

impl BrowserConfig {
    /// `command`, or the Adapter's default.
    pub(crate) fn command(&self) -> Vec<String> {
        match (self.command.is_empty(), self.adapter) {
            (false, _) => self.command.clone(),
            (true, Adapter::AgentBrowser) => vec!["agent-browser".into()],
            (true, Adapter::Playwright) => vec!["node".into()],
        }
    }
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

/// `browser.emulate`: what a Scenario's pages are shown on.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Emulation {
    #[serde(default)]
    viewport: Option<Viewport>,
    /// Device pixels per CSS pixel. Only with a viewport.
    #[serde(default)]
    scale: Option<f64>,
    #[serde(default)]
    color_scheme: Option<ColorScheme>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
struct Viewport {
    width: u32,
    height: u32,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum ColorScheme {
    Light,
    Dark,
}

impl Emulation {
    /// The agent-browser commands that bring it about.
    fn commands(&self) -> Result<Vec<Vec<String>>, RpcError> {
        let mut out = Vec::new();
        match (self.viewport, self.scale) {
            (Some(v), scale) => {
                let mut args = vec!["set".into(), "viewport".into()];
                args.extend([v.width.to_string(), v.height.to_string()]);
                args.extend(scale.map(|s| s.to_string()));
                out.push(args);
            }
            (None, Some(_)) => return Err(failure("scale needs a viewport".into())),
            (None, None) => {}
        }
        if let Some(scheme) = self.color_scheme {
            let scheme = match scheme {
                ColorScheme::Light => "light",
                ColorScheme::Dark => "dark",
            };
            out.push(vec!["set".into(), "media".into(), scheme.into()]);
        }
        Ok(out)
    }
}

struct Session {
    name: String,
    opened: bool,
    trace: Option<StepTrace>,
    shots: usize,
    /// The file being recorded, once recording has started.
    video: Option<PathBuf>,
    /// Where a Clock Shift put this Scenario's pages. `None` until one did.
    clock: Option<PageClock>,
    /// The connection that moves agent-browser's pages.
    cdp: Option<Arc<Cdp>>,
    step: usize,
    /// Listens to what the pages run, in a Mapping Run.
    recorder: Option<Arc<Recorder>>,
}

/// What a Mapping Run records of the browsers.
#[derive(Default)]
struct PageCode {
    library: Arc<std::sync::Mutex<Library>>,
    /// By Scenario. `Err` says why a Scenario has no recording, or only a part of one.
    recordings: Mutex<HashMap<String, Result<Recording, String>>>,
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

/// The browsers of a run, one session per Scenario.
pub struct Browser {
    config: BrowserConfig,
    /// The Playwright process, when that is the Adapter.
    playwright: Option<Playwright>,
    run_id: String,
    artifacts: PathBuf,
    sessions: Mutex<HashMap<String, Session>>,
    /// Where recordings go until they are uploaded. `None` records nothing.
    video_dir: Option<PathBuf>,
    videos: Mutex<Vec<Video>>,
    /// A machine that cannot record says so once, not once per Scenario.
    video_warned: AtomicBool,
    /// `None` outside Mapping Runs.
    page_code: Option<PageCode>,
}

impl Browser {
    /// `root` is hunt.toml's directory, where Playwright is looked up.
    pub fn new(config: BrowserConfig, root: &Path, run_id: &str, artifacts: &Path) -> Self {
        let playwright =
            (config.adapter == Adapter::Playwright).then(|| Playwright::new(&config, root));
        Browser {
            config,
            playwright,
            run_id: run_id.to_string(),
            artifacts: artifacts.to_path_buf(),
            sessions: Mutex::default(),
            video_dir: None,
            videos: Mutex::default(),
            video_warned: AtomicBool::new(false),
            page_code: None,
        }
    }

    /// Records which code the pages run.
    pub fn with_page_code(mut self) -> Self {
        self.page_code = Some(PageCode::default());
        self
    }

    /// What the pages of the Scenarios that ended so far ran, and the code itself.
    pub async fn take_page_code(&self) -> (HashMap<String, Result<Recording, String>>, Library) {
        let Some(page_code) = &self.page_code else {
            return Default::default();
        };
        let recordings = std::mem::take(&mut *page_code.recordings.lock().await);
        let library = std::mem::take(&mut *crate::page_code::locked(&page_code.library));
        (recordings, library)
    }

    /// Notes that the recording of a Scenario is not whole.
    async fn lost_page_code(&self, scenario_id: &str, why: String) {
        if let Some(page_code) = &self.page_code {
            let mut recordings = page_code.recordings.lock().await;
            recordings
                .entry(scenario_id.to_string())
                .or_insert(Err(why));
        }
    }

    /// Starts to listen to what the pages of a browser run. It fails no Step.
    async fn start_recorder(
        &self,
        scenario_id: &str,
        name: &str,
        step: usize,
    ) -> Option<Arc<Recorder>> {
        let page_code = self.page_code.as_ref()?;
        let started = match self.playwright {
            Some(_) => Err("the Playwright Adapter does not record page code".to_string()),
            None => match self.cdp_url(name).await {
                Ok(url) => Recorder::start(&url, step, page_code.library.clone()).await,
                Err(e) => Err(e.message),
            },
        };
        match started {
            Ok(recorder) => Some(Arc::new(recorder)),
            Err(why) => {
                self.lost_page_code(scenario_id, why).await;
                None
            }
        }
    }

    /// Where the DevTools of a session's browser listen.
    async fn cdp_url(&self, name: &str) -> Result<String, RpcError> {
        let data = self.exec(name, &["get".into(), "cdp-url".into()]).await?;
        let url = data.get("cdpUrl").and_then(Value::as_str);
        url.map(String::from)
            .ok_or_else(|| failure("agent-browser gave no DevTools URL".into()))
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
            .unwrap_or_else(|_| Err(failure("recording timed out".into())))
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
    pub async fn step_started(
        &self,
        scenario_id: &str,
        step: usize,
        trace_id: &str,
        trace: &StepTrace,
    ) {
        let (session, recorder) = {
            let mut sessions = self.sessions.lock().await;
            let s = sessions
                .entry(scenario_id.to_string())
                .or_insert_with(|| Session {
                    name: format!("hunt-{}-{}", self.run_id, &trace_id[..12]),
                    opened: false,
                    trace: None,
                    shots: 0,
                    video: None,
                    clock: None,
                    cdp: None,
                    step,
                    recorder: None,
                });
            s.trace = Some(trace.clone());
            s.step = step;
            (s.opened.then(|| s.name.clone()), s.recorder.clone())
        };
        if let Some(recorder) = recorder
            && let Err(why) = recorder.step(step).await
        {
            self.lost_page_code(scenario_id, why).await;
        }
        if let Some(name) = session
            && let Err(e) = self.set_headers(&name, trace).await
        {
            eprintln!(
                "hunt: cannot set trace headers on browser {name}: {}",
                e.message
            );
        }
    }

    /// Called by the runner after a Scenario ends.
    pub async fn scenario_ended(&self, scenario_id: &str) {
        let session = self.sessions.lock().await.remove(scenario_id);
        if let Some(Session {
            name,
            opened: true,
            video,
            recorder,
            ..
        }) = session
        {
            if let (Some(recorder), Some(page_code)) = (recorder, &self.page_code) {
                let recording = recorder.finish().await;
                let mut recordings = page_code.recordings.lock().await;
                // An earlier failure stands: what was lost then is not in the recording.
                recordings
                    .entry(scenario_id.to_string())
                    .or_insert(recording);
            }
            if let Some(path) = video {
                match self.record(&name, &["stop"]).await {
                    Ok(_) if path.is_file() => self.videos.lock().await.push(Video {
                        scenario_id: scenario_id.to_string(),
                        path,
                    }),
                    Ok(_) => self.warn_video("the browser wrote no file"),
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

    /// Runs one command in `session` and returns its `data`.
    async fn exec(&self, session: &str, args: &[String]) -> Result<Value, RpcError> {
        if let Some(playwright) = &self.playwright {
            return playwright.exec(session, args).await.map_err(failure);
        }
        let command = self.config.command();
        let (program, base) = command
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
        let (name, needs_open, trace, step) = {
            let sessions = self.sessions.lock().await;
            let s = sessions
                .get(scenario_id)
                .ok_or_else(|| failure(format!("no running Scenario {scenario_id}")))?;
            (s.name.clone(), !s.opened, s.trace.clone(), s.step)
        };
        if needs_open {
            if let Some(trace) = &trace {
                self.set_headers(&name, trace).await?;
            }
            let recorder = self.start_recorder(scenario_id, &name, step).await;
            let video = self.start_video(&name).await;
            if let Some(s) = self.sessions.lock().await.get_mut(scenario_id) {
                s.opened = true;
                s.video = video;
                s.recorder = recorder;
            }
            self.apply_clock(scenario_id, &name).await?;
        }
        Ok(name)
    }

    /// Moves the wall clock a Scenario's pages see. Before the Scenario opens
    /// a browser this only remembers it.
    async fn set_clock(&self, scenario_id: &str, clock: PageClock) -> Result<(), RpcError> {
        let (name, opened) = {
            let mut sessions = self.sessions.lock().await;
            let s = sessions
                .get_mut(scenario_id)
                .ok_or_else(|| failure(format!("no running Scenario {scenario_id}")))?;
            s.clock = Some(clock);
            (s.name.clone(), s.opened)
        };
        if opened {
            self.apply_clock(scenario_id, &name).await?;
        }
        Ok(())
    }

    async fn apply_clock(&self, scenario_id: &str, name: &str) -> Result<(), RpcError> {
        let (clock, cdp) = match self.sessions.lock().await.get(scenario_id) {
            Some(s) => (s.clock, s.cdp.clone()),
            None => (None, None),
        };
        let Some(clock) = clock else {
            return Ok(());
        };
        if self.playwright.is_some() {
            let args = ["clock".into(), page_clock::script(clock)];
            return self.exec(name, &args).await.map(|_| ());
        }
        if let Some(cdp) = cdp {
            return cdp.set(clock).await.map_err(failure);
        }
        let url = self.cdp_url(name).await?;
        let cdp = Cdp::connect(&url, clock).await.map_err(failure)?;
        if let Some(s) = self.sessions.lock().await.get_mut(scenario_id) {
            s.cdp = Some(Arc::new(cdp));
        }
        Ok(())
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

    /// Where a Step finds the engine itself: the browser's DevTools address and
    /// the tab that the Scenario's other browser calls act on.
    async fn engine(&self, session: &str) -> Result<Value, RpcError> {
        if self.playwright.is_some() {
            return Err(failure(
                "ctx.browser.playwright() needs [browser] adapter = \"agent-browser\": \
                 the Playwright Adapter's pages live in a process of their own"
                    .into(),
            ));
        }
        let url = self.cdp_url(session).await?;
        let data = self.exec(session, &["tab".into(), "list".into()]).await?;
        let target = data
            .get("tabs")
            .and_then(Value::as_array)
            .and_then(|tabs| tabs.iter().find(|t| t["active"] == true))
            .and_then(|t| t["targetId"].as_str())
            .ok_or_else(|| failure("agent-browser has no active tab".into()))?;
        Ok(json!({ "cdpUrl": url, "targetId": target }))
    }

    /// Replaces the text of `mask` selectors with a fixed placeholder on a
    /// grey box (or restores it), so values that change every run (emails,
    /// dates) change neither the pixels nor the layout of the screenshot. The
    /// element keeps its child nodes in a property of its own meanwhile, so it
    /// gets back the very same ones, with their listeners.
    async fn set_mask(&self, session: &str, mask: &[String], on: bool) -> Result<(), RpcError> {
        if mask.is_empty() {
            return Ok(());
        }
        let selector = serde_json::to_string(&mask.join(", ")).unwrap_or_default();
        // Web components keep their content in shadow roots, which a selector
        // does not see from outside.
        let all = "const all = (root, css) => [...root.querySelectorAll(css), \
             ...[...root.querySelectorAll('*')].flatMap((e) => e.shadowRoot ? all(e.shadowRoot, css) : [])];";
        let js = if on {
            format!(
                "(() => {{ {all} for (const e of all(document, {selector})) {{ \
                 if (!e.isConnected || e.hasAttribute('data-hunt-mask')) continue; \
                 e.setAttribute('data-hunt-mask', e.textContent); \
                 e.setAttribute('data-hunt-mask-style', e.getAttribute('style') ?? ''); \
                 e.huntMasked = [...e.childNodes]; \
                 e.textContent = '••••••'; \
                 e.style.background = '#808080'; e.style.color = '#808080'; }} return true; }})()"
            )
        } else {
            format!(
                "(() => {{ {all} for (const e of all(document, '[data-hunt-mask]')) {{ \
                 e.replaceChildren(...(e.huntMasked ?? [e.getAttribute('data-hunt-mask')])); \
                 delete e.huntMasked; \
                 const st = e.getAttribute('data-hunt-mask-style'); \
                 if (st) e.setAttribute('style', st); else e.removeAttribute('style'); \
                 e.removeAttribute('data-hunt-mask'); e.removeAttribute('data-hunt-mask-style'); }} return true; }})()"
            )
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

    /// Where the picture of a failed Scenario's page goes.
    pub fn failure_path(&self, scenario_id: &str) -> PathBuf {
        self.artifacts.join(slug(scenario_id)).join("failed.png")
    }

    /// Handles a `browser.*` call from a Step.
    pub async fn handle(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        let scenario = params
            .get("scenarioId")
            .and_then(Value::as_str)
            .ok_or_else(|| failure("browser call without scenarioId".into()))?
            .to_string();
        if method == "browser.clock" {
            let clock =
                serde_json::from_value(params).map_err(|e| failure(format!("bad clock: {e}")))?;
            return self.set_clock(&scenario, clock).await.map(|()| Value::Null);
        }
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
            "browser.emulate" => {
                let emulation: Emulation = serde_json::from_value(params)
                    .map_err(|e| failure(format!("bad emulation: {e}")))?;
                for args in emulation.commands()? {
                    self.exec(&session, &args).await?;
                }
                Ok(Value::Null)
            }
            "browser.engine" => self.engine(&session).await,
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

/// Text comes back in a few shapes; take the first string.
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
    fn emulation_becomes_agent_browser_settings() {
        let of = |v| serde_json::from_value::<Emulation>(v).unwrap().commands();
        assert_eq!(
            of(json!({ "viewport": { "width": 390, "height": 844 }, "scale": 2, "colorScheme": "dark" })).unwrap(),
            [vec!["set", "viewport", "390", "844", "2"], vec!["set", "media", "dark"]]
        );
        assert!(of(json!({})).unwrap().is_empty());
        assert!(of(json!({ "scale": 2 })).is_err());
    }

    #[test]
    fn slugs_scenario_ids() {
        assert_eq!(slug("/x/features/Sign Up.feature:12"), "sign-up-feature-12");
    }
}
