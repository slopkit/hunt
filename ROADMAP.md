# SlopKit Hunt: Roadmap

These features are deliberately left out of v1. The words used here are defined in [CONTEXT.md](CONTEXT.md).

## Future

### Automatic data and accessibility discovery for Snapshots
In v1, Hunt only takes screenshots automatically. Data Snapshots are written by hand: a Step has to ask for one explicitly. With discovery, Hunt would read each Screen's visible data and accessibility tree on its own and propose them as data Snapshots. A human would then accept a proposal into the Baseline or reject it.

### More Browser Adapters
v1 ships one Browser Adapter, agent-browser, and uses whatever it supports. Candidates for later: Playwright (video, tracing, browser clock, WebKit), WebDriver BiDi (Firefox, Selenium Grid and cloud grids) and raw CDP. When Adapters with different capabilities exist, each one will declare what it supports, and Scenarios will be matched to them.

### More Clock Drivers
v1 ships two Clock Drivers: ptrace vDSO patching, and a time-setting Step that the product implements. Candidates for later:
- libfaketime (LD_PRELOAD), for environments where ptrace is not allowed.
- VM clock (shifting the guest's real-time clock), for Controlled Environments that run as VMs.
- A first-class clock override built into the product, which would make per-Scenario Clock Shifts possible on Observed Environments.

### Load testing
v1 tests performance without generating load: Web Vitals and timings compared against the Baseline. Load comes only from running Scenarios in parallel. Dedicated load profiles (virtual users, ramp-up, thresholds) are deferred.

## Non-goals
These are out of scope, not just postponed:
- Native mobile apps. Mobile web is covered through the browser.
- Security testing and fuzzing.
- Contract testing between the product's own services.
