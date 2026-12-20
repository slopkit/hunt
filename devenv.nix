{ pkgs, lib, ... }:
{
  languages.rust.enable = true;
  languages.javascript = {
    enable = true;
    package = lib.mkDefault pkgs.nodejs_24;
    bun.enable = true;
  };

  packages = with pkgs; [
    yq-go
    curl
    git
    jq
    postgresql
  ];

  # Development builds and the test scripts never send usage telemetry.
  env.DO_NOT_TRACK = "1";

  scripts.test.exec = "cargo test --locked && bash scripts/test-examples.sh && bash scripts/test-snapshots.sh && bash scripts/test-runner.sh && bash scripts/test-explore.sh && bash scripts/test-datasource.sh && bash scripts/test-hosted.sh && bash scripts/test-ci.sh";

  enterShell = ''
    echo "slopkit/hunt dev shell"
  '';
}
