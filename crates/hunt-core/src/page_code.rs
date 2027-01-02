//! The browser's part of a Mapping Run: which scripts, style rules and other
//! files the pages of a Scenario used, by Step.
//!
//! A [`Recorder`] listens to one Scenario's browser over a DevTools connection
//! of Hunt's own. Chromium counts function calls and style rules. When a tab
//! leaves a page those counts are gone, and a navigation that has started can no
//! longer be held, so every page stops in `beforeunload` until it has been read.
//! [`crate::page_files`] then finds the files in the repository.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use reqwest::Url;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;

use crate::devtools::{self, Socket};
use crate::snapshots::sha256_hex;
use crate::source_map::SourceMap;

/// How often a page is read while a Step goes on. Only a worker or a tab that
/// closes by itself can lose what it did since.
const POLL: Duration = Duration::from_millis(500);
/// Longest that Hunt waits for a source map.
const MAP_TIMEOUT: Duration = Duration::from_secs(10);
/// Stops a page that is left. In a world of its own, so the product cannot see it.
const LEAVING: &str = "addEventListener('beforeunload', () => { debugger; })";

/// A script or stylesheet as it was served: its path, and the hash of its text.
/// Without the host, since every Scenario may have a server of its own.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CodeKey {
    pub path: String,
    pub hash: String,
}

/// The text of a script or stylesheet, and its source map when it names one that is there.
#[derive(Debug, Clone, Default)]
pub struct Code {
    pub text: String,
    pub map: Option<SourceMap>,
}

/// A function of a script, or a rule of a stylesheet: where it is in the text, in UTF-16 units.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Part {
    pub start: u32,
    pub end: u32,
    pub name: String,
}

/// All code that the pages of a run loaded.
#[derive(Debug, Default)]
pub struct Library {
    pub codes: HashMap<CodeKey, Arc<Code>>,
    /// Every function and rule that is known, whether it ran or not.
    pub parts: HashMap<CodeKey, BTreeSet<Part>>,
}

