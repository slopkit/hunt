# The `hunt` CLI and the @slopkit/hunt SDK. `callPackage`-able on its own, so
# other repos (the Rig `hunt` layer) can build them from a checkout of this one
# without evaluating its flake.
{ lib, rustPlatform, buildNpmPackage, jq, pkg-config, aws-lc }:
let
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
in
{
  # The CLI: `hunt run`, `hunt explore`, `hunt serve`, `hunt upload`...
  hunt = rustPlatform.buildRustPackage {
    pname = "hunt";
    version = "0.2.0";
    src = rustSrc;
    cargoLock = {
      lockFile = root + "/Cargo.lock";
      # Git dependencies: update the hash when the `rev` in crates/hunt-cli/Cargo.toml changes.
      outputHashes."slopkit-analytics-0.2.0" = "sha256-w8GvV1uW2EzX3vy4Meig1Y49NgWxzBvVACzT4Z7Oqro=";
    };
    cargoBuildFlags = [ "--package" "hunt-cli" ];
    # nixpkgs' rustPlatform makes aws-lc-sys (rustls, used by the telemetry
    # client) link the system aws-lc instead of building its vendored copy.
    nativeBuildInputs = [ pkg-config ];
    buildInputs = [ aws-lc ];
    # The tests start Postgres, browsers and Step Hosts; run them in the dev
    # shell (`test`), not in the sandbox.
    doCheck = false;
    meta = {
      description = "End-to-end testing toolkit for deployed products (Gherkin Scenarios, Snapshots, Experience Map)";
      license = [ lib.licenses.mit lib.licenses.asl20 ];
      mainProgram = "hunt";
    };
  };

  # @slopkit/hunt, the Step definition SDK and Step Host, laid out as
  # $out/lib/node_modules/@slopkit/hunt with its production dependencies, so a
  # symlink into a product's node_modules (or NODE_PATH) finds it.
  hunt-sdk = buildNpmPackage {
    pname = "slopkit-hunt-sdk";
    version = "0.2.0";
    src = root + "/packages/hunt";
    npmDepsHash = "sha256-d7NJtFnOyU8ijt6my5xus2V3PnHf7uT2giXp+Rix6QM=";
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
