//! The browser's part of a Clock Shift: the wall clock pages see.
//!
//! [`script`] replaces `Date` (and `Intl`'s idea of "now") in a page. The
//! Playwright Adapter runs it through Playwright. agent-browser only takes
//! page scripts when it launches, so there [`Cdp`] runs it over a second
//! DevTools connection to the same browser, in every tab, frame and worker.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;

/// Where the page clock stands, relative to real time.
#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageClock {
    #[serde(default)]
    pub offset_ms: f64,
    /// The instant a frozen clock shows, in milliseconds since the epoch.
    #[serde(default)]
    pub frozen_ms: Option<f64>,
}

const SOURCE: &str = include_str!("page_clock.js");

/// JavaScript that puts a page's clock at `clock`.
pub fn script(clock: PageClock) -> String {
    let state = json!({ "offsetMs": clock.offset_ms, "frozenMs": clock.frozen_ms });
    SOURCE.replace("HUNT_CLOCK_STATE", &state.to_string())
}

/// Longest a change of the clock may take to reach every page.
const TIMEOUT: Duration = Duration::from_secs(10);

/// A DevTools connection that keeps every page of one browser on a clock.
/// Dropping it closes the connection.
pub struct Cdp {
    changes: mpsc::Sender<(PageClock, oneshot::Sender<Result<(), String>>)>,
}

impl Cdp {
    /// Connects to a browser's DevTools WebSocket.
    pub async fn connect(url: &str, clock: PageClock) -> Result<Self, String> {
        let connector = url.starts_with("wss:").then(tls).transpose()?;
        let (socket, _) = tokio::time::timeout(
            TIMEOUT,
            tokio_tungstenite::connect_async_tls_with_config(url, None, false, connector),
        )
        .await
        .map_err(|_| "connecting to the browser's DevTools timed out".to_string())?
        .map_err(|e| format!("cannot connect to the browser's DevTools: {e}"))?;
        let (changes, rx) = mpsc::channel(4);
        tokio::spawn(serve(socket, clock, rx));
        let cdp = Cdp { changes };
        // Returns once the tabs that are already open are on the clock.
        cdp.set(clock).await?;
        Ok(cdp)
    }

    /// Moves every page. Returns when the ones open now have moved.
    pub async fn set(&self, clock: PageClock) -> Result<(), String> {
        let (done, wait) = oneshot::channel();
        let gone = || "the browser's DevTools connection closed".to_string();
        self.changes.send((clock, done)).await.map_err(|_| gone())?;
        tokio::time::timeout(TIMEOUT, wait)
            .await
            .map_err(|_| "moving the browser's clock timed out".to_string())?
            .map_err(|_| gone())?
    }
}

fn tls() -> Result<tokio_tungstenite::Connector, String> {
    let config = crate::tls::client_config(Vec::new()).map_err(|e| format!("{e:#}"))?;
    Ok(tokio_tungstenite::Connector::Rustls(Arc::new(config)))
}

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// A tab, frame or worker the browser attached us to.
struct Target {
    worker: bool,
    /// The registered script, to replace when the clock changes.
    script: Option<String>,
}

/// What a sent command's answer means.
enum Sent {
    /// `Target.setAutoAttach`: its answer follows an `attachedToTarget` for
    /// every target that exists already.
    Follow(Option<String>),
    /// A clock script given to the session.
    Clock(String),
    Other,
}

struct Connection {
    socket: Socket,
    next: u64,
    sent: HashMap<u64, Sent>,
    targets: HashMap<String, Target>,
    clock: PageClock,
}

type Closed = tokio_tungstenite::tungstenite::Error;

impl Connection {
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