/// A panic elsewhere leaves nothing half written here.
pub(crate) fn locked<T>(one: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    one.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// What ran in one script or stylesheet, by Step. A Step with no parts only loaded it.
type Used = BTreeMap<usize, BTreeMap<Part, f64>>;

/// What one Scenario's pages used.
#[derive(Debug, Clone, Default)]
pub struct Recording {
    pub code: HashMap<CodeKey, Used>,
    /// Paths of pictures, fonts and other files, by Step.
    pub files: BTreeMap<usize, BTreeSet<String>>,
}

enum Command {
    /// What runs from now on belongs to this Step. Answered when the one before has been read.
    Step(usize, oneshot::Sender<Result<(), String>>),
    Finish(oneshot::Sender<Result<Recording, String>>),
}

/// Listens to one Scenario's browser.
pub struct Recorder {
    commands: mpsc::Sender<Command>,
}

fn gone() -> String {
    "the browser's DevTools connection closed while the page code was recorded".into()
}

impl Recorder {
    pub async fn start(
        url: &str,
        step: usize,
        library: Arc<Mutex<Library>>,
    ) -> Result<Self, String> {
        let socket = devtools::connect(url).await?;
        let (commands, rx) = mpsc::channel(4);
        tokio::spawn(serve(socket, step, library, rx));
        let recorder = Recorder { commands };
        // Returns once the tabs that are open already are listened to.
        recorder.step(step).await?;
        Ok(recorder)
    }

    pub async fn step(&self, step: usize) -> Result<(), String> {
        self.ask(|done| Command::Step(step, done)).await
    }

    pub async fn finish(&self) -> Result<Recording, String> {
        self.ask(Command::Finish).await
    }

    async fn ask<T>(
        &self,
        command: impl FnOnce(oneshot::Sender<Result<T, String>>) -> Command,
    ) -> Result<T, String> {
        let (done, wait) = oneshot::channel();
        self.commands
            .send(command(done))
            .await
            .map_err(|_| gone())?;
        tokio::time::timeout(devtools::TIMEOUT + MAP_TIMEOUT, wait)
            .await
            .map_err(|_| "reading the page code timed out".to_string())?
            .map_err(|_| gone())?
    }
}

/// A script or stylesheet of one target, by the id that the browser gave it.
type Id = (String, String);

/// What a sent command's answer means.
enum Sent {
    /// Follows the targets below one, and turns the counting on.
    Follow(Option<String>),
    Calls {
        session: String,
        step: usize,
    },
    Rules {
        session: String,
        step: usize,
    },
    Source {
        session: String,
        key: CodeKey,
        url: String,
        map: String,
    },
    Sheet {
        id: Id,
        url: String,
        map: String,
    },
    Other,
}

struct Listener {
    socket: Socket,
    next: u64,
    sent: HashMap<u64, Sent>,
    /// Session of each tab, frame and worker, and whether it is a worker.
    targets: HashMap<String, bool>,
    step: usize,
    library: Arc<Mutex<Library>>,
    scripts: HashMap<Id, CodeKey>,
    sheets: HashMap<Id, CodeKey>,
    calls: HashMap<Id, Used>,
    rules: HashMap<Id, Used>,
    unused: HashMap<Id, BTreeSet<Part>>,
    files: BTreeMap<usize, BTreeSet<String>>,
    /// Source maps on their way.
    maps: tokio::task::JoinSet<(CodeKey, Code)>,
}

type Closed = tokio_tungstenite::tungstenite::Error;

impl Listener {
    async fn send(
        &mut self,
        session: Option<&str>,
        method: &str,
        params: Value,
        kind: Sent,
    ) -> Result<(), Closed> {
        self.next += 1;
        let mut message = json!({ "id": self.next, "method": method, "params": params });
        if let Some(s) = session {
            message["sessionId"] = json!(s);
        }
        self.sent.insert(self.next, kind);
        self.socket.send(Message::text(message.to_string())).await
    }

    async fn follow(&mut self, session: Option<&str>) -> Result<(), Closed> {
        let params = json!({ "autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true });
        self.send(
            session,
            "Target.setAutoAttach",
            params,
            Sent::Follow(session.map(String::from)),
        )
        .await
    }

    async fn attached(&mut self, session: &str, kind: &str) -> Result<(), Closed> {
        let worker = kind.contains("worker");
        if worker || matches!(kind, "page" | "iframe") {
            self.targets.insert(session.to_string(), worker);
            let mut commands = Vec::new();
            if !worker {
                let leaving =
                    json!({ "source": LEAVING, "worldName": "hunt", "runImmediately": true });
                commands.extend([
                    ("Page.enable", json!({})),
                    ("Page.addScriptToEvaluateOnNewDocument", leaving),
                    ("DOM.enable", json!({})),
                    ("CSS.enable", json!({})),
                    ("CSS.startRuleUsageTracking", json!({})),
                ]);
            }
            commands.extend([
                ("Network.enable", json!({})),
                ("Debugger.enable", json!({})),
                ("Profiler.enable", json!({})),
                (
                    "Profiler.startPreciseCoverage",
                    json!({ "callCount": true, "detailed": false }),
                ),
            ]);
            for (method, params) in commands {
                self.send(Some(session), method, params, Sent::Other)
                    .await?;
            }
            self.follow(Some(session)).await?;
        }
        self.send(
            Some(session),
            "Runtime.runIfWaitingForDebugger",
            json!({}),
            Sent::Other,
        )
        .await
    }

    /// Asks a target for what ran since it was asked last.
    async fn take(&mut self, session: &str) -> Result<(), Closed> {
        let Some(&worker) = self.targets.get(session) else {
            return Ok(());
        };
        let (step, owned) = (self.step, session.to_string());
        self.send(
            Some(session),
            "Profiler.takePreciseCoverage",
            json!({}),
            Sent::Calls {
                session: owned.clone(),
                step,
            },
        )
        .await?;
        if !worker {
            self.send(
                Some(session),
                "CSS.takeCoverageDelta",
                json!({}),
                Sent::Rules {
                    session: owned,
                    step,
                },
            )
            .await?;
        }
        Ok(())
    }

    async fn take_all(&mut self) -> Result<(), Closed> {
        for session in self.targets.keys().cloned().collect::<Vec<_>>() {
            self.take(&session).await?;
        }
        Ok(())
    }

    /// Asks for the text of a script, once per run.
    async fn parsed(&mut self, session: &str, p: &Value) -> Result<(), Closed> {
        let text = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or_default();
        let (id, url, map) = (
            text("scriptId"),
            text("url"),
            text("sourceMapURL").to_string(),
        );
        let Some(path) = path_of(url) else {
            return Ok(());
        };
        let key = CodeKey {
            path,
            hash: text("hash").to_string(),
        };
        self.scripts
            .insert((session.to_string(), id.to_string()), key.clone());
        if locked(&self.library).codes.contains_key(&key) {
            return Ok(());
        }
        let params = json!({ "scriptId": id });
        self.send(
            Some(session),
            "Debugger.getScriptSource",
            params,
            Sent::Source {
                session: session.to_string(),
                key,
                url: url.to_string(),
                map,
            },
        )
        .await
    }

    async fn sheet(&mut self, session: &str, header: &Value) -> Result<(), Closed> {
        let text = |k: &str| header.get(k).and_then(Value::as_str).unwrap_or_default();
        // A <style> element is part of its page.
        if header["isInline"] == true || path_of(text("sourceURL")).is_none() {
            return Ok(());
        }
        let id = text("styleSheetId").to_string();
        let kind = Sent::Sheet {
            id: (session.to_string(), id.clone()),
            url: text("sourceURL").to_string(),
            map: text("sourceMapURL").to_string(),
        };
        self.send(
            Some(session),
            "CSS.getStyleSheetText",
            json!({ "styleSheetId": id }),
            kind,
        )
        .await
    }

    /// Keeps the text of a script or stylesheet, and fetches its source map.
    fn keep(&mut self, key: CodeKey, url: &str, map: String, text: String) {
        if locked(&self.library).codes.contains_key(&key) {
            return;
        }
        if map.is_empty() {
            locked(&self.library)
                .codes
                .insert(key, Arc::new(Code { text, map: None }));
            return;
        }
        let url = url.to_string();
        self.maps.spawn(async move {
            let map = fetch_map(&url, &map).await;
            (key, Code { text, map })
        });
    }

    async fn received(&mut self, message: &Value) -> Result<(), Closed> {
        if let Some(id) = message.get("id").and_then(Value::as_u64) {
            if let Some(kind) = self.sent.remove(&id) {
                self.answered(kind, &message["result"]);
            }
            return Ok(());
        }
        let params = &message["params"];
        let session = message
            .get("sessionId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        match message
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or_default()
        {
            "Target.attachedToTarget" => {
                if let Some(s) = params["sessionId"].as_str() {
                    let kind = params
                        .pointer("/targetInfo/type")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    self.attached(s, kind).await?;
                }
            }
            "Target.detachedFromTarget" => {
                if let Some(s) = params["sessionId"].as_str() {
                    self.targets.remove(s);
                    // A closed target answers nothing more.
                    self.sent.retain(|_, kind| match kind {
                        Sent::Follow(Some(t))
                        | Sent::Calls { session: t, .. }
                        | Sent::Rules { session: t, .. } => t != s,
                        Sent::Sheet { id, .. } => id.0 != s,
                        // The next page that loads it is asked again.
                        Sent::Source { session: t, .. } => t != s,
                        _ => true,
                    });
                }
            }
            "Debugger.scriptParsed" => self.parsed(&session, params).await?,
            "CSS.styleSheetAdded" => self.sheet(&session, &params["header"]).await?,
            // The page is being left, or the product has a `debugger` of its own.
            "Debugger.paused" => {
                self.take(&session).await?;
                self.send(Some(&session), "Debugger.resume", json!({}), Sent::Other)
                    .await?;
            }
            "Network.responseReceived" => {
                let kind = params["type"].as_str().unwrap_or_default();
                let url = params
                    .pointer("/response/url")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if let (false, Some(path)) = (
                    matches!(
                        kind,
                        "Script"
                            | "Stylesheet"
                            | "Document"
                            | "XHR"
                            | "Fetch"
                            | "EventSource"
                            | "Preflight"
                            | "Ping"
                    ),
                    path_of(url),
                ) {
                    self.files.entry(self.step).or_default().insert(path);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn answered(&mut self, kind: Sent, result: &Value) {
        let list = |k: &str| {
            result
                .get(k)
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
        };
        let at = |v: &Value, k: &str| v.get(k).and_then(Value::as_f64).unwrap_or(0.0) as u32;
        match kind {
            Sent::Calls { session, step } => {
                for script in list("result") {
                    let id = (
                        session.clone(),
                        script["scriptId"].as_str().unwrap_or_default().to_string(),
                    );
                    let Some(key) = self.scripts.get(&id) else {
                        continue;
                    };
                    for f in script["functions"].as_array().into_iter().flatten() {
                        let range = &f["ranges"][0];
                        let part = Part {
                            start: at(range, "startOffset"),
                            end: at(range, "endOffset"),
                            name: f["functionName"].as_str().unwrap_or_default().to_string(),
                        };
                        let count = range["count"].as_f64().unwrap_or(0.0);
                        if count > 0.0 {
                            *self
                                .calls
                                .entry(id.clone())
                                .or_default()
                                .entry(step)
                                .or_default()
                                .entry(part.clone())
                                .or_default() += count;
                        }
                        locked(&self.library)
                            .parts
                            .entry(key.clone())
                            .or_default()
                            .insert(part);
                    }
                }
            }
            Sent::Rules { session, step } => {
                for rule in list("coverage") {
                    let id = (
                        session.clone(),
                        rule["styleSheetId"]
                            .as_str()
                            .unwrap_or_default()
                            .to_string(),
                    );
                    let part = Part {
                        start: at(rule, "startOffset"),
                        end: at(rule, "endOffset"),
                        name: String::new(),
                    };
                    if rule["used"] == true {
                        self.rules
                            .entry(id)
                            .or_default()
                            .entry(step)
                            .or_default()
                            .insert(part, 1.0);
                    } else {
                        self.unused.entry(id).or_default().insert(part);
                    }
                }
            }
            Sent::Source { key, url, map, .. } => {
                if let Some(text) = result["scriptSource"].as_str() {
                    self.keep(key, &url, map, text.to_string());
                }
            }
            Sent::Sheet { id, url, map } => {
                if let (Some(text), Some(path)) = (result["text"].as_str(), path_of(&url)) {
                    let key = CodeKey {
                        path,
                        hash: sha256_hex(text.as_bytes()),
                    };
                    self.sheets.insert(id.clone(), key.clone());
                    // Loaded, whether one of its rules fits or not.
                    self.rules
                        .entry(id)
                        .or_default()
                        .entry(self.step)
                        .or_default();
                    self.keep(key, &url, map, text.to_string());
                }
            }
            Sent::Follow(_) | Sent::Other => {}
        }
    }

    /// Whether everything that was asked for is here. Source maps are only waited for at the end.
    fn settled(&self) -> bool {
        self.sent.values().all(|s| matches!(s, Sent::Other))
    }

    fn recording(&mut self) -> Recording {
        let mut out = Recording {
            code: HashMap::new(),
            files: std::mem::take(&mut self.files),
        };
        let mut library = locked(&self.library);
        for (ids, used) in [
            (&self.scripts, &mut self.calls),
            (&self.sheets, &mut self.rules),
        ] {
            for (id, steps) in used.drain() {
                let Some(key) = ids.get(&id) else { continue };
                let mine = out.code.entry(key.clone()).or_default();
                for (step, parts) in steps {
                    let mine = mine.entry(step).or_default();
                    for (part, count) in parts {
                        library
                            .parts
                            .entry(key.clone())
                            .or_default()
                            .insert(part.clone());
                        *mine.entry(part).or_default() += count;
                    }
                }
            }
        }
        for (id, parts) in self.unused.drain() {
            if let Some(key) = self.sheets.get(&id) {
                library.parts.entry(key.clone()).or_default().extend(parts);
            }
        }
        out
    }
}

async fn serve(
    socket: Socket,
    step: usize,
    library: Arc<Mutex<Library>>,
    mut commands: mpsc::Receiver<Command>,
) {
    let mut l = Listener {
        socket,
        next: 0,
        sent: HashMap::new(),
        targets: HashMap::new(),
        step,
        library,
        scripts: HashMap::new(),
        sheets: HashMap::new(),
        calls: HashMap::new(),
        rules: HashMap::new(),
        unused: HashMap::new(),
        files: BTreeMap::new(),
        maps: tokio::task::JoinSet::new(),
    };
    let mut stepping: Option<oneshot::Sender<Result<(), String>>> = None;
    let mut finishing: Option<oneshot::Sender<Result<Recording, String>>> = None;
    let mut poll = tokio::time::interval(POLL);
    poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    if l.follow(None).await.is_err() {
        return;
    }
    loop {
        if l.settled() {
            if let Some(done) = stepping.take() {
                let _ = done.send(Ok(()));
            }
            if l.maps.is_empty()
                && let Some(done) = finishing.take()
            {
                let _ = done.send(Ok(l.recording()));
                let _ = l.socket.close(None).await;
                return;
            }
        }
        let result = tokio::select! {
            command = commands.recv() => match command {
                Some(Command::Step(step, done)) => {
                    let result = l.take_all().await;
                    l.step = step;
                    stepping = Some(done);
                    result
                }
                Some(Command::Finish(done)) => {
                    finishing = Some(done);
                    let mut result = l.take_all().await;
                    for (session, worker) in l.targets.clone() {
                        if !worker && result.is_ok() {
                            // Gives the rules that nothing used, too.
                            let kind = Sent::Rules { session: session.clone(), step: l.step };
                            result = l.send(Some(&session), "CSS.stopRuleUsageTracking", json!({}), kind).await;
                        }
                    }
                    result
                }
                None => return,
            },
            Some(map) = l.maps.join_next() => {
                if let Ok((key, code)) = map {
                    locked(&l.library).codes.insert(key, Arc::new(code));
                }
                Ok(())
            }
            _ = poll.tick(), if stepping.is_none() && finishing.is_none() && l.settled() => l.take_all().await,
            message = l.socket.next() => match message {
                Some(Ok(Message::Text(text))) => match serde_json::from_str::<Value>(&text) {
                    Ok(v) => l.received(&v).await,
                    Err(_) => Ok(()),
                },
                Some(Ok(_)) => Ok(()),
                Some(Err(e)) => Err(e),
                None => return,
            },
        };
        if result.is_err() {
            return;
        }
    }
}

/// The path of an address on the web, without what follows a `?`. `None` for code that has no
/// address, such as what a browser extension or `eval` brings.
fn path_of(url: &str) -> Option<String> {
    let url = Url::parse(url)
        .ok()
        .filter(|u| matches!(u.scheme(), "http" | "https"))?;
    Some(percent_decoded(url.path()))
}

fn percent_decoded(path: &str) -> String {
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = (bytes[i] == b'%').then(|| path.get(i + 1..i + 3)).flatten();
        match hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
            Some(b) => {
                out.push(b);
                i += 3;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The source map that a script at `url` names: inside it, or at an address next to it.
async fn fetch_map(url: &str, map: &str) -> Option<SourceMap> {
    let text = if let Some(data) = map.strip_prefix("data:") {
        let (head, body) = data.split_once(',')?;
        if head.ends_with(";base64") {
            use base64::Engine;
            String::from_utf8(
                base64::engine::general_purpose::STANDARD
                    .decode(body)
                    .ok()?,
            )
            .ok()?
        } else {
            percent_decoded(body)
        }
    } else {
        let at = Url::parse(url).ok()?.join(map).ok()?;
        crate::tls::ensure_crypto_provider();
        let http = reqwest::Client::builder()
            .timeout(MAP_TIMEOUT)
            .build()
            .ok()?;
        let reply = http.get(at).send().await.ok()?;
        reply.status().is_success().then_some(())?;
        reply.text().await.ok()?
    };
    SourceMap::parse(&text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_code_by_its_path() {
        assert_eq!(
            path_of("http://127.0.0.1:4100/src/a%20b.ts?v=2#x").as_deref(),
            Some("/src/a b.ts")
        );
        assert_eq!(path_of("chrome-extension://abc/a.js"), None);
        assert_eq!(path_of(""), None);
        assert_eq!(percent_decoded("100%/%zz/%C4%85"), "100%/%zz/ą");
    }

    #[tokio::test]
    async fn reads_a_map_inside_the_script() {
        // {"version":3,"sources":["a.ts"],"mappings":"AAAA"}
        let data = "data:application/json;charset=utf-8;base64,eyJ2ZXJzaW9uIjozLCJzb3VyY2VzIjpbImEudHMiXSwibWFwcGluZ3MiOiJBQUFBIn0=";
        let map = fetch_map("http://x/a.js", data).await.unwrap();
        assert_eq!(map.sources, ["a.ts"]);
    }
}
