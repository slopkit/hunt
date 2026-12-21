//! `hunt init` and `hunt create`: the files they write and the questions they ask.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

fn hunt() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_hunt"));
    command.env("DO_NOT_TRACK", "1");
    command
}

struct Project(PathBuf);

impl Project {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("hunt-cli-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn dir(&self) -> &Path {
        &self.0
    }

    fn init(&self) {
        let out = self.run(&["init", "--yes"]);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn run(&self, args: &[&str]) -> Output {
        hunt().arg("-C").arg(&self.0).args(args).output().unwrap()
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).to_string()
}

#[test]
fn init_writes_a_hunt_toml() {
    let project = Project::new("init-default");
    project.init();
    let path = project.dir().join("hunt.toml");
    let config = hunt_core::config::Config::read(&path).unwrap();
    assert_eq!(config.features, PathBuf::from("features"));
    assert_eq!(config.steps, ["steps/**/*.ts"]);
    assert_eq!(config.runtime, ["node"]);
    assert!(config.server.is_none());
}

#[test]
fn init_asks_and_uses_the_answers() {
    let project = Project::new("init-answers");
    let mut child = hunt()
        .arg("-C")
        .arg(project.dir())
        .arg("init")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"deno run -A\nspec\nspec/steps/**/*.ts\n\n")
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    let config = hunt_core::config::Config::read(&project.dir().join("hunt.toml")).unwrap();
    assert_eq!(config.runtime, ["deno", "run", "-A"]);
    assert_eq!(config.features, PathBuf::from("spec"));
    assert_eq!(config.steps, ["spec/steps/**/*.ts"]);
    assert!(config.server.is_none());
}

#[test]
fn init_refuses_to_overwrite_without_force() {
    let project = Project::new("init-existing");
    project.init();
    let out = project.run(&["init", "--yes"]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("exists"), "{}", stderr(&out));
    let out = project.run(&["init", "--yes", "--force"]);
    assert!(out.status.success(), "{}", stderr(&out));
}

#[test]
fn create_scenario_and_step_follow_the_config() {
    let project = Project::new("create");
    project.init();

    let out = project.run(&["create", "scenario", "auth/sign-up"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let feature =
        std::fs::read_to_string(project.dir().join("features/auth/sign-up.feature")).unwrap();
    assert!(feature.contains("Feature: Sign up\n"));
    assert!(feature.contains("  Scenario: Sign up\n"));
    assert!(feature.contains("    Given a sign up\n"));

    let out = project.run(&["create", "step", "auth/sign-up"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let step = std::fs::read_to_string(project.dir().join("steps/auth/sign-up.ts")).unwrap();
    assert!(step.contains("Given(\"a sign up\""));
    assert!(step.contains("// Step definitions for auth/sign-up.ts."));

    let listed = project.run(&["list"]);
    assert!(listed.status.success(), "{}", stderr(&listed));
    let text = String::from_utf8_lossy(&listed.stdout);
    assert!(text.contains("Feature: Sign up"), "{text}");
    assert!(text.contains("Scenario: Sign up"), "{text}");
}

#[test]
fn create_refuses_an_existing_file_without_force() {
    let project = Project::new("create-existing");
    project.init();
    assert!(
        project
            .run(&["create", "scenario", "login"])
            .status
            .success()
    );
    let out = project.run(&["create", "scenario", "login"]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("--force"), "{}", stderr(&out));
    let out = project.run(&["create", "scenario", "login", "--force"]);
    assert!(out.status.success(), "{}", stderr(&out));
}

#[test]
fn create_refuses_a_path_that_escapes() {
    let project = Project::new("create-escape");
    project.init();
    let out = project.run(&["create", "step", "../outside"]);
    assert!(!out.status.success());
    assert!(
        stderr(&out).contains("must not contain"),
        "{}",
        stderr(&out)
    );
}

#[test]
fn create_works_from_a_child_directory() {
    let project = Project::new("create-child");
    project.init();
    let child = project.dir().join("features");
    std::fs::create_dir_all(&child).unwrap();
    let out = hunt()
        .arg("-C")
        .arg(&child)
        .args(["create", "scenario", "login"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(project.dir().join("features/login.feature").exists());
}

#[test]
fn create_tape_writes_a_listable_tape() {
    let project = Project::new("tape");
    project.init();

    let out = project.run(&["create", "tape", "cli/hello"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let tape = std::fs::read_to_string(project.dir().join("tapes/cli/hello.tape")).unwrap();
    assert!(tape.contains("Type \"echo hello\"\nEnter\nExpectExit 0\n"), "{tape}");

    let listed = project.run(&["tape", "list"]);
    assert!(listed.status.success(), "{}", stderr(&listed));
    let text = String::from_utf8_lossy(&listed.stdout);
    assert!(text.contains("$ echo hello"), "{text}");
    assert!(text.contains("Expect \"hello\""), "{text}");
}
