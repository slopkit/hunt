//! Takes the Function Coverage that Stalker's Sensors send during a Mapping Run, when nobody named
//! a rat. It understands what rat does: flat records on `/v1/coverage`, and OTLP JSON log records
//! on `/v1/logs`. Every other Signal is accepted and dropped.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use axum::extract::{DefaultBodyLimit, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use hunt_core::mapping::{Coverage, FileCoverage, FunctionCov};
use hunt_core::trace::{BAGGAGE_SCENARIO, BAGGAGE_STEP};
use serde_json::{Value, json};

/// Longest that the end of a run waits for Sensors that keep sending.
const PATIENCE: Duration = Duration::from_secs(60);

/// The entry of a Request Key for what ran outside Scenarios.
const WINDOW: &str = "stalker.window";

/// What was touched, by Scenario and Step.
pub type Found = HashMap<(String, usize), Coverage>;

struct Inbox {
    found: Found,
    startup: Coverage,
    last: Instant,
}

type Shared = Arc<Mutex<Inbox>>;

/// A panic in one request leaves nothing half written here.
fn locked(inbox: &Mutex<Inbox>) -> std::sync::MutexGuard<'_, Inbox> {
    inbox
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub struct Receiver {
    pub url: String,
    inbox: Shared,
}

impl Receiver {
    /// Listens on `address`, such as `127.0.0.1:0` for a free port.
    pub async fn start(address: &str) -> Result<Receiver> {
        let inbox: Shared = Arc::new(Mutex::new(Inbox {
            found: Found::new(),
            startup: Coverage::default(),
            last: Instant::now(),
        }));
        let listener = tokio::net::TcpListener::bind(address)
            .await
            .with_context(|| format!("cannot listen for Sensors on {address}"))?;
        let url = format!("http://{}", listener.local_addr()?);
        let app = Router::new()
            .route("/health", get(|| async { "ok" }))
            .route("/v1/coverage", post(flat))
            .route("/v1/logs", post(otlp))
            .fallback(|| async { Json(json!({ "success": true })) })
            .layer(DefaultBodyLimit::max(64 << 20))
            .with_state(inbox.clone());
        tokio::spawn(async move { axum::serve(listener, app).await });
        Ok(Receiver { url, inbox })
    }

