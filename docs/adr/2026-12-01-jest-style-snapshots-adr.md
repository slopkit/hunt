# ADR: Jest-style Snapshots; text in git, media in the hosted service, MR approval accepts changes

**Status:** Accepted  
**Date:** 2026-12-01  
**Deciders:** SlopKit maintainers  

## Context

Hunt asserts on data from the UI, APIs and databases, not only on screenshots, and keeps a Baseline of the product's experience. An earlier idea was for product and design to approve Baseline changes in the hosted service.

## Decision

- Snapshots behave like Jest's. A new Snapshot is written automatically on first run. After that a mismatch fails until `hunt run -u`. Serializers are user-defined per type or globally. Inline Snapshots are supported.
- Screens get screenshots automatically. Data Snapshots are explicit only. Automatic data and accessibility discovery is on the ROADMAP.
- Text Snapshots are stored in `__snapshots__` files next to the `.feature` files. Screenshots and videos are stored in the hosted service and referenced by hash from the committed files, so one commit pins the whole Baseline.
- Approving and merging the MR accepts a Baseline change. There is no separate approval step in the service. CI accepts Snapshot updates only from runs on the Reference Environment.
- Every run produces a **Run Overview** image to paste into MR descriptions or comments, so product and design review changes inside the MR.
- Database access works on any Environment and is read-only, enforced in three ways: every query runs in a read-only transaction, Hunt refuses to connect with a role that has write privileges, and the API offers queries only.

## Alternatives considered

- **Approval of the Baseline in the hosted service.** It splits review across two places. **Rejected.**
- **Everything in git, with images in LFS.** **Rejected.**
- **Everything in the service.** It loses MR review of data Snapshots. **Rejected.**

## Consequences

- MRs that change UI produce Snapshot file diffs that point to media hashes. Reviewers need the Run Overview or the service to see the images.
- The hosted service must keep every media file referenced by any commit still reachable.
