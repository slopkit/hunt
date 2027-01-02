//! W3C trace context for Steps.
//!
//! Every Scenario run gets one trace id and every Step a fresh span id, so
//! whatever a Step does in the product (browser or HTTP) can be traced back to
//! it. `baggage` carries the Scenario and Step: Decoy scopes Stubs with it and
//! Stalker files Function Coverage under it.

use serde::Serialize;

pub const BAGGAGE_RUN: &str = "hunt.run";
pub const BAGGAGE_SCENARIO: &str = "hunt.scenario";
pub const BAGGAGE_STEP: &str = "hunt.step";
/// The Scenario run's trace id. Fixed length, so a substring match on it
/// cannot confuse two Scenarios (unlike `hunt.scenario`, where `x:1` is a
/// prefix of `x:12`). Stubs are scoped by this entry.
pub const BAGGAGE_TRACE: &str = "hunt.trace";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StepTrace {
    pub trace_id: String,
    pub span_id: String,
    pub traceparent: String,
    pub baggage: String,
}

pub fn random_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf).expect("OS random source");
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

/// A new 16-byte trace id for one Scenario run.
pub fn new_trace_id() -> String {
    random_hex(16)
}

/// For the hooks that run before the first Step: as a Step's, without `hunt.step`.
pub fn before(run_id: &str, trace_id: &str, scenario_id: &str) -> StepTrace {
    let first = step(run_id, trace_id, scenario_id, 0);
    let baggage = first
        .baggage
        .rsplit_once(',')
        .map(|(rest, _)| rest.to_string())
        .unwrap_or_default();
    StepTrace { baggage, ..first }
}

/// Trace context for Step `index` of Scenario `scenario_id` in run `run_id`.
pub fn step(run_id: &str, trace_id: &str, scenario_id: &str, index: usize) -> StepTrace {
    let span_id = random_hex(8);
    StepTrace {
        traceparent: format!("00-{trace_id}-{span_id}-01"),
        baggage: format!(
            "{BAGGAGE_RUN}={},{BAGGAGE_TRACE}={trace_id},{BAGGAGE_SCENARIO}={},{BAGGAGE_STEP}={index}",
            encode(run_id),
            encode(scenario_id)
        ),
        trace_id: trace_id.to_string(),
        span_id,
    }
}

/// Percent-encodes a baggage value (W3C baggage allows only a subset of
/// printable ASCII unencoded).
fn encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        let keep = b.is_ascii_alphanumeric() || b"-_.~/:@".contains(&b);
        if keep {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_w3c_headers() {
        let trace = new_trace_id();
        let t = step("run1", &trace, "features/a b.feature:12", 3);
        assert_eq!(t.trace_id.len(), 32);
        assert_eq!(t.span_id.len(), 16);
        assert_eq!(t.traceparent, format!("00-{trace}-{}-01", t.span_id));
        assert_eq!(
            t.baggage,
            format!(
                "hunt.run=run1,hunt.trace={trace},hunt.scenario=features/a%20b.feature:12,hunt.step=3"
            )
        );
        let hooks = before("run1", &trace, "features/a b.feature:12").baggage;
        assert_eq!(
            hooks,
            format!("hunt.run=run1,hunt.trace={trace},hunt.scenario=features/a%20b.feature:12")
        );
    }
}
