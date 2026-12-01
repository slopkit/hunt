# Clock Shift / time travel for deployed test environments: landscape and recommendation

Date: 2026-12-01. Repo metadata (stars, dates, licenses) pulled via the GitHub API on that date. Claims tagged **[unverified]** come from memory or inference and were not checked against a source.

## Requirements recap

- Offset or freeze CLOCK_REALTIME. Monotonic is wanted, but see the risk section.
- Works on static Go and Rust binaries, which means vDSO callers.
- Driven over an HTTP API: set offset, freeze, reset, query.
- Targets by k8s label or pod, or by PID or cgroup.
- Reversible without restarting the target.
- Covers newly spawned children.
- Runs on k3s, plain hosts and VMs.

## Why the obvious options fail

- Linux time namespaces (kernel 5.6+) offset only CLOCK_MONOTONIC and CLOCK_BOOTTIME, never CLOCK_REALTIME (time_namespaces(7)). The offsets must also be set before the first process joins the namespace.
- LD_PRELOAD (libfaketime) cannot affect static binaries. Go does not use libc time at all. Go's runtime resolves the vDSO `clock_gettime` symbol from AT_SYSINFO_EHDR at startup and calls it directly (from memory, **[unverified]** in detail).
- Syscall-level interception (seccomp user-notify, ptrace syscall stops, eBPF on the syscall tracepoints) never sees vDSO reads. Forcing the vDSO to fall back to a real syscall means patching it anyway.
- So the only mechanisms that cover static Go and Rust binaries on an unmodified kernel are:
  1. Patch the vDSO code in the target process, using ptrace and a trampoline.
  2. Put the target in a VM or sandbox whose clock you control.
  3. Change the clock for the whole host or VM (`date -s`, `clock_settime`).

## Candidates

### 1. Chaos Mesh TimeChaos / chaos-daemon / watchmaker

- Repo: https://github.com/chaos-mesh/chaos-mesh. Apache-2.0, Go with a C payload. About 8.0k stars. Last push 2026-12-01. Latest release v2.8.9 (2026-11-28). Actively maintained, CNCF incubating **[unverified]**.
- Mechanism (`pkg/time/`, `pkg/chaosdaemon/time_server_linux.go`):
  - It ptrace-attaches to the target and loads a tiny compiled object (`fake_clock_gettime.c`, `fake_gettimeofday.c`) into the process.
  - It rewrites the vDSO entries to jump to it. Deltas are held in extern variables (`TV_SEC_DELTA`, `TV_NSEC_DELTA`, `CLOCK_IDS_MASK`).
  - The fake function does a real syscall, then adds the delta if `1<<clk_id` is in the mask.
- Clocks:
  - Any clock id can be offset, because it is just a mask. Monotonic is therefore possible.
  - Only `clock_gettime` and `gettimeofday` are patched. **`time()` and the `vdso_time` entry are not.** I saw no patch for `time` in the source. Anything calling `time()` is not shifted.
  - Offset-only. There is no freeze. A freeze would have to be emulated by recomputing the delta continuously, which is not accurate.
- Targeting:
  - The unit is a pod container. The daemon resolves the container ID to a PID through the CRI socket (containerd or docker).
  - It injects the leader process plus children that exist at injection time (`ProcessGroupHandler`, `GetChildProcesses`).
  - **Processes spawned after injection are not covered.** See issues #3612 "time faults not work for child processes of PID 1" and #2545 "should be injected into all the process in the target PID namespace".
  - Per-thread: the vDSO page is per process, so threads are covered.
