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
        built // { default = built.hunt; });
    };
}
