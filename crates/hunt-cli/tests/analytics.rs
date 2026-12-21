//! `hunt analytics`: the telemetry opt-out, stored under XDG_CONFIG_HOME.

use std::process::Command;

fn hunt(config: &std::path::Path, args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_hunt"))
        .env_remove("DO_NOT_TRACK")
        .env_remove("SLOPKIT_ANALYTICS")
        .env("XDG_CONFIG_HOME", config.join("config"))
        .env("XDG_DATA_HOME", config.join("data"))
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn analytics_off_is_remembered() {
    let dir = std::env::temp_dir().join(format!("hunt-cli-analytics-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(hunt(&dir, &["analytics"]), "analytics: on\n");
    assert_eq!(hunt(&dir, &["analytics", "off"]), "analytics: off\n");
    assert_eq!(hunt(&dir, &["analytics"]), "analytics: off\n");
    assert!(dir.join("config/hunt/analytics.toml").exists());
    assert_eq!(hunt(&dir, &["analytics", "on"]), "analytics: on\n");

    let _ = std::fs::remove_dir_all(&dir);
}
