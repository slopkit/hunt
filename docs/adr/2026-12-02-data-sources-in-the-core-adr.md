# ADR: Data Sources run in Hunt's core, and are read-only three ways

**Status:** Accepted  
**Date:** 2026-12-02  
**Deciders:** SlopKit maintainers  

## Context

The Snapshots ADR says database access works on any Environment, so it must be read-only, enforced three ways. Steps run in the product team's code, in a Step Host that could import any database driver.

## Decision

- Hunt's core owns the connection. A Step calls `ctx.db.query(sql, params)`, which is a request to the core (`db.query`); the Step Host has no driver and no credentials. The guarantee holds whatever a Step does through `ctx.db`. (A Step can still import its own driver; that is outside Hunt and outside the guarantee.)
- The three ways are: every query runs in a read-only transaction (after a snapshot is taken, so it cannot be switched to read-write, and always rolled back); Hunt refuses to use a role that has write privileges; and the API offers queries only (one `SELECT`, `WITH`, `VALUES` or `TABLE`, wrapped as the body of `select row_to_json(t) from (...) t`, so it is a query by construction). Tests exercise each layer with the other two switched off.
- Rows come back as JSON made by Postgres, and parameters go as text, so the core needs no type mapping.
- Postgres first, through `tokio-postgres` with rustls (certificates verified). Other databases get their own `kind`.

## Alternatives considered

- **A driver in the Step Host (`pg` in Node).** Steps could then call anything, and each runtime would need its own driver. **Rejected.**
- **Trusting the role alone.** A role is configured outside Hunt and can drift. **Rejected**: Hunt checks it on every connection.

## Consequences

- `EXPLAIN`, `SHOW` and other non-query statements are not available.
- Queries share one connection per Data Source, so parallel workers' queries take turns.
