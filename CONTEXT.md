# SlopKit Hunt

Hunt runs end-to-end tests against a deployed, running product and turns the runs into an Experience Map for product and design.

## Language

### Suite

**Feature**:
A user-facing capability of the product, described by the Scenarios that prove it.
_Avoid_: epic, area, module

**Scenario**:
A named, saved example of one behavior of a Feature, written as Given/When/Then Steps.
_Avoid_: test case, flow, journey

**Step**:
One reusable, parameterized Given, When or Then line, backed by a browser and/or HTTP action or assertion.
_Avoid_: action, keyword, command

**Step Host**:
The process, running in whatever JavaScript runtime the product team chooses, where a product's Step definitions run on Hunt's behalf.
_Avoid_: step runner, plugin process

**Worker**:
One of the parallel lanes of a run. Each Worker has its own Step Host and runs one Scenario at a time.
_Avoid_: thread, runner, agent

**Controlled Scenario**:
A Scenario tagged `@controlled` because it holds the whole Environment, for example by shifting the clock. It runs alone: no other Scenario runs while it does.
_Avoid_: exclusive Scenario, serial Scenario

### Browser

**Browser Adapter**:
The way Hunt drives a browser engine behind its own browser API. A Step can reach past the API to the engine itself, but then it only works with that Adapter.
_Avoid_: driver, engine, runner

**Browser Host**:
Where the browser actually runs (local, in a container, or a remote grid or cloud), set independently of the Browser Adapter.
_Avoid_: grid, provider, browser location

### Environments

**Environment**:
A deployed instance of the product under test (staging, production, a dedicated e2e setup), provisioned outside Hunt.
_Avoid_: target, stage, SUT

**Observed Environment**:
An Environment Hunt can only reach from the outside, through a browser and HTTP.
_Avoid_: black-box env, read-only env

**Controlled Environment**:
An Environment that cooperates with Hunt, allowing Stubs and Clock Shifts on top of what an Observed Environment allows.
_Avoid_: instrumented env, managed env

**Reference Environment**:
The one Environment per product whose runs may update Snapshots. Runs on other Environments are compared against the Baseline but cannot change it.
_Avoid_: golden env, baseline env

### Time

**Clock Shift**:
A forward jump or freeze of the wall-clock time seen by every part of a Controlled Environment at once: servers, databases, browsers and Stubs. A target can opt in to shifting its monotonic clocks too. A Clock Shift holds the Environment exclusively until it is reset.
_Avoid_: time travel, time warp, fake time

**Clock Driver**:
One configurable way of applying a Clock Shift to part of an Environment, for example patching processes on a node, or a product-provided Step that sets the product's time.
_Avoid_: time backend, clock plugin

### Command-line programs

**Tape**:
A VHS script that types commands into a real shell, with Hunt's expectations on each command's output and exit status. Tapes are the command-line counterpart of Scenarios; a Step can play one.
_Avoid_: script, cassette, CLI test

**Recording**:
The asciicast of one Tape run: the shell's real terminal output with every command marked, replayable in asciinema. VHS renders the videos alongside it.
_Avoid_: screencast, video, log

**Aligned Comparison**:
Two Recordings of the same Tape played side by side, re-timed so each command pair starts and ends at the same moment, with the places where their output or exit status differs marked.
_Avoid_: diff video, side-by-side, A/B recording

### Third parties

**Stub**:
A stand-in for a third-party service (payments, email, SMS, OAuth) in a Controlled Environment. A Scenario's Given Steps register it as Decoy rules that apply to that Scenario only.
_Avoid_: mock, fake, double, simulator

### Data

**Data Source**:
A read-only connection to a product's database that Steps query to check what a flow left behind. It works on any Environment, so it can never change data: Hunt refuses a role that has write privileges and only runs queries.
_Avoid_: database fixture, seed, test database

### Code mapping

**Mapping Run**:
A dedicated run that records which code each Step touched, so a code change can be traced to the Scenarios and Screens it affects. Scenarios that share a server run one at a time (one Worker), so the Function Coverage of one Step's requests never mixes with another's. Scenarios with servers of their own can run in parallel.
_Avoid_: coverage run, profiling run, index build

**Index**:
The latest record of which files, functions and style rules each Scenario touched, in the browser and in servers, built from Mapping Runs and kept with the main branch's runs.
_Avoid_: coverage report, mapping table

**Selection**:
The Scenarios a merge request's run executes: those the Index maps to the change, plus every `@smoke` Scenario, without those with a Result That Still Holds. When the Index cannot say, the Selection is the whole suite, and a nightly full run backstops it.
_Avoid_: test impact analysis, subset, filter

