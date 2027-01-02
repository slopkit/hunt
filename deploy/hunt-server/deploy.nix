# hunt-server.slopkit.dev: the hosted Hunt service for SlopKit projects (runs,
# Baseline screenshots, Experience Map, Run Overview). Deployed with SlopKit
# Push from main when this directory changes.
#
# Every project shares one write token (HUNT_SERVER_TOKEN, the agency tester's
# HUNT_TOKEN) and one read-only token for people browsing
# (HUNT_SERVER_VIEWER_TOKEN, used as /p/<project>/?token=...). A project not in
# this list gets 401: add it here when it gets a Hunt suite.
#
# A repository in Pile has a write token of its own in `own`: the code of all its
# Threads can read that token, so it must not open the other projects.
{ variables, ... }:
let
  projects = [
    "agency"
    "agency-website"
    "analytics"
    "analytics-website"
    "attic-push"
    "autobahn"
    "cram"
    "cram-demo"
    "cram-website"
    "decoy"
    "decoy-website"
    "demos-api"
    "demos-ui"
    "demos-web"
    "gawk"
    "gawk-demo"
    "gawk-template"
    "gawk-website"
    "gitlab-pipelines"
    "gitlab-provider"
    "gitlab-provider-website"
    "heckle"
    "hoard-website"
    "hunt"
    "hunt-demo"
    "hunt-website"
    "hurl"
    "jetlag"
    "jetlag-website"
    "mem"
    "mem-website"
    "mob"
    "mob-website"
    "narc-website"
    "pot"
    "pot-website"
    "preach"
    "protector"
    "protector-demo"
    "protector-provider"
    "protector-provider-website"
    "protector-quality"
    "push"
    "quickpage"
    "quickpage-website"
    "reftag"
    "reftag-website"
    "rig"
    "rig-analytics"
    "rig-website"
    "roast"
    "s3-operator"
    "site"
    "skills"
    "stalker"
    "stalker-website"
    "ui"
  ];
  own = {
    ergo = variables.HUNT_SERVER_ERGO_TOKEN;
    pile = variables.HUNT_SERVER_PILE_TOKEN;
    solomon = variables.HUNT_SERVER_SOLOMON_TOKEN;
  };
  shared = token: map (p: "${p}=${token}") projects;
  join = builtins.concatStringsSep ",";
in
{
  app = {
    name = "slopkit-hunt-server";
    type = "dockerfile";
    domain = "hunt-server.slopkit.dev";
    env = {
      HUNT_SERVER_PROJECTS = join (
        shared variables.HUNT_SERVER_TOKEN
        ++ builtins.attrValues (builtins.mapAttrs (p: t: "${p}=${t}") own)
      );
      HUNT_SERVER_VIEWERS = join (
        shared variables.HUNT_SERVER_VIEWER_TOKEN
        ++ map (p: "${p}=${variables.HUNT_SERVER_VIEWER_TOKEN}") (builtins.attrNames own)
      );
    };
    # Media is only ever added (docs/hosted.md): screenshots of every run.
    storage = {
      enable = true;
      size = "20Gi";
    };
  };
}
