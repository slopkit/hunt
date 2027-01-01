# ADR: `hunt serve` fetches the pages' assets on first use

**Status:** Accepted  
**Date:** 2027-01-01  
**Deciders:** SlopKit maintainers  

## Context

A release carried `bin/assets`: 217 stylesheets, scripts and fonts (1,779,630 bytes, about 0.6 MB of the download) that only `hunt serve` reads. Most installs run `hunt run` on a laptop or in CI and never serve a page. Downloads should get below 10 MB.

Taking all of `hunt serve` out of the CLI would save more, but self-hosting would then need a second program. The command stays; its assets move.

## Decision

- **A release has no `bin/assets`.** CI publishes them as one file next to the binary: `packages/generic/hunt/<version>/hunt-assets-<sha256>.tar.gz`. It is in the registry that the binary itself comes from, so a self-hoster needs no new host.
- **The first `hunt serve` fetches it** and unpacks it to `$XDG_DATA_HOME/hunt/assets/<sha256>`. It is unpacked beside that path and renamed into place, so servers that start together never read half of it. A cache with a missing or empty file is fetched again. `CRAM_DATA_HOME` comes before `$XDG_DATA_HOME`, as in cram: a release can only start if cram can write there.
- **A fault that may pass does not end the start.** After a failed connection, a timeout, a 429 or a 5xx it tries twice more within 2 minutes. The one-line VM install marks a release as bad after three failed starts, so a few seconds without the registry must not count as one. A 404, a refused certificate and a wrong hash end it at once.
- **The binary holds the SHA-256 of its bundle and takes no other.** The bundle needs no signature: cram verifies the binary, and the binary verifies the bundle.
- **The hash is written into the built binary.** The bundler reads the binary to find the assets it declares, so the hash is known only after the build. The binary has a label and 64 zeros, and `nix/assets-on-demand.nix` writes the hash over the zeros. That build fails unless there is exactly one such place, and the flake check `hunt-slim-assets` runs the release binary against the bundle and against a wrong one.
- **Only a release fetches.** A binary with the zeros still in place looks for `assets` next to itself, as before: `cargo build`, tests, `.#hunt`, the Rig layer.
- **Everything works without a network after one fetch**, and entirely without one: `--assets FILE` takes the bundle as a file (checked at every start, also with a filled cache), `hunt serve --fetch-assets` fills the cache while an image is built, and `HUNT_SERVER_ASSETS_URL` names a mirror.

## Alternatives considered

- **Build twice, the second time with the hash compiled in.** The same result for twice the compile time, and the two binaries must declare the same assets. **Rejected.**
- **Put the hash in a file next to the binary.** One more file to lose, and the check would depend on it. **Rejected.**
- **Fetch each file when a page asks for it.** Slower pages and failures in the middle of a visit. **Rejected.**
- **Serve the bundle from hunt.slopkit.dev.** Each release would have to commit it to the website's repository. **Rejected.**
- **zstd for the bundle.** About 0.1 MB smaller, fetched once, and it puts a zstd decoder into every download. gzip's decoder is there for resvg and MySQL. **Rejected.**

## Consequences

- The download goes from 12,799,129 to 12,245,206 bytes. The code that fetches, checks and unpacks costs 36 kB of the saving.
- The first `hunt serve` of each version needs the network, or the file. If neither is there it stops and names the file.
- A container that is thrown away fetches again at each start, about 1 to 5 seconds from the registry, unless its image was built with `hunt serve --fetch-assets`.
- CI uploads the bundle before the release, and the binary that is about to be packed must fetch it first. If it cannot, nothing is released.
- The bundle of a version has to stay in the package registry as long as that version is in use, like the binary.
- The pages, the files they load and their cache headers do not change.
