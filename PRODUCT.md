# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

## Users

Primary: a developer who clicks through from a merge request, where the Run Overview image sits, to find out what broke or changed in their branch's run. They decide in a minute or two whether to fix the code, accept a changed Snapshot, or rerun, then leave. Second: product and design people who browse the Experience Map to see the Screens the product has today.

## Product Purpose

Hunt runs end-to-end tests (Scenarios, and Tapes for command-line programs) against a deployed product and keeps the results: screenshots compared with a Baseline, Recordings of terminal sessions, and the Experience Map built from main-branch runs. The hosted viewer (`hunt serve`) and the local Tape pages are where people read those results. Success: the reader knows what failed, whether it is new, and what changed, without opening CI logs.

## Positioning

Hunt tests the product that is deployed, browser flows and command-line programs alike, and turns the runs into a map of Screens with the code each one touches. The viewer is one place for screenshots, Recordings and Scenario results, served by one binary with no database.

## Operating Context

- Opened from GitLab merge requests (the Run Overview SVG or PNG embedded in an MR comment), from CI job output, and from `hunt upload` links.
- GitLab is used in both light and dark themes, so anything embedded there must read on either.
- Local Tape pages are opened from `file://` or as CI artifacts, so they are self-contained.
- Pages are server-rendered by Rust (`crates/hunt-server/src/html.rs`, `crates/hunt-terminal/src/html.rs`), no build step; scripts are allowed where playback needs them (asciinema-player).

## Capabilities and Constraints

- Vocabulary from `CONTEXT.md`: Scenario, Step, Screen, Snapshot, Baseline, Tape, Recording, Aligned Comparison, Experience Map, Run Overview.
- One binary, one data directory, no database; media is content-addressed by sha256.
- Read access by viewer token (cookie after `?token=`); the Run Overview needs no token.

## Brand Commitments

- Hunt's mark: the amber arrow on near-black (`hunt-website/public/icon-512.png`), also the GitLab avatar of the Hunt projects.
- The `hunt` theme in slopkit/ui (`ui/packages/components/themes/hunt.css`): amber primary (#eab308 on dark, #795c04 on light), ink surfaces, Schibsted Grotesk and JetBrains Mono, square corners.
- slopkit/ui stays generic; SlopKit cross-site chrome does not go into product UIs.

## Evidence on Hand

- Real runs come from `examples/` and `scripts/test-hosted.sh`, `scripts/test-terminal.sh`. No customer names, benchmarks or testimonials exist; none may be invented.

## Product Principles

1. Lead with what needs a decision: failures first, then changes, then everything that passed.
2. New problems outrank known ones; say which is which.
3. Screenshots and Recordings are the evidence; show them, not summaries of them.
4. Every page works without the network beyond its own server, and every embedded image reads on light and dark backgrounds.