    /// Everything that came, once nothing came for `quiet`, and what the product ran before the
    /// first Scenario.
    pub async fn finish(self, quiet: Duration) -> (Found, Coverage) {
        // The Sensors may not have begun with the last Scenario yet.
        let end = Instant::now();
        locked(&self.inbox).last = end;
        loop {
            let last = locked(&self.inbox).last;
            if last.elapsed() >= quiet || end.elapsed() > PATIENCE {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let mut inbox = locked(&self.inbox);
        (
            std::mem::take(&mut inbox.found),
            std::mem::take(&mut inbox.startup),
        )
    }
}

async fn flat(State(inbox): State<Shared>, Json(body): Json<Value>) -> Json<Value> {
    for record in body["coverage"].as_array().into_iter().flatten() {
        let key = text(&record["requestKey"]).unwrap_or_default();
        let of = |name: &str, entry: &str| text(&record[name]).or_else(|| in_key(&key, entry));
        keep(
            &inbox,
            of("scenario", BAGGAGE_SCENARIO),
            of("step", BAGGAGE_STEP),
            in_key(&key, WINDOW),
            record,
            &record["functions"],
        );
    }
    Json(json!({ "success": true }))
}

async fn otlp(State(inbox): State<Shared>, Json(body): Json<Value>) -> Json<Value> {
    let each = |v: &Value, k: &str| v[k].as_array().cloned().unwrap_or_default();
    let records = each(&body, "resourceLogs")
        .into_iter()
        .flat_map(|r| each(&r, "scopeLogs"))
        .flat_map(|s| each(&s, "logRecords"));
    for record in records {
        let attributes: HashMap<String, String> = each(&record, "attributes")
            .iter()
            .filter_map(|a| {
                Some((
                    a["key"].as_str()?.to_string(),
                    ["stringValue", "intValue", "boolValue"]
                        .iter()
                        .find_map(|t| text(&a["value"][t]))?,
                ))
            })
            .collect();
        let of = |k: &str| attributes.get(k).cloned();
        if of("stalker.signal").as_deref() != Some("function_coverage") {
            continue;
        }
        let body: Value = record["body"]["stringValue"]
            .as_str()
            .and_then(|b| serde_json::from_str(b).ok())
            .unwrap_or_default();
        let about = json!({ "service": of("service.name"), "file": of("code.filepath"), "granularity": of("stalker.coverage.granularity") });
        let key = of("stalker.request_key").unwrap_or_default();
        let named = |entry: &str| of(entry).or_else(|| in_key(&key, entry));
        keep(
            &inbox,
            named(BAGGAGE_SCENARIO),
            named(BAGGAGE_STEP),
            named(WINDOW),
            &about,
            &body["functions"],
        );
    }
    Json(json!({ "success": true }))
}

fn text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// An entry of a Request Key such as `hunt.scenario=a.feature:1,hunt.step=2`.
fn in_key(key: &str, entry: &str) -> Option<String> {
    key.split(',')
        .filter_map(|p| p.split_once('='))
        .find(|(k, _)| k.trim() == entry)
        .map(|(_, v)| v.trim().to_string())
}

/// Files one record. Sensors that are not keyed by Step have it under the first one.
fn keep(
    inbox: &Shared,
    scenario: Option<String>,
    step: Option<String>,
    window: Option<String>,
    about: &Value,
    functions: &Value,
) {
    let mut inbox = locked(inbox);
    inbox.last = Instant::now();
    let Some(file) = text(&about["file"]) else {
        return;
    };
    let functions: Vec<FunctionCov> = functions
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| serde_json::from_value(f.clone()).ok())
        .collect();
    let granularity = text(&about["granularity"]).or_else(|| {
        Some(
            if functions.is_empty() {
                "script"
            } else {
                "function"
            }
            .into(),
        )
    });
    let service = text(&about["service"]).unwrap_or_else(|| "unknown".into());
    let cov = Coverage(BTreeMap::from([(
        service,
        BTreeMap::from([(
            file,
            FileCoverage {
                granularity,
                functions,
            },
        )]),
    )]));
    let step = step.and_then(|s| s.parse().ok()).unwrap_or(0);
    if let Some(scenario) = scenario {
        inbox.found.entry((scenario, step)).or_default().merge(&cov);
    } else if window.as_deref() == Some("startup") {
        inbox.startup.merge(&cov);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn post(url: &str, body: Value) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (host, path) = url
            .strip_prefix("http://")
            .unwrap()
            .split_once('/')
            .unwrap();
        let mut s = tokio::net::TcpStream::connect(host).await.unwrap();
        let body = body.to_string();
        let head = format!(
            "POST /{path} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        s.write_all((head + &body).as_bytes()).await.unwrap();
        let mut reply = String::new();
        s.read_to_string(&mut reply).await.unwrap();
        assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
    }

    #[tokio::test]
    async fn takes_what_both_sensors_send() {
        let receiver = Receiver::start("127.0.0.1:0").await.unwrap();
        let url = receiver.url.clone();
        let function = json!({ "name": "pay", "line": 3, "column": 1, "endLine": 9, "endColumn": 2, "count": 2 });
        let record = |step: Value| json!({ "service": "api", "requestKey": "hunt.scenario=a:1", "step": step, "file": "src/pay.rs", "granularity": "function", "functions": [function] });
        post(
            &format!("{url}/v1/coverage"),
            json!({ "coverage": [record(json!("4")), record(json!(null)), { "service": "api", "requestKey": "stalker.window=startup", "file": "src/main.rs", "functions": [function] }] }),
        )
        .await;
        let attribute = |k: &str, v: &str| json!({ "key": k, "value": { "stringValue": v } });
        let log = json!({
            "body": { "stringValue": json!({ "functions": [function] }).to_string() },
            "attributes": [attribute("stalker.signal", "function_coverage"), attribute("stalker.request_key", "hunt.run=r,hunt.scenario=a:1,hunt.step=4"), attribute("code.filepath", "/r/web.ts"), attribute("service.name", "web")],
        });
        post(
            &format!("{url}/v1/logs"),
            json!({ "resourceLogs": [{ "scopeLogs": [{ "logRecords": [log, { "body": {} }] }] }] }),
        )
        .await;
        post(&format!("{url}/v1/traces"), json!({})).await;
        let (found, startup) = receiver.finish(Duration::from_millis(50)).await;
        assert!(startup.0["api"].contains_key("src/main.rs"));
        let step = &found[&("a:1".to_string(), 4)].0;
        assert_eq!(step["api"]["src/pay.rs"].functions[0].end_line, Some(9));
        assert_eq!(step["web"]["/r/web.ts"].functions[0].name, "pay");
        assert!(
            found.contains_key(&("a:1".to_string(), 0)),
            "without a Step it is the first"
        );
    }
}
