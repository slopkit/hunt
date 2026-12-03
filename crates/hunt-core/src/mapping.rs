//! Mapping Runs: which code each Step touched.
//!
//! After a run, Hunt asks rat (where Stalker's Sensors send Function Coverage)
//! for the functions each Step's requests executed, and writes `map.json`: the
//! Screens and Screen States the Steps reached as nodes, the Steps between
//! them as edges, each annotated with the functions, files and services
//! covered. The Experience Map (H12) reads that file.
//!
//! Function Coverage per request is exact only when measured requests do not
//! overlap, so a Mapping Run uses one Worker (see the ADR).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::protocol::StepStatus;
use crate::runner::ScenarioOutcome;
use crate::snapshots::ScreenRecord;
use crate::trace::{BAGGAGE_RUN, BAGGAGE_SCENARIO, BAGGAGE_STEP};

pub const DEFAULT_RAT: &str = "http://127.0.0.1:7410";
/// The baggage entries the Sensors must use as their Request Key
/// (`STALKER_COVERAGE_KEYS`). `hunt.run` keeps earlier runs' data out.
pub fn default_keys() -> Vec<String> {
    [BAGGAGE_RUN, BAGGAGE_SCENARIO, BAGGAGE_STEP].map(String::from).to_vec()
}

/// `[mapping]` in `hunt.toml`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MappingConfig {
    /// rat's base URL (plain `http://`). Default: `$STALKER_ENDPOINT`, else the local rat.
    pub rat_url: Option<String>,
    /// Environment variable holding rat's write key (sent as Basic auth), if rat needs one.
    pub write_key_env: Option<String>,
    /// The Sensors' `STALKER_COVERAGE_KEYS`, in order. Without `hunt.run`,
    /// Hunt can only filter by Scenario and Step, so data from earlier runs is summed in.
    #[serde(default = "default_keys")]
    pub keys: Vec<String>,
    /// How long to wait for the Sensors to deliver before asking again for Steps with no data.
    #[serde(default = "default_settle_ms")]
    pub settle_ms: u64,
}

fn default_settle_ms() -> u64 {
    1500
}

impl Default for MappingConfig {
    fn default() -> Self {
        Self { rat_url: None, write_key_env: None, keys: default_keys(), settle_ms: default_settle_ms() }
    }
}

impl MappingConfig {
    pub fn rat_url(&self) -> String {
        self.rat_url
            .clone()
            .or_else(|| std::env::var("STALKER_ENDPOINT").ok().filter(|v| !v.is_empty()))
            .unwrap_or_else(|| DEFAULT_RAT.to_string())
    }
}

/// One executed function.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FunctionCov {
    pub name: String,
    pub line: Option<u64>,
    pub column: Option<u64>,
    pub end_line: Option<u64>,
    pub end_column: Option<u64>,
    #[serde(default)]
    pub count: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FileCoverage {
    /// `function`, or `script` when the Sensor could only report the whole file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub granularity: Option<String>,
    pub functions: Vec<FunctionCov>,
}

/// Function Coverage: service, then file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Coverage(pub BTreeMap<String, BTreeMap<String, FileCoverage>>);

impl Coverage {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Adds `other`, summing the counts of the same function.
    pub fn merge(&mut self, other: &Coverage) {
        for (service, files) in &other.0 {
            let mine = self.0.entry(service.clone()).or_default();
            for (file, cov) in files {
                let entry = mine.entry(file.clone()).or_default();
                if entry.granularity.is_none() {
                    entry.granularity = cov.granularity.clone();
                }
                for f in &cov.functions {
                    match entry.functions.iter_mut().find(|m| {
                        (&m.name, m.line, m.column) == (&f.name, f.line, f.column)
                    }) {
                        Some(m) => m.count += f.count,
                        None => entry.functions.push(f.clone()),
                    }
                }
                entry.functions.sort_by(|a, b| (a.line, a.column, &a.name).cmp(&(b.line, b.column, &b.name)));
            }
        }
    }

