//! Running Scenarios through a Step Host.
//!
//! v0: one Step Host, Scenarios one after another. Parallel workers come with
//! H3 in the stack plan.

use std::time::{Duration, Instant};

use anyhow::Result;
use serde::Serialize;
use serde_json::json;

use crate::host::StepHost;
use crate::services::HuntServices;
use crate::protocol::{StepError, StepResult, StepStatus};
use crate::suite::{ScenarioRun, StepRun};
use crate::trace;

#[derive(Debug, Clone, Serialize)]
pub struct ScenarioOutcome {
    pub scenario: ScenarioRun,
    pub trace_id: String,
    pub steps: Vec<StepOutcome>,
    pub duration_ms: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct StepOutcome {
    pub step: StepRun,
    /// The `traceparent` the Step's requests carried.
    pub traceparent: Option<String>,
    pub status: StepStatus,
    pub error: Option<StepError>,
    pub duration_ms: f64,
    pub candidates: Vec<String>,
}

impl ScenarioOutcome {
    pub fn status(&self) -> StepStatus {
        let worst = |s: StepStatus| self.steps.iter().any(|o| o.status == s);
        if worst(StepStatus::Failed) {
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
) -> Result<ScenarioOutcome> {
    let started = Instant::now();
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
                duration_ms: 0.0,
                candidates: Vec::new(),
            });
            continue;
        }
        let step_trace = trace::step(run_id, &trace_id, &scenario.id, index);
        services.step_started(&scenario.id, index, &trace_id, &step_trace).await;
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
                    duration_ms: r.duration_ms,
                    candidates: r.candidates,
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
                duration_ms: 0.0,
                candidates: Vec::new(),
            },
        };
        blocked = outcome.status != StepStatus::Passed;
        steps.push(outcome);
    }

    let end = host
        .request(
            "scenario.end",
            json!({ "id": scenario.id }),
            step_timeout,
        )
        .await;
    if let Err(e) = end {
        eprintln!("hunt: scenario.end failed for {}: {e}", scenario.id);
    }
    services.scenario_ended(&scenario.id).await;

    Ok(ScenarioOutcome {
        scenario: scenario.clone(),
        trace_id,
        steps,
        duration_ms: started.elapsed().as_secs_f64() * 1000.0,
    })
}
