# hunt-server.slopkit.dev: the hosted Hunt service for SlopKit projects (runs,
# Baseline screenshots, Experience Map, Run Overview). Deployed with SlopKit
# Push from main when this directory changes.
#
# Every project shares one write token (HUNT_SERVER_TOKEN, the agency tester's
# HUNT_TOKEN) and one read-only token for people browsing
# (HUNT_SERVER_VIEWER_TOKEN, used as /p/<project>/?token=...). A project not in
# this list gets 401: add it here when it gets a Hunt suite.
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
  pairs = token: builtins.concatStringsSep "," (map (p: "${p}=${token}") projects);
in
{
  app = {
    name = "slopkit-hunt-server";
    type = "dockerfile";
    domain = "hunt-server.slopkit.dev";
    env = {
      HUNT_SERVER_PROJECTS = pairs variables.HUNT_SERVER_TOKEN;
      HUNT_SERVER_VIEWERS = pairs variables.HUNT_SERVER_VIEWER_TOKEN;
    };
    # Media is only ever added (docs/hosted.md): screenshots of every run.
    storage = {
      enable = true;
      size = "20Gi";
    };
  };
}