    pub fn function_count(&self, service: &str) -> usize {
        self.0.get(service).map(|f| f.values().map(|c| c.functions.len()).sum()).unwrap_or(0)
    }

    pub fn summary(&self) -> BTreeMap<String, ServiceTotals> {
        self.0
            .iter()
            .map(|(s, files)| {
                let whole = files.values().filter(|f| f.functions.is_empty()).count();
                (s.clone(), ServiceTotals { files: files.len(), functions: self.function_count(s), whole_files: whole })
            })
            .collect()
    }

    /// Parses rat's `GET /v1/coverage` body.
    pub fn from_rat(body: &str) -> Result<Coverage> {
        #[derive(Deserialize)]
        struct Reply {
            files: Vec<RatFile>,
        }
        #[derive(Deserialize)]
        struct RatFile {
            service: Option<String>,
            file: String,
            granularity: Option<String>,
            #[serde(default)]
            functions: Vec<FunctionCov>,
        }
        let reply: Reply = serde_json::from_str(body).context("unexpected reply from rat")?;
        let mut cov = Coverage::default();
        for f in reply.files {
            cov.0
                .entry(f.service.unwrap_or_else(|| "unknown".into()))
                .or_default()
                .insert(f.file, FileCoverage { granularity: f.granularity, functions: f.functions });
        }
        Ok(cov)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ServiceTotals {
    pub files: usize,
    pub functions: usize,
    /// Files the Sensor could only report whole (Bun): in `files`, with no functions.
    #[serde(skip_serializing_if = "is_zero")]
    pub whole_files: usize,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// Where Hunt reads Function Coverage from.
pub struct RatClient {
    host: String,
    port: u16,
    base: String,
    authorization: Option<String>,
}

impl RatClient {
    pub fn new(url: &str, write_key: Option<&str>) -> Result<Self> {
        let rest = url
            .strip_prefix("http://")
            .ok_or_else(|| anyhow!("rat URL {url:?} must start with http:// (TLS is not supported yet)"))?;
        let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
        let (host, port) = match authority.rsplit_once(':') {
            Some((h, p)) => (h.to_string(), p.parse().with_context(|| format!("bad port in {url:?}"))?),
            None => (authority.to_string(), 80),
        };
        Ok(Self {
            host,
            port,
            base: format!("/{}", path.trim_matches('/')).replace("//", "/").trim_end_matches('/').to_string(),
            authorization: write_key.map(|k| format!("Basic {}", base64(format!("{k}:").as_bytes()))),
        })
    }

    /// Function Coverage for the given filters (`scenario`, `step`, `request_key`...).
    pub async fn coverage(&self, filters: &[(&str, &str)]) -> Result<Coverage> {
        let query = filters
            .iter()
            .map(|(k, v)| format!("{k}={}", url_encode(v)))
            .collect::<Vec<_>>()
            .join("&");
        let path = format!("{}/v1/coverage?{query}", self.base);
        let body = tokio::time::timeout(Duration::from_secs(10), self.get(&path))
            .await
            .map_err(|_| anyhow!("rat did not answer in 10 s"))??;
        Coverage::from_rat(&body)
    }

    async fn get(&self, path: &str) -> Result<String> {
        let mut stream = TcpStream::connect((self.host.as_str(), self.port))
            .await
            .with_context(|| format!("cannot reach rat at {}:{}", self.host, self.port))?;
        let auth = self.authorization.as_ref().map(|a| format!("Authorization: {a}\r\n")).unwrap_or_default();
        let request = format!(
            "GET {path} HTTP/1.1\r\nHost: {}:{}\r\n{auth}Accept: application/json\r\nConnection: close\r\n\r\n",
            self.host, self.port
        );
        stream.write_all(request.as_bytes()).await?;
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).await?;
        parse_response(&raw)
    }
}

/// Status line, headers, then the body (plain or chunked).
fn parse_response(raw: &[u8]) -> Result<String> {
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| anyhow!("rat sent an incomplete reply"))?;
    let head = String::from_utf8_lossy(&raw[..split]).to_string();
    let body = &raw[split + 4..];
    let status: u16 = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| anyhow!("rat sent a malformed status line"))?;
    let chunked = head.lines().any(|l| {
        let l = l.to_ascii_lowercase();
        l.starts_with("transfer-encoding:") && l.contains("chunked")
    });
    let body = if chunked { dechunk(body)? } else { body.to_vec() };
    let text = String::from_utf8_lossy(&body).to_string();
    match status {
        200 => Ok(text),
        401 | 403 => bail!("rat refused the request ({status}): set `write_key_env` under [mapping] to the name of the variable holding rat's write key"),
        _ => bail!("rat answered {status}: {}", text.chars().take(200).collect::<String>()),
    }
}

