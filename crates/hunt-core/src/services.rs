//! The core services a Step Host can call during a run.

use serde_json::Value;

use crate::browser::AgentBrowser;
use crate::host::CoreServices;
use crate::protocol::RpcError;
use crate::trace::StepTrace;

pub struct HuntServices {
    pub browser: AgentBrowser,
}

impl HuntServices {
    pub async fn step_started(&self, scenario_id: &str, trace_id: &str, trace: &StepTrace) {
        self.browser.step_started(scenario_id, trace_id, trace).await;
    }

    pub async fn scenario_ended(&self, scenario_id: &str) {
        self.browser.scenario_ended(scenario_id).await;
    }
}

impl CoreServices for HuntServices {
    async fn handle(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        if method.starts_with("browser.") {
            return self.browser.handle(method, params).await;
        }
        crate::host::BasicServices.handle(method, params).await
    }
}
