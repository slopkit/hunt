{
  violations = [
    { policy = "cargo-deny/unattributed"; subject = "Cargo.toml"; digest = "7a66012e15d88915be8235a7b3295bf67ad0622fdf664841b1804fbda5bd8118"; }
    { policy = "cargo-deny/vulnerability"; subject = "Cargo.toml"; digest = "7f3d20daed92a9f052113f5230cc090427a27c05a306a18c90e4adf03cbb63a9"; }
    { policy = "cargo-machete/unused-dependency"; subject = "crates/hunt-core/Cargo.toml"; digest = "ffb7d9e2cf67cb2c9128e03eee23fe18058147d1bb1ada6981fd71644ade73ef"; }
    { policy = "clippy/clippy::expect_used"; subject = "crates/hunt-core/src/datasource.rs"; digest = "ed07569e4ee5d6dbc37eca8b1a52a8dfa94ca4bd86e2356152c96444f6950d9d"; }
    { policy = "clippy/clippy::expect_used"; subject = "crates/hunt-core/src/host.rs"; digest = "95980a3193773a4f2d78588cbaba1be4a1db9e44e62ae1f98feebc6ec234b8ce"; }
    { policy = "clippy/clippy::expect_used"; subject = "crates/hunt-core/src/scaffold.rs"; digest = "ec925a904e0baba143702991fd0a2b4c6ce250474c65cda2b0936ca3b4ebc6e0"; }
    { policy = "clippy/clippy::expect_used"; subject = "crates/hunt-core/src/trace.rs"; digest = "6aaea75218c310967066c6941c0f28358a8bc3d844b8fcef13b70627ff7aabda"; }
    { policy = "clippy/clippy::unwrap_used"; subject = "crates/hunt-core/src/services.rs"; digest = "ed130d8a228c6890f1a5c0b856077e11ef2427df49f1c3169493a67f71795473"; }
    { policy = "clippy/clippy::unwrap_used"; subject = "crates/hunt-core/src/snapshots.rs"; digest = "658ae532e3a394cc7a9bd62352ab137c654ce0974de9332eda3ad3683f904f17"; }
    { policy = "deadnix/unused-lambda-pattern"; subject = "flake.nix"; digest = "a72242f039c0dd87ddf3fc07ecf72ecae06eb62fbd87ab313226a8ac7d744124"; }
    { policy = "nixfmt/nixfmt"; subject = "flake.nix"; digest = "60c80c6b780d60b4ffd6036c70567a51d73fdff6ce7c17e2d0fc19db07ba2cd0"; }
    { policy = "nixfmt/nixfmt"; subject = "nix/package.nix"; digest = "9012a0dacf0e101837da409e9eec8a06eb6eecff95eada885e5a403472d45229"; }
    { policy = "rustfmt/rustfmt"; subject = "crates/hunt-cli/src/main.rs"; digest = "d4445e2145fe1ce50589967ed68ca85fac83da56bb5dc3e340008383a5abb938"; }
    { policy = "rustfmt/rustfmt"; subject = "crates/hunt-cli/src/select_cmd.rs"; digest = "ef2de571b322d7721600235ecaba3a398140928dc8f27024b05cf5d86fa9880f"; }
    { policy = "rustfmt/rustfmt"; subject = "crates/hunt-cli/tests/scaffold.rs"; digest = "05d4c99074ead39ce98b37f4daee144cbaf9e7126bdfa3526020973261b018d5"; }
    { policy = "rustfmt/rustfmt"; subject = "crates/hunt-core/src/browser.rs"; digest = "c4b00f0660c71919ddd13238ae176f1d41d70a219001e1528bab09715544b4a4"; }
    { policy = "rustfmt/rustfmt"; subject = "crates/hunt-core/src/config.rs"; digest = "e90777d8c5d50e82876e0eec4682584a15000b7645843cc1d0542b18785c859e"; }
    { policy = "rustfmt/rustfmt"; subject = "crates/hunt-core/src/datasource.rs"; digest = "d9649cd5203c0036ce95dfda1e5c5470cc66ca24ce6714890defde682c72bba6"; }
    { policy = "rustfmt/rustfmt"; subject = "crates/hunt-core/src/explore.rs"; digest = "e6844d1475b8b5750626f5cc8941154a096b7090499af482d9ec3536d1f7216a"; }
    { policy = "rustfmt/rustfmt"; subject = "crates/hunt-core/src/host.rs"; digest = "f75c6456e4f3df63997bf5e2e2715fb763b0b63f864180fc7023f6f11f7bcdd6"; }
    { policy = "rustfmt/rustfmt"; subject = "crates/hunt-core/src/mapping.rs"; digest = "6e46c0e5f18016f109cb43f968a5f7ad691030c705cf8c32e3c76f740eae41ff"; }
    { policy = "rustfmt/rustfmt"; subject = "crates/hunt-core/src/messages.rs"; digest = "3b5f78b0810922139d51689bb053a1812ac1ceb8929c3a8e8442f468dbc082e6"; }
    { policy = "rustfmt/rustfmt"; subject = "crates/hunt-core/src/runner.rs"; digest = "d72abd5488f01a4e6a0d2a57fc06f284bd17f2320b5d58b36ca421a0b32a81fb"; }
    { policy = "rustfmt/rustfmt"; subject = "crates/hunt-core/src/select.rs"; digest = "7c22ae1e39508c0742af8986a8a49238bb3fceec351fc51cf814c581c79f3831"; }
    { policy = "rustfmt/rustfmt"; subject = "crates/hunt-core/src/services.rs"; digest = "a03179c128f64bbebb3ad7bd7eea76f86a2b239371b422ebb51d74fe6aad75af"; }
    { policy = "rustfmt/rustfmt"; subject = "crates/hunt-core/src/snapshots.rs"; digest = "087c31cd1540b2f04c06cfeebf3668d133d377c66af281e1e21aa47bb9ead4a5"; }
    { policy = "rustfmt/rustfmt"; subject = "crates/hunt-core/src/suite.rs"; digest = "1f25d9bc2af6559e7be6a5d40e88020443a790ea30442ff5a53e73961d4df38c"; }
    { policy = "rustfmt/rustfmt"; subject = "crates/hunt-core/src/trace.rs"; digest = "5e8aeb8b5197e42fd3ac87eaa2ad376b676e9a9caf594fcfd9bd6e895592034f"; }
    { policy = "rustfmt/rustfmt"; subject = "crates/hunt-core/tests/datasource_pg.rs"; digest = "01341a5c01d377abe134e0c8e735c9ec56e2764eacdc4cb636dfe4918eeaaec2"; }
    { policy = "rustfmt/rustfmt"; subject = "crates/hunt-remote/src/client.rs"; digest = "b43847633964319711de0c6fdd5f51f89f7df98eaf3e3c5fee0cc3dfcc95ff05"; }
    { policy = "rustfmt/rustfmt"; subject = "crates/hunt-remote/src/sync.rs"; digest = "214c186755fe42a6839f4a65e5913e14712079f14766ea9253e4351d9eab9c51"; }
    { policy = "rustfmt/rustfmt"; subject = "crates/hunt-remote/src/wire.rs"; digest = "a8482c4c1673a17efc6b684deb09a623b743c46f533abcbf53c809f029b0efcb"; }
    { policy = "rustfmt/rustfmt"; subject = "crates/hunt-server/src/html.rs"; digest = "b2e494ebf527f348bace14b2aefbbec4b32be3e15c4676a20f953fb69cdb367a"; }
    { policy = "rustfmt/rustfmt"; subject = "crates/hunt-server/src/lib.rs"; digest = "d2924ec1e2b0adc3da3bc1a892cf8a62a1d5635d4c87b2f51573ed8af844c77a"; }
    { policy = "rustfmt/rustfmt"; subject = "crates/hunt-server/src/map.rs"; digest = "8f16bb4d078ec9b0778f137d19ded17437377a25d05f8e4f229dd663997cf12e"; }
    { policy = "rustfmt/rustfmt"; subject = "crates/hunt-server/src/model.rs"; digest = "b83dc0540c6ff0908c7136bd073e4a7b3ebe5be0debb762f6361eacfe2f70359"; }
    { policy = "rustfmt/rustfmt"; subject = "crates/hunt-server/src/overview.rs"; digest = "56abf5357f44e9df2c27fff63afac3eaa3f21b05e428a6058d3bceab336dff85"; }
    { policy = "rustfmt/rustfmt"; subject = "crates/hunt-server/src/store.rs"; digest = "c100d4ead5e473e887eaca4ce7e5f179b25c30e75842cff2958626a1442888a9"; }
  ];
}