fn dechunk(mut body: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let eol = body
            .windows(2)
            .position(|w| w == b"\r\n")
            .ok_or_else(|| anyhow!("bad chunked reply from rat"))?;
        let size = std::str::from_utf8(&body[..eol])?.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size, 16).context("bad chunk size from rat")?;
        body = &body[eol + 2..];
        if size == 0 {
            return Ok(out);
        }
        if body.len() < size {
            bail!("truncated chunked reply from rat");
        }
        out.extend_from_slice(&body[..size]);
        body = body.get(size + 2..).unwrap_or(&[]);
    }
}

fn url_encode(v: &str) -> String {
    let mut out = String::new();
    for b in v.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= c.len() {
                out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Where Function Coverage for one Step comes from: the Request Key the
/// Sensors built from the Step's baggage, or just Scenario and Step.
pub fn step_filters(keys: &[String], run_id: &str, scenario_id: &str, step: usize) -> Vec<(String, String)> {
    let value = |k: &str| match k {
        BAGGAGE_RUN => Some(run_id.to_string()),
        BAGGAGE_SCENARIO => Some(scenario_id.to_string()),
        BAGGAGE_STEP => Some(step.to_string()),
        _ => None,
    };
    let entries: Vec<String> = keys.iter().filter_map(|k| value(k).map(|v| format!("{k}={v}"))).collect();
    if keys.iter().any(|k| k == BAGGAGE_RUN) {
        vec![("request_key".into(), entries.join(","))]
    } else {
        vec![("scenario".into(), scenario_id.to_string()), ("step".into(), step.to_string())]
    }
}

/// Reads each executed Step's Function Coverage from rat. Steps that report
/// nothing are asked again once after `settle_ms`, since Sensors may still be
/// delivering.
pub async fn collect(
    rat: &RatClient,
    config: &MappingConfig,
    run_id: &str,
    outcomes: &[ScenarioOutcome],
) -> Result<HashMap<(String, usize), Coverage>> {
    let mut found: HashMap<(String, usize), Coverage> = HashMap::new();
    let mut wanted: Vec<(String, usize)> = Vec::new();
    for o in outcomes {
        for (i, s) in o.steps.iter().enumerate() {
            if s.status != StepStatus::Skipped && s.traceparent.is_some() {
                wanted.push((o.scenario.id.clone(), i));
            }
        }
    }
    let mut empty = Vec::new();
    for key in &wanted {
        let cov = ask(rat, config, run_id, key).await?;
        if cov.is_empty() {
            empty.push(key.clone());
        }
        found.insert(key.clone(), cov);
    }
    if !empty.is_empty() && config.settle_ms > 0 {
        tokio::time::sleep(Duration::from_millis(config.settle_ms)).await;
        for key in empty {
            let cov = ask(rat, config, run_id, &key).await?;
            found.insert(key, cov);
        }
    }
    Ok(found)
}

async fn ask(rat: &RatClient, config: &MappingConfig, run_id: &str, key: &(String, usize)) -> Result<Coverage> {
    let filters = step_filters(&config.keys, run_id, &key.0, key.1);
    let filters: Vec<(&str, &str)> = filters.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    rat.coverage(&filters).await
}

// ---- map.json ----

#[derive(Debug, Clone, Serialize)]
pub struct Map {
    pub version: u32,
    pub run: String,
    /// Always 1: Function Coverage per request is exact only when measured requests do not overlap.
    pub workers: usize,
    pub scenarios: Vec<ScenarioMap>,
    /// Screens and Screen States, the nodes of the Experience Map.
    pub nodes: Vec<Node>,
    /// Step transitions between them.
    pub edges: Vec<Edge>,
    pub totals: BTreeMap<String, ServiceTotals>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScenarioMap {
    pub id: String,
    pub name: String,
    pub feature: String,
    pub status: StepStatus,
    pub steps: Vec<StepMap>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StepMap {
    pub index: usize,
    pub text: String,
    pub status: StepStatus,
    /// Node ids of the Screens this Step reached.
    pub screens: Vec<String>,
    pub services: BTreeMap<String, ServiceTotals>,
    pub coverage: Coverage,
}

#[derive(Debug, Clone, Serialize)]
pub struct Node {
    /// `Screen` or `Screen · State`.
    pub id: String,
    pub screen: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    /// `scenario-id:step` of each Step that reached it.
    pub reached_by: Vec<String>,
    /// What the Steps that led here (back to the previous Screen) covered, merged.
    pub services: BTreeMap<String, ServiceTotals>,
    pub coverage: Coverage,
}

#[derive(Debug, Clone, Serialize)]
pub struct Edge {
    /// `None` for the first Screen of a Scenario.
    pub from: Option<String>,
    pub to: String,
    pub traversals: Vec<Traversal>,
    pub services: BTreeMap<String, ServiceTotals>,
    pub coverage: Coverage,
}

#[derive(Debug, Clone, Serialize)]
pub struct Traversal {
    pub scenario: String,
    /// The Steps between the two Screens, the last one reaching `to`.
    pub steps: Vec<usize>,
}

pub fn node_id(screen: &str, state: Option<&str>) -> String {
    match state {
        Some(s) => format!("{screen} · {s}"),
        None => screen.to_string(),
    }
}

pub fn build(
    run_id: &str,
    outcomes: &[ScenarioOutcome],
    screens: &[ScreenRecord],
    coverage: &HashMap<(String, usize), Coverage>,
) -> Map {
    let mut nodes: BTreeMap<String, Node> = BTreeMap::new();
    let mut edges: BTreeMap<(Option<String>, String), Edge> = BTreeMap::new();
    let mut scenarios = Vec::new();
    let mut total = Coverage::default();

    for o in outcomes {
        let id = &o.scenario.id;
        let mut steps = Vec::new();
        let mut prev: Option<String> = None;
        let mut pending: Vec<usize> = Vec::new();
        let mut pending_cov = Coverage::default();
        for (i, s) in o.steps.iter().enumerate() {
            let cov = coverage.get(&(id.clone(), i)).cloned().unwrap_or_default();
            total.merge(&cov);
            pending.push(i);
            pending_cov.merge(&cov);
            let reached: Vec<String> = screens
                .iter()
                .filter(|r| r.scenario_id == *id && r.step == i)
                .map(|r| node_id(&r.screen, r.state.as_deref()))
                .collect();
            for (k, r) in screens.iter().filter(|r| r.scenario_id == *id && r.step == i).enumerate() {
                let to = node_id(&r.screen, r.state.as_deref());
                let node = nodes.entry(to.clone()).or_insert_with(|| Node {
                    id: to.clone(),
                    screen: r.screen.clone(),
                    state: r.state.clone(),
                    reached_by: Vec::new(),
                    services: BTreeMap::new(),
                    coverage: Coverage::default(),
                });
                node.reached_by.push(format!("{id}:{i}"));
                node.coverage.merge(&pending_cov);
                let edge = edges.entry((prev.clone(), to.clone())).or_insert_with(|| Edge {
                    from: prev.clone(),
                    to: to.clone(),
                    traversals: Vec::new(),
                    services: BTreeMap::new(),
                    coverage: Coverage::default(),
                });
                edge.traversals.push(Traversal {
                    scenario: id.clone(),
                    steps: if k == 0 { pending.clone() } else { Vec::new() },
                });
                edge.coverage.merge(&pending_cov);
                prev = Some(to);
                if k == 0 {
                    // A second Screen declared by the same Step is a plain transition.
                    pending.clear();
                    pending_cov = Coverage::default();
                }
            }
            steps.push(StepMap {
                index: i,
                text: format!("{}{}", s.step.keyword, s.step.text),
                status: s.status,
                screens: reached,
                services: cov.summary(),
                coverage: cov,
            });
        }
        scenarios.push(ScenarioMap {
            id: id.clone(),
            name: o.scenario.name.clone(),
            feature: o.scenario.feature.clone(),
            status: o.status(),
            steps,
        });
    }
    let nodes: Vec<Node> = nodes
        .into_values()
        .map(|mut n| {
            n.services = n.coverage.summary();
            n
        })
        .collect();
    let edges: Vec<Edge> = edges
        .into_values()
        .map(|mut e| {
            e.services = e.coverage.summary();
            e
        })
        .collect();
    Map { version: 1, run: run_id.to_string(), workers: 1, scenarios, nodes, edges, totals: total.summary() }
}

impl Map {
    /// Steps that ran but whose requests left no coverage (no request, or no Sensor).
    pub fn uncovered_steps(&self) -> usize {
        self.scenarios
            .iter()
            .flat_map(|s| &s.steps)
            .filter(|s| s.status != StepStatus::Skipped && s.coverage.is_empty())
            .count()
    }

    pub fn summary(&self) -> String {
        let steps: usize = self.scenarios.iter().map(|s| s.steps.len()).sum();
        let services: BTreeSet<&String> = self.totals.keys().collect();
        let mut out = format!(
            "Map: {} Screens, {} transitions, {steps} Steps",
            self.nodes.len(),
            self.edges.len()
        );
        for s in services {
            let t = &self.totals[s];
            out.push_str(&format!("\n  {s}: {} functions in {} files", t.functions, t.files));
            if t.whole_files > 0 {
                out.push_str(&format!(" ({} reported whole, without functions)", t.whole_files));
            }
        }
        if self.totals.is_empty() {
            out.push_str("\n  no Function Coverage found in rat: are the Sensors running (STALKER_COVERAGE=1) and keyed by hunt.run, hunt.scenario, hunt.step?");
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::StepStatus;
    use crate::suite::{ScenarioRun, StepKind, StepRun};

    fn step(text: &str) -> StepRun {
        StepRun { keyword: "When ".into(), ty: StepKind::When, text: text.into(), doc_string: None, table: None, line: 1 }
    }

    fn outcome(id: &str, steps: &[&str]) -> ScenarioOutcome {
        let scenario = ScenarioRun {
            id: id.into(),
            feature: "f".into(),
            name: "n".into(),
            tags: vec![],
            line: 1,
            scenario_line: 1,
            steps: steps.iter().map(|s| step(s)).collect(),
        };
        ScenarioOutcome {
            steps: scenario
                .steps
                .iter()
                .map(|s| crate::runner::StepOutcome {
                    step: s.clone(),
                    traceparent: Some("tp".into()),
                    status: StepStatus::Passed,
                    error: None,
                    started_ms: 0,
                    duration_ms: 0.0,
                    candidates: vec![],
                    definition: None,
                    arguments: vec![],
                    value: None,
                })
                .collect(),
            scenario,
            trace_id: "t".into(),
            logs: vec![],
            started_ms: 0,
            duration_ms: 0.0,
            worker: 0,
        }
    }

    fn cov(service: &str, file: &str, name: &str, count: f64) -> Coverage {
        let mut c = Coverage::default();
        c.0.entry(service.into()).or_default().insert(
            file.into(),
            FileCoverage {
                granularity: Some("function".into()),
                functions: vec![FunctionCov { name: name.into(), line: Some(1), column: Some(1), end_line: None, end_column: None, count }],
            },
        );
        c
    }

    fn screen(scenario: &str, step: usize, name: &str, state: Option<&str>) -> ScreenRecord {
        ScreenRecord { scenario_id: scenario.into(), step, screen: name.into(), state: state.map(Into::into), screenshot: None, outcome: None }
    }

    #[test]
    fn parses_rat_reply() {
        let body = r#"{"files":[{"service":"api","file":"src/pay.rs","granularity":"function","functions":[{"name":"pay","line":10,"column":1,"endLine":20,"endColumn":2,"count":3}]},{"service":"web","file":"a.js","granularity":"script","functions":[]}]}"#;
        let c = Coverage::from_rat(body).unwrap();
        assert_eq!(c.function_count("api"), 1);
        assert_eq!(c.0["web"]["a.js"].granularity.as_deref(), Some("script"));
    }

    #[test]
    fn merge_sums_counts_of_the_same_function() {
        let mut a = cov("api", "x.rs", "f", 1.0);
        a.merge(&cov("api", "x.rs", "f", 2.0));
        a.merge(&cov("api", "x.rs", "g", 1.0));
        assert_eq!(a.0["api"]["x.rs"].functions.len(), 2);
        assert_eq!(a.0["api"]["x.rs"].functions[0].count, 3.0);
    }

    #[test]
    fn chunked_and_plain_bodies() {
        let plain = b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\n{}";
        assert_eq!(parse_response(plain).unwrap(), "{}");
        let chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\n{\"a\r\n3\r\n\":1\r\n1\r\n}\r\n0\r\n\r\n";
        assert_eq!(parse_response(chunked).unwrap(), "{\"a\":1}");
        let denied = b"HTTP/1.1 401 Unauthorized\r\n\r\nno";
        assert!(parse_response(denied).unwrap_err().to_string().contains("write_key_env"));
    }

    #[test]
    fn filters_use_the_request_key_when_it_has_the_run() {
        let f = step_filters(&default_keys(), "r1", "a.feature:3", 2);
        assert_eq!(f, vec![("request_key".to_string(), "hunt.run=r1,hunt.scenario=a.feature:3,hunt.step=2".to_string())]);
        let f = step_filters(&["hunt.scenario".into(), "hunt.step".into()], "r1", "a.feature:3", 2);
        assert_eq!(f[0].0, "scenario");
        assert_eq!(url_encode("a b:1"), "a%20b%3A1");
        assert_eq!(base64(b"key:"), "a2V5Og==");
    }

    #[test]
    fn builds_nodes_edges_and_annotates_them() {
        let o = outcome("a.feature:1", &["I sign up", "I see home", "I upgrade", "I see pro"]);
        let screens = vec![
            screen("a.feature:1", 1, "Home", None),
            screen("a.feature:1", 3, "Account", Some("pro")),
        ];
        let mut c = HashMap::new();
        c.insert(("a.feature:1".to_string(), 0), cov("api", "src/a.rs", "sign_up", 1.0));
        c.insert(("a.feature:1".to_string(), 2), cov("api", "src/a.rs", "upgrade", 1.0));
        c.insert(("a.feature:1".to_string(), 3), cov("web", "web.ts", "render", 1.0));
        let m = build("r1", &[o], &screens, &c);
        assert_eq!(m.nodes.len(), 2);
        assert_eq!(m.edges.len(), 2);
        let first = m.edges.iter().find(|e| e.from.is_none()).unwrap();
        assert_eq!(first.to, "Home");
        assert_eq!(first.traversals[0].steps, vec![0, 1]);
        assert_eq!(first.services["api"].functions, 1);
        let second = m.edges.iter().find(|e| e.to == "Account · pro").unwrap();
        assert_eq!(second.from.as_deref(), Some("Home"));
        assert_eq!(second.traversals[0].steps, vec![2, 3]);
        assert_eq!(second.services["api"].functions, 1);
        assert_eq!(second.services["web"].functions, 1);
        assert_eq!(m.totals["api"].functions, 2);
        assert_eq!(m.uncovered_steps(), 1);
        assert!(m.summary().contains("2 Screens"));
    }
}
