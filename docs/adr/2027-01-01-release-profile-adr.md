# ADR: The release is optimized as one unit

**Status:** Accepted  
**Date:** 2027-01-01  
**Deciders:** SlopKit maintainers  

## Context

The release download was 12,886,339 bytes; the goal is under 10,000,000 with no loss of speed. The release profile was cargo's default: no link-time optimization, 16 codegen units. Of the download, 6,939,552 bytes are `hunt` with `bin/assets` (the assets alone about 600,000), 3,788,432 cram's launcher, 1,539,700 the four glibc libraries, 532,078 cram's bwrap and proot, and 81,227 `libgcc_s`.

We built the profile settings and measured each: the size as the compressed binary (zstd 19), the speed with the short commands, `hunt run` on an example, and `hunt serve` under load (`/healthz`, the Experience Map page, the page of a failed run, the Run Overview as SVG and as PNG), before and after alternating.

| setting | download | speed |
|---|---:|---|
| `lto = true`, 16 codegen units | -431,898 B | not measured |
| `lto = true`, `codegen-units = 1` | -909,273 B | pages of `hunt serve` 5 to 9 % less CPU time, Run Overview level, `hunt --version` 10 % faster |
| the same, and relative relocations packed (`-z pack-relative-relocs`), as built by Nix | -960,809 B | the same |

## Decision

- `[profile.release]` has `lto = true` and `codegen-units = 1`.
- The Nix build links with `-z pack-relative-relocs`. The loader has to know that form; glibc does since 2.36, and the release carries its own glibc.
- `panic` stays `unwind`: a panic in one request must not end `hunt serve`.

## Consequences

- The download is 11,925,530 bytes, 960,809 fewer; `bin/hunt` is 14.9 MB instead of 21.2 MB. It is still 1,925,530 bytes over the goal, and no build setting closes that.
- `hunt serve` needs 5 to 9 % less CPU time for a page. The Run Overview, where the time goes into decoding, scaling and encoding PNG images, is level, and so is `hunt run`, which waits for the Step Host.
- A release build takes about 190 s instead of 55 s. `cargo build` and `cargo test` use the dev profile and are unchanged.
- What is left is outside the profile: the hosted service in the CLI (`hunt serve` with its pages, resvg and the asset bundle is about 2.3 MB of the download), the part of the asset bundle Hunt's pages never load, `libm.so.6`, and cram's bwrap and proot.