**Result That Still Holds**:
A Scenario's pass from an earlier run, when nothing that the Scenario touches changed since. It counts as if it were from this run. A failure never holds.
_Avoid_: cached result, skipped Scenario

### Output

**Function Coverage**:
The functions, grouped by file and service, that a Step executed: in servers as Stalker's Sensors record them, and in the browser as Hunt records them itself. A Mapping Run attaches it to each Step, and to the Screens and transitions those Steps lead to.
_Avoid_: coverage report, trace, profile

**Experience Map**:
A browsable atlas of a product's user-facing journeys (screens, states and the paths between them), built from recorded runs and overlaid with coverage and pass/fail.
_Avoid_: coverage report, journey map, sitemap

**Screen**:
A named place in the product's experience that a Step explicitly declares it has reached. Screens are the nodes of the Experience Map. A screenshot alone does not make a Screen.
_Avoid_: page, view, route

**Screen State**:
An optional named variant of a Screen, such as "empty", "trial expired" or "card declined". In the Experience Map, variants are grouped under their Screen, and each has its own place in the Baseline.
_Avoid_: variant, mode, state

**Exploration**:
An unsaved run of Steps with a one-off setup, put together by an agent during a working session. Its recordings can be shared, but it never changes the Experience Map or the Baseline. It can be promoted into a Scenario.
_Avoid_: ad-hoc run, scratch run, session test

**Snapshot**:
A recorded value that later runs must match: either a Screen's screenshot, captured automatically, or data from the UI, an API or a database, captured because a Step explicitly asked for it. Hunt writes a new Snapshot the first time it is seen. After that, a mismatch fails the run until someone accepts the update.
_Avoid_: golden file, fixture, recording

**Serializer**:
A user-defined rule for turning a value into its stored Snapshot form, for example by hiding IDs and timestamps that change on every run.
_Avoid_: formatter, normalizer, redactor

**Baseline**:
All of a product's Snapshots as committed on its main branch. The Experience Map is compared against it. A change to the Baseline is accepted by approving and merging the merge request that changes it.
_Avoid_: golden, reference run, approved map

**Hosted Service**:
The Hunt server a team runs for a product: it keeps the runs and the screenshots of the Baseline, builds the Experience Map from the runs on the main branch, and draws a Run Overview for each run. It never decides what the Baseline is; the main branch does.
_Avoid_: backend, cloud, dashboard

**Scenario Video**:
A video of the browser while one Scenario ran. Only the Hosted Service keeps it, for a limited time, and it is never part of the Baseline.
_Avoid_: recording (a Recording is of a Tape), screencast

**Run Overview**:
A single shareable image that sums up one run: a cell per Scenario and Tape, its numbers, its New Failures before its Known Failures, plus small before-and-after thumbnails of the Snapshots that changed. People and agents paste it into merge request descriptions or comments.
_Avoid_: report, summary card, badge

**Run Page**:
One HTML file with a run's outcome in its name: the Steps, errors and Screens of what failed, and what passed. It needs no server and loads nothing, so it can be kept beside other files, such as the Artifacts of a Pile Thread.
_Avoid_: report, summary

**New Failure**:
A Scenario or Tape that failed in a run while the latest earlier run on the main branch that ran it passed it (or no main run ran it). The branch probably caused it.
_Avoid_: regression, new bug

**Known Failure**:
A Scenario or Tape that failed in a run and in the latest earlier main run that ran it.
_Avoid_: pre-existing failure, old bug

**Flaky**:
A Scenario or Tape whose result on the main branch, with this run, flipped between passed and failed at least twice in its last 20 results.
_Avoid_: unstable, intermittent

### Sibling products

**Jetlag**:
The slopkit product that applies Clock Shifts to running processes. It is Hunt's main Clock Driver.
_Avoid_: time travel tool, clock agent

**Decoy**:
The slopkit product that intercepts a process's or Environment's DNS and HTTP(S) traffic and answers it according to rules that can be registered at runtime. Hunt's Stubs are Decoy rules.
_Avoid_: proxy, interceptor, MITM

**Stalker**:
The slopkit product that collects observability data from running software without the product team writing instrumentation code: traces, logs, metrics, continuous profiles, and which functions each request touched. It sends everything to rat for storage. In a Mapping Run its Sensors can send Function Coverage to Hunt directly.
_Avoid_: collector (rat is the collector), tracer, profiler, APM agent
