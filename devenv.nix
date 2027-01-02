{ pkgs, lib, ... }:
{
  languages.rust = {
    enable = true;
    toolchainFile = ./rust-toolchain.toml;
  };
  languages.javascript = {
    enable = true;
    package = lib.mkDefault pkgs.nodejs_26;
    bun.enable = true;
  };

  packages = with pkgs; [
    yq-go
    curl
    git
    jq
    postgresql
    # Tapes (docs/terminal.md): VHS drives the terminal, asciinema records it,
    # agg and ffmpeg render side-by-side comparisons.
    vhs
    asciinema
    asciinema-agg
    ffmpeg
    zsh
    fish
    nushell
  ];

  # Development builds and the test scripts never send usage telemetry.
  env.DO_NOT_TRACK = "1";

  scripts.test.exec = "cargo test --locked && bash scripts/test-examples.sh && bash scripts/test-engine.sh && bash scripts/test-snapshots.sh && bash scripts/test-runner.sh && bash scripts/test-explore.sh && bash scripts/test-datasource.sh && bash scripts/test-hosted.sh && bash scripts/test-ci.sh && bash scripts/test-mapping.sh && bash scripts/test-crank.sh && bash scripts/test-terminal.sh";

  enterShell = ''
    echo "slopkit/hunt dev shell"
  '';
}
