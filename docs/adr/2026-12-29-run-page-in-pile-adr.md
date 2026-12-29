# ADR: In Pile a run leaves a Run Page as an Artifact and says nothing in the Thread

**Status:** Accepted  
**Date:** 2026-12-29  
**Deciders:** SlopKit maintainers  

## Context

On GitLab, Hunt posts one note with the Run Overview to the merge request. A run in a Pile Check should tell its Thread as much. The token of a Check cannot write a message there, because a message can start an agent's Turn. Pages in Pile load nothing from outside, so an image at the hosted service would stay empty. A Check attaches the files it names as Artifacts, also when it fails.

## Decision

- **`hunt page` writes a run as one HTML file** with everything inside: Steps, errors and Screens of failed Scenarios, failed Tapes, and the address of the run at the hosted service. The last Screen of each failed Scenario lies beside it as a picture, so that it shows in the Thread without opening the page.
- **The outcome is in the file's name**, because Pile shows an Artifact by its name and a Check cannot give it a title.
- **The Check attaches the files; Hunt never calls Pile's API.** No token needs more rights, and a repository can use the same page elsewhere.
- **Videos stay on the hosted service**, as [decided before](./2026-12-22-scenario-videos-server-only-adr.md). The page has the run's address.
- **Pile's variables are read after GitLab's and GitHub's**, so nothing changes for a job that runs there.

## Alternatives considered

- **A token of an agent that posts a message.** It is one more secret that every Thread can read, and each run could wake an agent. **Rejected.**
- **The Run Overview as an Artifact.** Pile shows an SVG of a Check only as a download, and the image has no Steps and errors. **Rejected.**
- **Videos as Artifacts.** They are large, show what a `mask` hides, and would be kept as long as the Thread. **Rejected.**

## Consequences

- A Thread collects a page for each run, and the pages of older runs stay.
- Without a hosted service there is no video and no comparison with earlier runs.
