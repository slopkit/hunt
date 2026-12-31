{
  description = "Hunt's Rig workspace: the `hunt` layer, and an agent that writes and runs end-to-end tests";

  # The workspace helper composes `rig.layers.base` (always), the layer under
  # `layers/` and the layer flakes bound below. Another workspace takes the
  # layer as an input with `?dir=rig/layers/hunt`, and has to have the layers
  # `node`, `agent-browser` and `chromium`, which it composes.
  inputs = {
    rig.url = "git+https://gitlab.techtailors.net/slopkit/rig?ref=main";
    nixpkgs.follows = "rig/nixpkgs";

    agent-browser.url = "git+https://gitlab.techtailors.net/slopkit/rig?ref=main&dir=layers/agent-browser";
    chromium.url = "git+https://gitlab.techtailors.net/slopkit/rig?ref=main&dir=layers/chromium";
    git.url = "git+https://gitlab.techtailors.net/slopkit/rig?ref=main&dir=layers/git";
    node.url = "git+https://gitlab.techtailors.net/slopkit/rig?ref=main&dir=layers/node";
    secret-guard.url = "git+https://gitlab.techtailors.net/slopkit/rig?ref=main&dir=layers/secret-guard";
    shell.url = "git+https://gitlab.techtailors.net/slopkit/rig?ref=main&dir=layers/shell";

    decoy.url = "git+https://gitlab.techtailors.net/slopkit/decoy?ref=main&dir=rig/layers/decoy";
    jetlag.url = "git+https://gitlab.techtailors.net/slopkit/jetlag?ref=main&dir=rig/layers/jetlag";
  };

  outputs =
    { rig, nixpkgs, ... }@inputs:
    let
      workspace = rig.lib.workspace (inputs // { self = ./.; });
      system = "x86_64-linux";
      pkgs = nixpkgs.legacyPackages.${system};
      layer = workspace.rig.layers.hunt;
    in
    {
      inherit (workspace)
        layers
        packages
        crossTargets
        crossPackages
        ;
      inherit (workspace) rig;

      # The layer builds with Rig's nixpkgs, which is not the one of ../flake.nix.
      # The agent and the layers around `hunt` are only evaluated: building Rig's
      # browser takes about an hour.
      checks.${system}.hunt-layer = pkgs.runCommand "check-layer-hunt" { } ''
        root="${workspace.packages.${system}.layers-hunt-root}"
        "$root/bin/hunt" --version
        # agent-browser writes .mp4 through libx264 and .webm through libvpx.
        "$root/bin/ffmpeg" -hide_banner -encoders > encoders
        grep -q ' libx264 ' encoders
        grep -q ' libvpx ' encoders
        test -f "${(builtins.head layer.skills).path}/SKILL.md"
        test -f "${layer.secrets.HUNT_SDK.default}/package.json"
        test "${builtins.concatStringsSep "," layer.compose}" = "node,agent-browser"
        test "${builtins.concatStringsSep "," workspace.rig.catalog.agents.hunt.compose}" = "base,secret-guard,shell,git,node,chromium,agent-browser,hunt,decoy,jetlag"
        touch "$out"
      '';
    };
}
