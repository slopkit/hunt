# ADR: Time, traffic interception and observability are separate slopkit products

**Status:** Accepted  
**Date:** 2026-12-01  
**Deciders:** SlopKit maintainers  

## Context

Hunt needs to shift clocks in Controlled Environments, send third-party traffic to Stubs, and know which code each Step touched. Each of these works below the application (ptrace, DNS/TLS, runtime sensors) and is useful outside testing.

## Decision

Hunt depends on three sibling products and does not reimplement them:

- **Jetlag** (`slopkit/jetlag`) applies Clock Shifts to running processes. It is Hunt's main Clock Driver. A product-provided time-setting Step is the second Clock Driver.
- **Decoy** (`slopkit/decoy`) is a DNS server and HTTP(S) proxy whose rules can be registered at runtime. Hunt's Stubs are Decoy rules.
- **Stalker** (`slopkit/stalker`) is a set of code-free sensors that send traces, logs, metrics, profiles and per-request function coverage to **rat** for storage.

A Push add-on in `deploy.nix` turns an Environment into a Controlled Environment by installing Jetlag, Decoy and Stalker.

## Consequences

- Four release trains instead of one. The interfaces Hunt relies on (Jetlag's API, Decoy's rule API and call journal, Stalker data in rat) must stay stable.
- Each sibling has its own glossary and ADRs in its repo.
