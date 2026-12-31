# The `hunt` CLI and the @slopkit/hunt SDK. `callPackage`-able on its own, so
# the Rig layer (rig/layers/hunt) and other repos can build them without
# evaluating this repository's flake.
{
  lib,
  buildPackages,
  makeRustPlatform,
  buildNpmPackage,
  jq,
  nodejs_26,
}:
let
  rust = import ./rust.nix buildPackages;
  rustPlatform = makeRustPlatform {
    cargo = rust;
    rustc = rust;
  };
  root = ../.;
  # The Rust workspace only; examples, docs and scripts are not build inputs.
  rustSrc = lib.fileset.toSource {
    root = root;
    fileset = lib.fileset.unions [
      (root + "/Cargo.toml")
      (root + "/Cargo.lock")
      (root + "/crates")
    ];
  };
  # Writes the asset bundle of a Hunt binary (the hosted pages' stylesheets,
  # scripts and fonts). Its own Cargo workspace, so its TLS stack stays out
  # of `hunt`.
  hunt-assets = rustPlatform.buildRustPackage {
    pname = "hunt-assets";
    version = "0.7.0";
    src = lib.fileset.toSource {
      root = root + "/crates/hunt-assets";
      fileset = root + "/crates/hunt-assets";
    };
    cargoLock.lockFile = root + "/crates/hunt-assets/Cargo.lock";
    # aws-lc-sys (under ureq's rustls) builds its bundled sources; nixpkgs
    # would make it look for a system copy instead.
    dontCargoUseSystemLibs = true;
    doCheck = false;
  };
in
{
  inherit hunt-assets;

  # The CLI: `hunt run`, `hunt explore`, `hunt serve`, `hunt upload`...
  hunt = rustPlatform.buildRustPackage {
    pname = "hunt";
    version = "0.7.0";
    src = rustSrc;
    cargoLock = {
      lockFile = root + "/Cargo.lock";
      # Git dependencies: update the hash when the `rev` in crates/hunt-cli/Cargo.toml changes.
      outputHashes."slopkit-analytics-0.3.1" = "sha256-4BQd4jjBqKrv/FbV+tPV1hdH/SANthUTe1yLYdNQ9+k=";
      # The rev of slopkit-ui in crates/hunt-server/Cargo.toml.
      outputHashes."slopkit-ui-0.1.0" = "sha256-zY920UUDhWf5SFE8yppEDn6aQQyICpbYJhM2+YCFxaM=";
    };
    cargoBuildFlags = [
      "--package"
      "hunt-cli"
    ];
    # Relative relocations in the packed form (DT_RELR). The loader has to know
    # the form; glibc does since 2.36, and a release carries its own.
    env.RUSTFLAGS = "-C link-arg=-Wl,-z,pack-relative-relocs";
    # `hunt serve` loads its pages' assets from bin/assets. The bundler reads
    # the source paths the binary records, so it runs here, where they exist.
    postInstall = ''
      ${lib.getExe' hunt-assets "hunt-assets"} $out/bin/hunt $out/bin/assets
    '';
    # The tests start Postgres, browsers and Step Hosts; run them in the dev
    # shell (`test`), not in the sandbox.
    doCheck = false;
    meta = {
      description = "End-to-end testing toolkit for deployed products (Gherkin Scenarios, Snapshots, Experience Map)";
      license = [
        lib.licenses.mit
        lib.licenses.asl20
      ];
      mainProgram = "hunt";
    };
  };

  # @slopkit/hunt, the Step definition SDK and Step Host, laid out as
  # $out/lib/node_modules/@slopkit/hunt with its production dependencies, so a
  # symlink into a product's node_modules (or NODE_PATH) finds it.
  hunt-sdk = buildNpmPackage {
    pname = "slopkit-hunt-sdk";
    version = "0.7.0";
    src = root + "/packages/hunt";
    nodejs = nodejs_26;
    npmDepsHash = "sha256-jWNCTU5hAIKrNOIwA4jCWjXGQGwSNxMb7xjPiWyio20=";
    # `npmDepsHash` covers package-lock.json, and that file states the package's own
    # version, which `cram bump` rewrites. Take the project versions out of the lockfile the
    # build sees (the dependency fetch runs the same step), so a release does not change the hash.
    postPatch = ''
      ${lib.getExe jq} 'del(.version) | .packages |= with_entries(if (.key | test("(^|/)node_modules/")) then . else .value |= del(.version) end)' package-lock.json > package-lock.json.new
      mv package-lock.json.new package-lock.json
    '';
    buildPhase = "npm run build";
    installPhase = ''
      dest=$out/lib/node_modules/@slopkit/hunt
      mkdir -p "$dest"
      cp -r dist package.json "$dest"/
      npm prune --omit=dev --offline
      cp -r node_modules "$dest/"
    '';
  };
}
