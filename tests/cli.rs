//! The fast surface lock (R29): in-process assertions on the binary's CLI surface.
//!
//! This runs in `just check`; the interprocess and protocol cases live in the TypeScript
//! suite under `tests/integration/`. The split is "in-process surface" vs "outside the
//! binary" — neither duplicates the other's assertions.

use assert_cmd::Command;
use predicates::prelude::*;

fn bin() -> Command {
    Command::cargo_bin("innervate").expect("binary builds")
}

#[test]
fn help_lists_the_command_set() {
    bin()
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("Usage:"))
        .stdout(predicate::str::contains("run"))
        .stdout(predicate::str::contains("start"))
        .stdout(predicate::str::contains("stop"))
        .stdout(predicate::str::contains("cancel"))
        .stdout(predicate::str::contains("status"))
        .stdout(predicate::str::contains("tools"))
        .stdout(predicate::str::contains("sessions"));
}

#[test]
fn version_prints_the_crate_version() {
    bin()
        .arg("--version")
        .assert()
        .success()
        .stdout(predicate::str::contains(env!("CARGO_PKG_VERSION")));
}

#[test]
fn unknown_flag_is_a_usage_error() {
    bin()
        .arg("--definitely-not-a-flag")
        .assert()
        .code(2)
        .stderr(predicate::str::is_empty().not());
}

#[test]
fn missing_run_prompt_is_a_usage_error_never_a_hang() {
    // `run` with no prompt and empty (non-tty) stdin must fail fast with exit 2 (R1).
    bin()
        .args(["run"])
        .write_stdin("")
        .assert()
        .code(2)
        .stderr(predicate::str::contains("prompt"));
}

#[test]
fn cancel_without_a_run_id_is_a_usage_error() {
    bin().arg("cancel").assert().code(2);
}

#[test]
fn start_with_a_missing_config_file_is_a_config_error() {
    bin()
        .args(["start", "--config", "/nonexistent/innervate-config.toml"])
        .assert()
        .code(3)
        .stderr(predicate::str::contains("config file not found"));
}

#[test]
fn start_with_malformed_config_is_a_config_error() {
    let dir = std::env::temp_dir().join(format!("innervate-cli-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("config.toml");
    std::fs::write(&path, "provider_model_id = [unclosed\n").expect("write config");
    bin()
        .args(["start", "--config", path.to_str().unwrap()])
        .assert()
        .code(3)
        .stderr(predicate::str::contains("malformed config"));
}
