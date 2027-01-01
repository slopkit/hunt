{
  description = "SlopKit Hunt: the `hunt` CLI and the @slopkit/hunt Step definition SDK";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs = { self, nixpkgs }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" ];
      forAllSystems = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
    in
    {
      # The Rig layer, for a workspace that has this repository as an archive
      # (`rig publish`). From git, take `?dir=rig/layers/hunt`: it has no inputs.
      layer = import ./rig/layers/hunt;

      packages = forAllSystems (pkgs:
        let
          built = pkgs.callPackage ./nix/package.nix { };
          release = pkgs.callPackage ./nix/assets-on-demand.nix { inherit (built) hunt; };
        in
        built // {
          default = built.hunt;
          # What a release ships (cram.toml): the same binary with only the
          # shared libraries it loads and without the pages' assets, which
          # `hunt serve` fetches.
          hunt-slim = pkgs.callPackage ./nix/slim-closure.nix { package = release; };
          # Those assets, one file; CI publishes it with the release.
          hunt-assets-bundle = release.bundle;
        });

      checks = forAllSystems (pkgs:
        let packages = self.packages.${pkgs.stdenv.hostPlatform.system}; in
        {
          # `hunt --version` from the release closure, with nothing else in the store.
          hunt-slim-starts = packages.hunt-slim.tests.starts;
          # The release accepts the bundle that is published with it, and no other.
          hunt-slim-assets = pkgs.runCommand "hunt-slim-assets" { } ''
            export HOME=$PWD DO_NOT_TRACK=1
            hunt=${packages.hunt-slim}/bin/hunt
            bundle=$(echo ${packages.hunt-assets-bundle}/*)
            (cat "$bundle"; echo) > other.tar.gz
            if $hunt serve --fetch-assets --assets other.tar.gz; then
              echo "the release took a bundle that is not its own" >&2
              exit 1
            fi
            $hunt serve --fetch-assets --assets "$bundle"
            diff -r ${packages.hunt}/bin/assets .local/share/hunt/assets/*
            touch $out
          '';
        });
    };
}
