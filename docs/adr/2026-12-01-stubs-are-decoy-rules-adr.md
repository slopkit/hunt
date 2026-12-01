# ADR: Stubs are Decoy rules scoped to a Scenario by baggage

**Status:** Accepted  
**Date:** 2026-12-01  
**Deciders:** SlopKit maintainers  

## Context

Scenarios run in parallel against one Controlled Environment, and each one needs different third-party behavior (a card declined in one, accepted in another). Decoy intercepts traffic by DNS and TLS and accepts rules at runtime. Every Step already sends W3C `traceparent` and `baggage` headers, and the product's OpenTelemetry instrumentation copies baggage onto its outgoing calls.

## Decision

A Given Step (for example "Stripe will decline the card") registers Decoy rules that match the Scenario id carried in the `baggage` header. Hunt removes the rules when the Scenario ends. Shared Stub packs (Stripe, SendGrid, Twilio, an email/SMS inbox) ship as Decoy rule modules. Hunt makes Stub assertions against Decoy's call journal.

## Alternatives considered

- **Static mapping files** (WireMock style). They give every Scenario the same behavior, so Scenarios can't run in parallel. **Rejected.**
- **Hunt's own stub server behind Decoy.** That would be a second rule engine. **Rejected.**
- **Record and replay.** **Rejected for v1.**

## Consequences

- A product that does not propagate baggage on outgoing calls gets only unscoped Stub behavior. Stalker's Node/Bun preload enables baggage propagation.
- How hosts without a Stub and calls with no matching rule are handled is configurable per Environment.