    /// Follows the targets under `session` (tabs, or a tab's frames and
    /// workers). New ones wait until they have the clock.
    async fn follow(&mut self, session: Option<&str>) -> Result<(), Closed> {
        let kind = Sent::Follow(session.map(String::from));
        let params = json!({ "autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true });
        self.send(session, "Target.setAutoAttach", params, kind)
            .await
    }

    async fn apply(&mut self, session: &str) -> Result<(), Closed> {
        let Some(target) = self.targets.get_mut(session) else {
            return Ok(());
        };
        let source = script(self.clock);
        let kind = Sent::Clock(session.to_string());
        if target.worker {
            return self
                .send(
                    Some(session),
                    "Runtime.evaluate",
                    json!({ "expression": source }),
                    kind,
                )
                .await;
        }
        if let Some(old) = target.script.take() {
            let params = json!({ "identifier": old });
            self.send(
                Some(session),
                "Page.removeScriptToEvaluateOnNewDocument",
                params,
                Sent::Other,
            )
            .await?;
        }
        let params = json!({ "source": source, "runImmediately": true });
        self.send(
            Some(session),
            "Page.addScriptToEvaluateOnNewDocument",
            params,
            kind,
        )
        .await
    }

    async fn received(&mut self, message: &Value) -> Result<(), Closed> {
        if let Some(id) = message.get("id").and_then(Value::as_u64) {
            if let Some(Sent::Clock(session)) = self.sent.remove(&id) {
                let script = message
                    .pointer("/result/identifier")
                    .and_then(Value::as_str);
                if let (Some(t), Some(script)) = (self.targets.get_mut(&session), script) {
                    t.script = Some(script.to_string());
                }
            }
            return Ok(());
        }
        let session = message.pointer("/params/sessionId").and_then(Value::as_str);
        match (message.get("method").and_then(Value::as_str), session) {
            (Some("Target.attachedToTarget"), Some(session)) => {
                let kind = message
                    .pointer("/params/targetInfo/type")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let worker = kind.contains("worker");
                if worker || matches!(kind, "page" | "iframe") {
                    self.targets.insert(
                        session.to_string(),
                        Target {
                            worker,
                            script: None,
                        },
                    );
                    if !worker {
                        // Without it the browser ignores scripts for new documents.
                        self.send(Some(session), "Page.enable", json!({}), Sent::Other)
                            .await?;
                    }
                    self.apply(session).await?;
                    self.follow(Some(session)).await?;
                }
                self.send(
                    Some(session),
                    "Runtime.runIfWaitingForDebugger",
                    json!({}),
                    Sent::Other,
                )
                .await?;
            }
            (Some("Target.detachedFromTarget"), Some(session)) => {
                self.targets.remove(session);
                // A closed target answers nothing more.
                self.sent.retain(|_, s| match s {
                    Sent::Clock(t) | Sent::Follow(Some(t)) => t != session,
                    _ => true,
                });
            }
            _ => {}
        }
        Ok(())
    }

    /// Whether every page known now has the current clock.
    fn settled(&self) -> bool {
        self.sent.values().all(|s| matches!(s, Sent::Other))
    }
}

async fn serve(
    socket: Socket,
    clock: PageClock,
    mut changes: mpsc::Receiver<(PageClock, oneshot::Sender<Result<(), String>>)>,
) {
    let mut c = Connection {
        socket,
        next: 0,
        sent: HashMap::new(),
        targets: HashMap::new(),
        clock,
    };
    let mut waiting: Vec<oneshot::Sender<Result<(), String>>> = Vec::new();
    if c.follow(None).await.is_err() {
        return;
    }
    loop {
        if c.settled() {
            waiting.drain(..).for_each(|w| drop(w.send(Ok(()))));
        }
        let result = tokio::select! {
            change = changes.recv() => match change {
                Some((clock, done)) => {
                    waiting.push(done);
                    if clock == c.clock {
                        continue;
                    }
                    c.clock = clock;
                    let mut result = Ok(());
                    for session in c.targets.keys().cloned().collect::<Vec<_>>() {
                        result = result.and(c.apply(&session).await);
                    }
                    result
                }
                None => {
                    let _ = c.socket.close(None).await;
                    return;
                }
            },
            message = c.socket.next() => match message {
                Some(Ok(Message::Text(text))) => match serde_json::from_str::<Value>(&text) {
                    Ok(v) => c.received(&v).await,
                    Err(_) => Ok(()),
                },
                Some(Ok(_)) => Ok(()),
                Some(Err(e)) => Err(e),
                None => return,
            },
        };
        if let Err(e) = result {
            let why = format!("the browser's DevTools connection failed: {e}");
            waiting
                .drain(..)
                .for_each(|w| drop(w.send(Err(why.clone()))));
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_script_carries_the_clock() {
        let s = script(PageClock {
            offset_ms: 86_400_000.0,
            frozen_ms: None,
        });
        assert!(
            s.trim_end()
                .ends_with(r#"({"frozenMs":null,"offsetMs":86400000.0});"#),
            "{s}"
        );
    }
}
