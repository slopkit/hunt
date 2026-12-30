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
        let built = pkgs.callPackage ./nix/package.nix { }; in
        built // {
          default = built.hunt;
          # What a release ships (cram.toml): the same binary and assets with
          # only the shared libraries the binary loads, 10.7 MB less to download.
          hunt-slim = pkgs.callPackage ./nix/slim-closure.nix { package = built.hunt; };
        });

      # `hunt --version` from the release closure, with nothing else in the store.
      checks = forAllSystems (pkgs: {
        hunt-slim-starts = self.packages.${pkgs.stdenv.hostPlatform.system}.hunt-slim.tests.starts;
      });
    };
}
