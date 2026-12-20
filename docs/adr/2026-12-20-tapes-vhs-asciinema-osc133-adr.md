# ADR: Tapes are VHS scripts; asciinema records the shell; OSC 133 marks find commands

**Status:** Accepted  
**Date:** 2026-12-20  
**Deciders:** SlopKit maintainers  

## Context

Hunt tested products through a browser and HTTP. Products that ship a command-line program need the same things: scripted sessions, checks on output and exit status, recordings that people can watch and embed, and a way to see what changed between two versions.

VHS already scripts terminal sessions well, and teams know its `.tape` format. It renders GIF/MP4/WebM from xterm.js, but it cannot say whether a command succeeded. It knows which keys it pressed, not which command ran or how it exited. Its asciinema output ([PR #706](https://github.com/charmbracelet/vhs/pull/706), not merged) snapshots the xterm.js buffer as plain text. That loses colors, the cursor and anything the program printed but the buffer no longer shows.

Comparing two runs needs per-command boundaries in time: when each command started and finished, on both sides.

## Decision

- **A Tape is a VHS `.tape` file** with three Hunt directives, `Expect`, `ExpectNot` and `ExpectExit`. Each checks the last command submitted. Hunt parses the Tape to learn its commands (typed text before `Enter`) and which are hidden. It strips its directives, `Output` and `Source` (inlined), and hands the rest to VHS unchanged. Before a command's first expectation it inserts a `Wait`, so the command finishes before the next one is typed.
- **asciinema records the shell VHS drives.** VHS starts its shell by name from `PATH`. Hunt puts a link named after the shell, pointing at the `hunt` binary, first on `PATH`. Under that name `hunt` execs `asciinema rec` on the real shell. The recording is the real terminal output, and the video is still VHS's. Hunt writes `.cast` outputs itself: tapes written for PR #706 work with VHS releases that lack it.
- **OSC 133 marks find commands.** The recorded bash gets `PS0` (mark `C`, the command started) and a `PROMPT_COMMAND` (mark `D;<exit>`, it finished). Terminals and players ignore these marks, so they are invisible in videos. In the recording they give each command's exact start, end, output bytes and exit status, with no side channel and no clock to synchronize. Expectations need bash for now.
- **Expectations are checked after the run**, against the command's output rendered as text (carriage returns, erases and cursor moves applied, colors dropped).
- **The code lives in its own crate, `hunt-terminal`.** It does not depend on `hunt-core` and knows nothing of Scenarios or Step Hosts. `hunt-core` depends on it for `[terminal]` in `hunt.toml` and for the `terminal.tape` core service that Steps call. `hunt-cli` keeps only the argument parsing of `hunt tape`.
- **Comparing two recordings pairs commands by text** (longest common subsequence). Both recordings are re-timed onto one timeline: at every paired command's start and end, the quicker side holds its last frame. The result is two aligned casts of equal length, a page that plays them in step and jumps between differences, and optionally an agg+ffmpeg side-by-side MP4. A difference is a different output or exit status, never a duration. It is located at the first differing visible character, once both sides show it.

## Consequences

- Running a Tape needs `vhs` (with ttyd, ffmpeg, Chromium), `asciinema` and bash. The side-by-side video needs `agg` and ffmpeg. None of them is linked into `hunt`; `[terminal]` can point at other binaries.
- The side-by-side video is rendered from the casts by agg, not from VHS's videos, so it uses agg's look (font, theme) rather than the Tape's `Set Theme`. VHS's own frame timing is not exact enough to re-time its video reliably.
- Hidden commands stay in the recording but take no time, so the screen after `Show` matches the video.
- zsh, fish and other shells record and render, but get no command marks yet: VHS starts zsh with `--no-rcs`, so hooks would need another way in.
- Tapes are not Scenarios: they are not in Cucumber Messages, the Experience Map or the Baseline. A Step can play one (`ctx.terminal.tape`) to bring it into a Scenario. Recording Baselines (a Snapshot of a recording, compared on every run) and uploading recordings to the Hosted Service are possible next steps.
