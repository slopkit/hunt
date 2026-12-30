# Layer: the `hunt` CLI, its Step Host runtime (node, bun), a browser, and the
# hunt skill. Hunt is built from this repository, so the layer is always the
# version it is read from. The skill is fetched from slopkit/skills at a pinned
# revision on main; bump it when the skill changes. The `decoy` and `jetlag`
# CLIs are separate layers, in their own repositories.
{ layers, pkgs, ... }:
let
  repo = ../../..;
  skillsRev = "5f55ba94a739cde804b62fbb14fc10abe56be80b";

  skillsSrc = builtins.fetchGit {
    url = "https://gitlab.techtailors.net/slopkit/skills.git";
    rev = skillsRev;
    ref = "refs/heads/main";
  };

  built = pkgs.callPackage (repo + "/nix/package.nix") { };
  hunt = built.hunt;
  # @slopkit/hunt for products that do not install it from npm: link it with
  # `ln -s "$HUNT_SDK" node_modules/@slopkit/hunt`.
  huntSdk = "${built.hunt-sdk}/lib/node_modules/@slopkit/hunt";
in
{
  description = "SlopKit Hunt: the `hunt` CLI for Gherkin end-to-end tests, node and bun for Step definitions, agent-browser, and the hunt skill.";

  # What `rig publish` archives: the layer needs the rest of the repository,
  # whose flake has this layer as `layer`.
  source = repo;

  # node supplies node and bun (the Step Host runtimes); agent-browser the
  # browser (and chromium, which it composes).
  compose = [
    layers.node
    layers."agent-browser"
  ];

  # agent-browser records through ffmpeg: Hunt's Scenario Videos (`hunt run`
  # with a hosted service) and `agent-browser record`. The headless build has
  # libx264 and libvpx at a third of the full package's closure.
  packages = [
    hunt
    pkgs.ffmpeg-headless
  ];

  skills = [
    {
      name = "hunt";
      path = "${skillsSrc}/skills/hunt";
    }
  ];

  secrets = {
    HUNT_SDK = {
      description = "The @slopkit/hunt Step SDK: link it into node_modules when the product does not install it";
      required = false;
      default = huntSdk;
    };
    HUNT_TOKEN = {
      description = "Hosted Hunt service token (upload runs and Scenario Videos, fetch Baseline images)";
      required = false;
    };
    DECOY_URL = {
      description = "Decoy control API of the Controlled Environment, for Stubs";
      required = false;
    };
    HUNT_JETLAG_URLS = {
      description = "Comma-separated Jetlag API URLs, for Clock Shifts";
      required = false;
    };
  };

  sandbox = {
    fs.writeAllow = [
      "/workspace"
      "/home/agent"
    ];
  };

  files."AGENTS.md" = {
    source = ./AGENTS.md;
    mergeable = true;
  };
}
