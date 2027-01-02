//! Running Scenarios through Step Hosts.
//!
//! [`run_scenario`] runs one Scenario on one Step Host. [`run_all`] schedules
//! many Scenarios over several workers, each with its own Step Host process.
//! A Scenario tagged `@controlled` holds the whole Environment (it shifts the
//! clock, say), so it runs alone: no other Scenario runs while it does.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Result, anyhow};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::{Mutex, RwLock, mpsc};

use crate::host::StepHost;
use crate::protocol::{MatchArgument, StepError, StepResult, StepStatus};
use crate::services::HuntServices;
use crate::suite::{ScenarioRun, StepRun};
use crate::trace;

/// The tag (without `@`) of Scenarios that must run alone.
pub const CONTROLLED_TAG: &str = "controlled";

pub fn is_controlled(scenario: &ScenarioRun) -> bool {
    scenario.tags.iter().any(|t| t == CONTROLLED_TAG)
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Knobs for one run of a Scenario.
#[derive(Debug, Clone, Copy, Default)]
pub struct RunOptions {
    /// Ask the Step Host for each Step's return value (Explorations).
    pub capture_values: bool,
}

/// A line a Step logged with `ctx.log`.
#[derive(Debug, Clone, Serialize)]
pub struct LogLine {
    pub step: usize,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScenarioOutcome {
    pub scenario: ScenarioRun,
    pub trace_id: String,
    pub steps: Vec<StepOutcome>,
    /// What an `After` hook threw when there is no Step to carry it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hook_error: Option<StepError>,
    pub logs: Vec<LogLine>,
    /// Wall-clock start, in milliseconds since the Unix epoch.
    pub started_ms: u64,
    pub duration_ms: f64,
    /// Which worker (0-based) ran it.
    pub worker: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct StepOutcome {
    pub step: StepRun,
    /// The `traceparent` the Step's requests carried.
    pub traceparent: Option<String>,
    pub status: StepStatus,
    pub error: Option<StepError>,
    pub started_ms: u64,
    pub duration_ms: f64,
    pub candidates: Vec<String>,
    /// Index of the matching definition in the Step Host's list.
    pub definition: Option<usize>,
    pub arguments: Vec<MatchArgument>,
    /// What the Step returned (only when asked for).
    pub value: Option<Value>,
}

impl ScenarioOutcome {
    pub fn status(&self) -> StepStatus {
        let worst = |s: StepStatus| self.steps.iter().any(|o| o.status == s);
        if self.hook_error.is_some() || worst(StepStatus::Failed) {
            StepStatus::Failed
        } else if worst(StepStatus::Ambiguous) {
            StepStatus::Ambiguous
        } else if worst(StepStatus::Undefined) {
            StepStatus::Undefined
        } else {
            StepStatus::Passed
        }
    }
}

pub async fn run_scenario(
    host: &StepHost,
    services: &HuntServices,
    run_id: &str,
    scenario: &ScenarioRun,
    step_timeout: Duration,
    options: RunOptions,
) -> Result<ScenarioOutcome> {
    let started = Instant::now();
    let started_ms = now_ms();
    let trace_id = trace::new_trace_id();
    services.scenario_started(scenario).await;
    host.request(
        "scenario.start",
        json!({
            "id": scenario.id,
            "feature": scenario.feature,
            "name": scenario.name,
            "tags": scenario.tags,
            "runId": run_id,
            "traceId": trace_id,
            "trace": trace::before(run_id, &trace_id, &scenario.id),
        }),
        step_timeout,
    )
    .await?;

    let mut steps = Vec::with_capacity(scenario.steps.len());
    let mut blocked = false;
    for (index, step) in scenario.steps.iter().enumerate() {
        if blocked {
            steps.push(StepOutcome {
                step: step.clone(),
                traceparent: None,
                status: StepStatus::Skipped,
                error: None,
                started_ms: now_ms(),
                duration_ms: 0.0,
                candidates: Vec::new(),
                definition: None,
                arguments: Vec::new(),
                value: None,
            });
            continue;
        }
        let step_trace = trace::step(run_id, &trace_id, &scenario.id, index);
        services.step_started(&scenario.id, index, &trace_id, &step_trace).await;
        let step_started_ms = now_ms();
        let outcome = match host
            .request(
                "step.run",
                json!({
                    "scenarioId": scenario.id,
                    "index": index,
                    "keyword": step.keyword,
                    "type": step.ty,
                    "text": step.text,
                    "docString": step.doc_string,
                    "table": step.table,
                    "trace": step_trace,
                    "captureValue": options.capture_values,
                }),
                step_timeout,
            )
            .await
        {
            Ok(value) => {
                let r: StepResult = serde_json::from_value(value)?;
                StepOutcome {
                    step: step.clone(),
                    traceparent: Some(step_trace.traceparent.clone()),
                    status: r.status,
                    error: r.error,
                    started_ms: step_started_ms,
                    duration_ms: r.duration_ms,
                    candidates: r.candidates,
                    definition: r.definition,
                    arguments: r.arguments,
                    value: r.value,
                }
            }
            Err(e) => StepOutcome {
                step: step.clone(),
                traceparent: Some(step_trace.traceparent.clone()),
                status: StepStatus::Failed,
                error: Some(StepError {
                    message: e.to_string(),
                    stack: None,
                }),
                started_ms: step_started_ms,
                duration_ms: 0.0,
                candidates: Vec::new(),
                definition: None,
                arguments: Vec::new(),
                value: None,
            },
        };
        blocked = outcome.status != StepStatus::Passed;
        if outcome.status == StepStatus::Failed {
            services.failed(&scenario.id).await;
        }
        steps.push(outcome);
    }

    let end = host
        .request(
            "scenario.end",
            json!({ "id": scenario.id }),
            step_timeout,
        )
        .await;
    let mut hook_error = None;
    if let Err(e) = end {
        if !blocked {
            services.failed(&scenario.id).await;
        }
        hook_error = fail_last(&mut steps, &scenario.id, &e.to_string());
    }
    services.scenario_ended(&scenario.id).await;

    Ok(ScenarioOutcome {
        scenario: scenario.clone(),
        trace_id,
        steps,
        hook_error,
        logs: services.take_logs(&scenario.id),
        started_ms,
        duration_ms: started.elapsed().as_secs_f64() * 1000.0,
        worker: 0,
    })
}

/// An `After` hook that fails, fails its Scenario. Reports know Steps only, so
/// the last Step carries it, unless the Scenario failed already. The error comes
/// back when there is no Step at all.
fn fail_last(steps: &mut [StepOutcome], scenario: &str, why: &str) -> Option<StepError> {
    let error = StepError {
        message: format!("After hook: {why}"),
        stack: None,
    };
    match steps.last_mut() {
        None => return Some(error),
        Some(last) if last.status == StepStatus::Passed => {
            last.status = StepStatus::Failed;
            last.error = Some(error);
        }
        Some(_) => eprintln!("hunt: an After hook failed for {scenario}: {why}"),
    }
    None
}

enum Gate {
    Shared(#[allow(dead_code)] tokio::sync::OwnedRwLockReadGuard<()>),
    Alone(#[allow(dead_code)] tokio::sync::OwnedRwLockWriteGuard<()>),
}

/// Runs `scenarios` over `hosts` (one worker per Step Host). Scenarios start
/// in order. A `@controlled` Scenario waits for the running ones to finish
/// and blocks the others until it is done. `on_done` gets each outcome as it
/// finishes, with the Scenario's index in `scenarios`; the returned outcomes
/// are in `scenarios` order.
pub async fn run_all(
    hosts: Vec<StepHost>,
    services: Arc<HuntServices>,
    run_id: &str,
    scenarios: Vec<ScenarioRun>,
    step_timeout: Duration,
    options: RunOptions,
    mut on_done: impl FnMut(usize, &ScenarioOutcome),
) -> Result<(Vec<ScenarioOutcome>, Vec<StepHost>)> {
    let total = scenarios.len();
    let queue = Arc::new(Mutex::new(
        scenarios.into_iter().enumerate().collect::<VecDeque<_>>(),
    ));
    let gate = Arc::new(RwLock::new(()));
    let (tx, mut rx) = mpsc::unbounded_channel::<(usize, Result<ScenarioOutcome>)>();
    let mut tasks = tokio::task::JoinSet::new();
    for (worker, host) in hosts.into_iter().enumerate() {
        let (queue, gate, tx, services) = (queue.clone(), gate.clone(), tx.clone(), services.clone());
        let run_id = run_id.to_string();
        tasks.spawn(async move {
            loop {
                // Taking the next Scenario and its place at the gate happen
                // together, so Scenarios start in order.
                let (index, scenario, _gate) = {
                    let mut q = queue.lock().await;
                    let Some((index, scenario)) = q.pop_front() else { break };
                    let guard = if is_controlled(&scenario) {
                        Gate::Alone(gate.clone().write_owned().await)
                    } else {
                        Gate::Shared(gate.clone().read_owned().await)
                    };
                    (index, scenario, guard)
                };
                let result =
                    run_scenario(&host, &services, &run_id, &scenario, step_timeout, options).await;
                let result = result.map(|mut o| {
                    o.worker = worker;
                    o
                });
                let failed = result.is_err();
                let _ = tx.send((index, result));
                if failed {
                    break;
                }
            }
            host
        });
    }
    drop(tx);

    let mut outcomes: Vec<Option<ScenarioOutcome>> = (0..total).map(|_| None).collect();
    let mut error = None;
    while let Some((index, result)) = rx.recv().await {
        match result {
            Ok(outcome) => {
                on_done(index, &outcome);
                outcomes[index] = Some(outcome);
            }
            Err(e) => {
                error.get_or_insert(e);
                queue.lock().await.clear();
            }
        }
    }
    let mut hosts = Vec::new();
    while let Some(joined) = tasks.join_next().await {
        hosts.push(joined.map_err(|e| anyhow!("worker panicked: {e}"))?);
    }
    if let Some(e) = error {
        return Err(e);
    }
    let outcomes = outcomes
        .into_iter()
        .map(|o| o.ok_or_else(|| anyhow!("a Scenario was not run")))
        .collect::<Result<Vec<_>>>()?;
    Ok((outcomes, hosts))
}