- Arm64:
  - Supported since v2.3.0 (#2634).
  - Issue #5139 (closed) reports a static Go binary on arm64 segfaulting in `runtime.nanotime` on injection, plus a Python process not shifted, on v2.8.3 and 2.7.1. amd64 was fine. Treat arm64 as fragile.
- Other open issues: #3400 "TimeChaos not skewing the time" (stale), #3467 "doesn't have effect on nginx", #3454 "failed to recover: TaskID not found".
- Standalone use:
  - `cmd/watchmaker` is a small CLI: `watchmaker --pid N --sec_delta S --nsec_delta N --clk_ids CLOCK_REALTIME,...`. It injects only.
  - On startup it prints: "Watchmaker will not support recovery function in future, please use time attack in chaosd". So it is deprecated, has no recovery, and does not look like a supported surface.
  - Chaosd (https://github.com/chaos-mesh/chaosd, Apache-2.0, about 162 stars, last push 2026-11-07) is the host-level (non-k8s) CLI and HTTP server. Its time attack reuses the same `pkg/time` package **[unverified]**.
  - `pkg/time` is importable as a Go library (Apache-2.0). That is the practical way to reuse it.
- API: CRD only (`TimeChaos`: `timeOffset`, `clockIds`, `containerNames`, selectors, `duration`). Chaos-daemon exposes gRPC (`SetTimeOffset` / `RecoverTimeOffset`) and needs a privileged DaemonSet with hostPID and a CRI socket mount. Driving it from tests means creating and deleting CRs through the kube API, which is workable but heavy. Reversal is supported by CR deletion.
- Verdict: the most proven code, but a poor product fit. No freeze, no `time()`, no children after injection, a flaky arm64 story, and it carries the whole Chaos Mesh control plane.

### 2. xmapst/watchmaker

- **Not found.** `gh repo list xmapst` shows no such repo. The GitHub API returns 404 for `xmapst/watchmaker`, and repo search for "watchmaker" turns up only unrelated projects.
- The "watchmaker" in this context is Chaos Mesh's `cmd/watchmaker` (above). Treat the xmapst attribution as unverified or wrong unless the owner supplies a link.

### 3. bkaznowski/epochd (closest to our shape)

- Repo: https://github.com/bkaznowski/epochd. MIT, Go (pure, `CGO_ENABLED=0`). **0 stars, about 30 commits, created 2026-06-21, last push 2026-11-29**, single author. Modules are tagged like `pkg/faketime/v0.8.1` (2026-11-15). Immature and bus-factor 1, but the design is clearly aimed at our use case.
- Mechanism, from the README:
  - ptrace attach, a remote `mmap` of an RWX page near the vDSO, and `E9 rel32` JMP patches on **three** vDSO functions: `clock_gettime`, `gettimeofday` and `time`.
  - The trampoline is freestanding C, committed as `trampoline.bin`, position-independent, and does a raw syscall for the real time.
  - It holds a 32-byte shared state struct (offset, mask, generation).
  - After the one-time injection, **updates are a single `process_vm_writev` of the state struct, with no ptrace stop.** That is exactly the set, freeze, advance and reset we need, and it is cheap.
  - Modes: advancing (real plus offset) and frozen (absolute time).
  - Pass-through is intentional for `CLOCK_MONOTONIC` and `BOOTTIME`. The README says there is a `FUTURE.md` sketch for an opt-in.
  - It mentions Postgres `GetCurrentTimestamp()` (`gettimeofday`) specifically. This is a good sign for the self-hosted Postgres case.
- Kubernetes:
  - Components: a node agent as a DaemonSet (gRPC, port 9433, hostNetwork and hostPID, **only CAP_SYS_PTRACE, not privileged**), plus a controller Deployment with an HTTP+JSON API.
  - Auth: bearer tokens and optional mTLS.
  - The controller keeps state in a ConfigMap and recovers after restarts. It re-applies after pod or agent restarts (phase 18 and 20 in the README).
  - Selection: `namespace` + label `selector`. A `resolve` dry-run lists the targeted pods and containers. It supports `--ttl`.
  - Needs AppArmor unconfined on Ubuntu nodes and `spc_t` on SELinux. Both are untested by the author. It needs `ptrace_scope` at most 2 (CAP_SYS_PTRACE bypasses it) and fails at 3.
- API and CLI, from the README:
  - `POST/GET/PATCH/DELETE /timeshifts`, plus `/resolve`.
  - The `faketimectl` CLI has create, list, get, update, advance, delete, status and resolve.
  - It also has `inject --pid`, `reset --pid` and `run --time ... -- cmd` (a local mode needing no controller).
  - A Go SDK includes `WithFrozenTime(t, selector, at, fn)`.
- Children and exec:
  - `--track` / `WithTracking()` uses PTRACE_O_TRACEFORK and re-injects after exec.
  - Forks from threads created after injection are caught by a 100 ms `/proc` sweep, so there is a race window. This is documented in the README.
  - The k8s controller path was **not confirmed to use tracking** for pods. Check the code.
- Documented limitations:
  - **x86-64 only.** aarch64 needs a new payload and a different branch encoding (B has only a 26-bit range).
  - Wall clock only.
  - No uninstall. Reset is `SetTime(now)`, and the patch stays for the process lifetime.
  - Re-injection leaks a page.
  - The state read is not synchronised, so a torn read is possible. This is harmless for tests.
  - Cross-process `process_vm_writev` may be blocked by strict LSMs.
  - A `preload` mode exists for dynamic non-Go binaries. It translates absolute CLOCK_REALTIME deadlines (`pthread_cond_timedwait`, `timerfd`, ...). **vdso mode does not translate them.** A program that computes now+5s from the fake clock and passes it to a kernel absolute-time wait waits against the real clock.
- Verdict: the best functional base. It is young and amd64-only. License (MIT) allows forking or vendoring. Reading the trampoline and `inject` code is cheap.

### 4. Rust crate tpom (DavidVentura/tpom)

- Repo: https://github.com/DavidVentura/tpom. Rust, about 2 stars, last push 2024-03-29, created 2022-12. The license field came back empty, so **no license is declared**. Treat that as unusable until clarified.
- It patches the **calling process's own** vDSO (a library, no external attach) with user-supplied function pointers. Python bindings exist as `py-tpom`.
- It cannot be pointed at another process without code that runs inside it. It is useful only as reference material for vDSO symbol scanning and trampoline writing. Not a candidate.

### 5. libfaketime and k8s injectors

- Repo: https://github.com/wolfcw/libfaketime. GPL-2.0, C, about 3.1k stars, v0.9.14 (2026-11-17), pushed 2026-11-26. Maintained.
- LD_PRELOAD intercepts glibc and musl time calls, `clock_gettime` included. The README states:
  - It "cannot work with statically linked binaries or setuid binaries".
  - It is "apparently bypassed a lot... programs written in golang... some JVMs".
  - Tokio multi-thread timers need `FAKETIME_DONT_FAKE_MONOTONIC=1`, because Tokio issues direct absolute-monotonic futex syscalls.
  - JVMs usually need the same setting.
- Runtime control: `FAKETIME_TIMESTAMP_FILE` or `/etc/faketimerc` can be edited live. The cache must be disabled with `FAKETIME_NO_CACHE=1`, at some performance cost. Offsets can be absolute or relative, with start-at or advance semantics.
- Only processes started with the preload are covered, so it cannot attach to running pods. Children inherit it through the environment, unless they run with `env -i`.
- GPL-2.0 matters if we ship or link it. Running it as a separate tool is fine **[unverified legal read]**.
- k8s injectors: GitHub searches for faketime webhook, operator and sidecar found **no maintained project**.
  - Only small Dockerfile-level wrappers appeared (e.g. trajano/alpine-libfaketime, 20 stars, last push 2023-12).
  - `asppj/gofaketime` (7 stars) monkey-patches Go. It is not general.
  - A mutating webhook that adds an initContainer with the .so, plus an `LD_PRELOAD` env var and a ConfigMap-backed timestamp file, is easy to build (**[unverified]**, nothing found off the shelf).
- Verdict: useful as an optional "preload mode" for dynamic C, Python, Ruby and Node targets. It does not meet the static Go and Rust requirement.

### 6. ChaosBlade, Litmus, Pumba

- ChaosBlade (https://github.com/chaosblade-io/chaosblade, Apache-2.0, about 6.5k stars, active):
  - `blade create time travel --offset 5m30s` in `chaosblade-exec-os` (`exec/time/time_travel.go`) is **`date`-based system clock change**, optionally disabling NTP via timedatectl.
  - It changes the whole host or VM clock, not per process.
  - In k8s, chaosblade-exec-cri runs the command in a container, but containers share the host's CLOCK_REALTIME, and `date -s` there needs CAP_SYS_TIME and moves the whole node. This is dangerous for k3s.
  - A JVM-specific time fault exists via the Java agent **[unverified]**. It is not relevant here.
- Litmus (https://github.com/litmuschaos/litmus, Apache-2.0, about 5.8k stars): litmus-go has **no** time fault (grep of the repo found nothing relevant).
  - Harness Chaos Engineering (the commercial offering) documents a "Time chaos" pod fault. I could not fetch the page (404). Mechanism and licence **[unverified]**, likely the same ptrace/vDSO idea.
- Pumba (https://github.com/alexei-led/pumba, Apache-2.0, about 3.2k stars, v1.6.0 2026-11-05): kill, pause, netem and stress only. **No time fault.**
- No "time-travel k8s operator" was found other than epochd and Chaos Mesh.

### 7. eBPF

- **Not viable for vDSO callers.** Reads never enter the kernel, so there is no hook point. uprobes on vDSO text are unsupported **[unverified]**.
- Syscall tracepoints could rewrite the buffer after a real `clock_gettime` syscall with `bpf_probe_write_user`, but the vDSO path avoids the syscall completely. That makes eBPF useless as the primary mechanism.
- eBPF is plausible as a helper:
  - `sched_process_exec` or `fork` hooks, used to detect new processes in a cgroup (or SIGSTOP them with `bpf_send_signal`) so the agent can inject before they run. **[unverified idea]**
  - A netlink `cn_proc` connector is a non-BPF alternative for fork and exec events.
- I found no existing eBPF time-shift project.

### 8. Kernel and VM level

- Host or VM clock (`date -s` or `clock_settime`):
  - Works for everything, including static binaries, monotonic aside (monotonic is not settable).
  - It affects every process in the kernel. Fine for a dedicated VM per test environment.
  - Beware of chrony, systemd-timesyncd and kvm-clock or PTP re-syncing the guest to the host. Disable NTP.
  - k3s itself will see the jump (certificate validation, leases, etcd/kine, kubelet). Forward jumps of days break the cluster. **Do not use this for a shared cluster.**
- QEMU/KVM:
  - Boot with `-rtc base=...,clock=vm` to start the RTC offset.
  - The guest-agent command `guest-set-time` sets the guest wall clock live **[unverified from memory]**.
  - Monotonic clocks follow the guest's kvm-clock. A frozen monotonic clock would need VM pause, which also pauses everything else. VM pause and resume gives a crude freeze of all clocks.
- Kata Containers (https://github.com/kata-containers/kata-containers, Apache-2.0, Rust and Go, about 9.3k stars, release 4.4.0 on 2026-11-17):
  - One guest per pod. A clock change inside the guest affects all containers of that pod only, not the node.
  - Kata syncs the guest clock to the host by default. Sources: a 2021 kata-dev thread, and a Red Hat 1.10 release note saying the guest clock "is now synchronized with the host". **Whether a guest `date -s` sticks was not verified.**
  - This is a possible "per pod" isolation boundary, but it needs Kata runtime classes in k3s, nested virt and exposure of an agent in the guest. No ready-made API.
- Firecracker (https://github.com/firecracker-microvm/firecracker, Apache-2.0, Rust, about 38k stars, v1.18.0): no wall-clock offset API found. Guests use kvm-clock. You would set the guest time from inside (agent or `date`). **[unverified]**
- gVisor (https://github.com/google/gvisor, Apache-2.0, about 20k stars, release 20261123.2): **no per-sandbox time offset.**
  - `ClockSettime` in `pkg/sentry/syscalls/linux/sys_time.go` returns `EPERM` unconditionally.
  - Realtime is read from the host through the Sentry's own clock and exposed via gVisor's own vDSO, so no ptrace hack applies to it. No runsc flag was found for a time offset.
  - Per-sandbox time travel in gVisor would need a code change in the sentry, which is not a realistic route.

## Comparison summary

| Candidate | Static Go and Rust | REALTIME | Freeze | Live set | Monotonic | Children | k8s | HTTP API | arm64 | License |
|---|---|---|---|---|---|---|---|---|---|---|
| Chaos Mesh TimeChaos | yes (vDSO), `time()` missed | yes | no | CR update | yes (mask) | only at inject time | yes, heavy | CRD, gRPC | yes, fragile | Apache-2.0 |
| watchmaker CLI | same | yes | no | inject only | yes | at inject time | no | none | same | Apache-2.0 |
| epochd | yes, 3 entry points | yes | yes | state write, no ptrace | no (design choice) | `--track` plus sweep | yes (DS + controller) | yes, REST | **no** | MIT |
| tpom | in-process only | partial | n/a | n/a | n/a | n/a | no | no | n/a | none declared |
| libfaketime | **no** | yes | yes | file reload | yes | env inherit | DIY | no | yes | GPL-2.0 |
| ChaosBlade time | host clock | yes | no | no | no | everything | node-wide | blade CLI | yes | Apache-2.0 |
| VM or Kata clock | yes | yes | pause only | yes | partial | everything in guest | needs Kata | DIY | yes | various |

## Recommendation

**Build our own agent, using epochd as the starting point. Fork or vendor it under MIT rather than wrap it as a black box.**

The reasons for building rather than wrapping:

- Nothing off the shelf does everything. epochd is the only project with set, freeze, advance, reset and query, a DaemonSet plus an HTTP API, and `time` and `gettimeofday` coverage. But it is a single-author project that is about five months old, amd64-only, and not hardened.
- Chaos Mesh is mature but is the wrong shape (CRD-only, no freeze, no children, no `time()`, privileged). Its `pkg/time` package is useful as a reference, in particular for aarch64 trampoline code, and can be vendored (Apache-2.0).

Wrapping epochd unmodified would put a hard dependency on an unproven maintainer for something on our critical path. We would want arm64, monotonic opt-in and k3s-specific behaviours that upstream may not accept. Fork and contribute where it makes sense, but plan to own the code.

### Sketch of the standalone product ("Clock Shift")

```
clockshiftd   (DaemonSet on k8s, or a systemd unit on a host/VM)
  - runs with hostPID and CAP_SYS_PTRACE, not privileged; AppArmor unconfined / spc_t as needed
  - target resolver: pod/label -> containers -> cgroup.procs; PID; cgroup path
  - injector: remote-mmap + vDSO JMP patches (x86-64 and arm64 payloads)
              hooks clock_gettime, gettimeofday, time, clock_getres
  - per-process state page {mode, offset or absolute, clock mask, generation}
              updated with process_vm_writev (no stop); this is the fast path for set/freeze/advance/reset
  - watcher: new-process coverage for each active "shift"
              cgroup.procs reconciler + cn_proc netlink (or an eBPF exec hook); inject right after exec
              (PTRACE_O_TRACEEXEC/FORK only where the cost is acceptable)
  - state: shift id -> selector -> pids -> generation; survives agent restart by re-scanning cgroups
  - API: HTTP+JSON, local unix socket and mTLS/bearer on TCP

HTTP API (per environment or namespace)
  POST   /shifts            {selector, offset | freeze_at, clocks:[realtime], ttl}
  GET    /shifts/{id}       -> includes live effective time and the list of processes injected, with generation
  PATCH  /shifts/{id}       {advance_by | offset | freeze | unfreeze}
  DELETE /shifts/{id}       -> reset (offset 0, mask off; keep the stub, no uninstall needed)
  GET    /resolve?selector= -> dry-run

CLI: clockshift {shift,freeze,advance,reset,status,run -- cmd}
  - `run` for local, unprivileged use of a self-spawned child
Optional controller Deployment: fans API calls out to the node agents and persists state.
In Hunt, the same API is called from the test harness.
```

Notes on the design:

- Fast path updates are one `process_vm_writev` per process, as in epochd.
- Keep a "preload mode" (libfaketime-style) out of v1, or limit it to dynamic non-Go targets. Absolute-deadline translation is its main value and is not available in vDSO mode.
- Expose frozen and advancing modes, and an option for deterministic ticking (advance in discrete steps from the harness).

### Open risks

1. **Absolute deadlines.** After a +1 day jump, code that computes a deadline as `now + d` on the fake clock and passes it to a kernel absolute CLOCK_REALTIME wait (`futex(FUTEX_WAIT_BITSET)`, `clock_nanosleep(TIMER_ABSTIME)`, `timerfd`) waits a day. Go timers use monotonic time, so they are mostly safe, but a frozen clock makes `time.Until` and similar wall-clock arithmetic odd. This is a semantic limit of vDSO shifting. Document it and test against Postgres, Go and Rust (Tokio) targets.
2. **Monotonic.** We have no evidence that shifting or freezing CLOCK_MONOTONIC is safe. Go's `nanotime` and Tokio's timers combine userspace and kernel monotonic waits. libfaketime documents hangs here. Default to wall-clock only and make monotonic opt-in, per target, with a warning. This contradicts "frozen monotonic" in the brief and should be raised with the product owner.
3. **arm64.** epochd has no arm64 support. Chaos Mesh's arm64 path had a crash on a static Go binary (#5139, v2.8.3). Budget a real porting and testing effort, including AArch64 branch range (use an indirect `ldr x16; br x16` stub).
4. **Races.** A process starting between the sweep and injection reads real time. Exec re-maps the vDSO, so the patch is lost. Needs the reconciler and a measured worst-case window, or an exec-stop hook.
5. **Security and permissions.** hostPID plus CAP_SYS_PTRACE amounts to node-root. Needs auth, mTLS and namespace scoping. AppArmor and SELinux profiles need per-distro testing (not verified for k3s on NixOS). Hardened `ptrace_scope=3` nodes and Yama setups cannot work.
6. **Process-specific hazards.** Seccomp profiles forbidding `ptrace` or `process_vm_writev` apply to the agent, not the target, so that is fine. But a target that uses `PR_SET_DUMPABLE=0` or is non-dumpable blocks `process_vm_*`, and ptrace-attach also needs permission to attach. Cross-container user namespaces may differ. Test on the real stack.
7. **Torn updates.** The unsynchronised state read can briefly produce a time between old and new values. Probably harmless, but a +1 day jump could be seen out of order by two threads (time monotonicity within the wall clock). Consider a seqlock.
8. **TLS and certs on the cluster itself.** Shifting apps that talk to k3s or etcd with certificates may break unless the control plane is excluded by selector. Always scope to the application pods.
9. **Upstream risk (epochd).** Fork cost and maintainer responsiveness. Contact the author early.
10. **Not verified in this research:** whether a Kata guest accepts a persisting clock set, whether Harness's time fault is open source, any existing eBPF-based time shifter, and whether Chaos Mesh's watchmaker handles `time()`. All were marked in the text.

## Sources

- https://github.com/bkaznowski/epochd (README and deploy/README)
- https://github.com/chaos-mesh/chaos-mesh (`pkg/time`, `cmd/watchmaker`, `pkg/chaosdaemon`; issues #5139, #3612, #2545, #3400, #3467, #3454, #2634)
- https://github.com/chaos-mesh/chaosd
- https://github.com/DavidVentura/tpom
- https://github.com/wolfcw/libfaketime (README)
- https://github.com/chaosblade-io/chaosblade-exec-os (`exec/time/time_travel.go`)
- https://github.com/google/gvisor (`pkg/sentry/syscalls/linux/sys_time.go`)
- https://www.man7.org/linux/man-pages/man7/time_namespaces.7.html
- https://lore.kernel.org/lkml/871rhfoo7z.fsf@nanos.tec.linutronix.de/ (Gleixner on realtime in time namespaces)
- https://lists.katacontainers.io/pipermail/kata-dev/2021-June/001956.html
- https://chaos-mesh.org/blog/simulating-clock-skew-in-k8s-without-affecting-other-containers-on-node/
