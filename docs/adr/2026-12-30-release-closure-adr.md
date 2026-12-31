# ADR: The release stays a glibc build and ships only the shared libraries it loads

**Status:** Accepted  
**Date:** 2026-12-30  
**Deciders:** SlopKit maintainers  

## Context

The release is a cram artifact: a launcher plus every Nix store path in the closure of `hunt`. `hunt` is dynamically linked against glibc, so that closure held all of glibc (8.2 MB compressed, most of it locale, i18n and gconv data), gcc's library output (2.5 MB, for `libgcc_s.so.1` alone), libidn2 and libunistring. Of a 25.8 MB download, 11.6 MB were files `hunt` never opens.

A static musl build has a closure of one path and would drop all of it. We measured it on `hunt serve`: with musl's allocator a page request needs up to 20 times the CPU; with mimalloc in its place still 20 to 70 % more than the glibc build (Experience Map page 108 to 128 µs, Run Page 147 to 200 µs, list of runs 11.5 to 19.5 µs), and the server's peak memory doubles.

## Decision

- The release binary is the glibc build of `nix/package.nix`, unchanged: same compiler, same allocator, same machine code.
- cram packs `.#hunt-slim` (`nix/slim-closure.nix`), whose closure is three store paths: `hunt` itself with `bin/assets`, a `glibc` path with only the loader, `libc.so.6`, `libm.so.6` and `libnss_compat.so.2`, and nixpkgs' `gcc-…-libgcc` path, which holds only `libgcc_s.so.1`.
- glibc and libgcc stay separate store paths under their own names. cram writes the SBOM and `THIRD_PARTY_NOTICES` from the names of the store paths in an artifact, so both stay listed with their versions.
- The slim build fails when the binary needs a shared library outside that list, or imports a libc function that reads the data left out (`setlocale`, `iconv_open`, `dlopen`).
- The binary in the release has no symbol table. Tests, the dev shell and the Rig layer keep using `.#hunt`.

## Consequences

- The download is 10.7 MB smaller, and the unpacked store 51 MB smaller; the hosted service's image shrinks by 73 MB once it is built from such a release.
- A panic with `RUST_BACKTRACE=1` prints no frames in a release, and with `RUST_BACKTRACE=full` addresses without function names. Reproduce it with `.#hunt`, which is the same code with symbols.
- A new native dependency that brings a shared library has to be added to `nix/slim-closure.nix`, together with its license notice; the build says so.
- glibc features that need its data files do not work in a release: locales other than `C`, `iconv`, internationalized domain names through `getaddrinfo` (`AI_IDN`), and the NSS modules `db` and `hesiod`. `hunt` uses none of them. `libnss_compat` is kept, because `hunt` can ask the system for a home directory and `passwd: compat` is a common setting.
- `nix/slim-closure.nix` is the same file in slopkit/decoy; a fix goes to both.
