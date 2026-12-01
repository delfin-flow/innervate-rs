//! S4d: the kernel boundary (R15/D12), tested from outside the string/capability checks.
//!
//! Three cases, in the order that makes the claim credible:
//!
//! 1. **The kernel refuses an escape.** A child process (this test binary re-executed, because a
//!    test cannot confine its own worker thread without poisoning the pool) applies the ruleset and
//!    then opens a path outside every allowed root. The refusal must come from the OS
//!    (`PermissionDenied`), not from `fs.rs`/the loop: the opener here is plain `std::fs`.
//! 2. **The confined daemon still serves.** The real binary starts with `confinement = "landlock"`,
//!    answers `runtime.status` over the socket, reports `confined`, and shuts down cleanly — the
//!    socket, lock, temp root and policy roots are all inside the ruleset.
//! 3. **Required confinement fails closed.** A policy that demands confinement without a boundary
//!    (`allowed_roots` absent) refuses to start instead of serving unbounded.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::json;

use innervate_rs::contracts::confinement::Confinement;
use innervate_rs::domain::confinement::{ConfinementRules, ConfinementState, ConfinementStatus};
use innervate_rs::domain::policy::PolicySnapshot;
use innervate_rs::domain::protocol::{Envelope, EnvelopePayload, Hello, PROTOCOL_VERSION};
use innervate_rs::facades::confinement::LandlockConfinement;

/// Marks the re-executed child; unset in a normal test run.
const PROBE_ENV: &str = "INNERVATE_LANDLOCK_PROBE";
/// The single allowed root handed to the child.
const PROBE_ROOT_ENV: &str = "INNERVATE_LANDLOCK_PROBE_ROOT";

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("innervate-conf-{}-{}", std::process::id(), name));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create fixture root");
    std::fs::canonicalize(dir).expect("canonical fixture root")
}

// ---------------------------------------------------------------------------
// 1. The kernel refuses an open outside the allowed roots
// ---------------------------------------------------------------------------

/// The child half of [`the_kernel_refuses_an_escape_outside_the_allowed_roots`]. It is a no-op in a
/// normal run; the parent re-executes the test binary with `--exact` and `PROBE_ENV` set.
#[test]
fn landlock_escape_probe_child() {
    if std::env::var_os(PROBE_ENV).is_none() {
        return;
    }
    let root = PathBuf::from(std::env::var(PROBE_ROOT_ENV).expect("probe root"));
    let policy = PolicySnapshot {
        allowed_roots: Some(vec![root.to_string_lossy().into_owned()]),
        ..PolicySnapshot::default()
    };
    let rules = ConfinementRules::from_policy(&policy, &root, &root, true).expect("rules");

    let backend = LandlockConfinement::new();
    let status = match backend.apply(&rules) {
        Ok(status) => status,
        Err(error) => {
            let detail = error.detail().cloned().unwrap_or_default();
            if detail["kind"] == "confinement_required_unavailable" {
                println!("INNERVATE_PROBE_UNAVAILABLE {detail}");
                return;
            }
            panic!("confinement failed for a reason other than an absent kernel: {error}");
        }
    };
    assert!(
        matches!(
            status.state,
            ConfinementState::Confined | ConfinementState::Partial
        ),
        "expected an enforced ruleset, got {status:?}"
    );

    // Inside the allowed root: the same std::fs calls must work after `restrict_self`.
    let inside = root.join("probe-inside.txt");
    std::fs::write(&inside, b"ok").expect("write inside the allowed root");
    assert_eq!(std::fs::read(&inside).expect("read inside"), b"ok");

    // Outside every allowed root: the kernel must refuse the open itself.
    let outside = std::env::current_exe().expect("current exe");
    assert!(
        !outside.starts_with(&root),
        "the probe target must live outside the allowed root"
    );
    match std::fs::File::open(&outside) {
        Err(error) => assert_eq!(
            error.kind(),
            std::io::ErrorKind::PermissionDenied,
            "the open failed, but not because the kernel refused it: {error}"
        ),
        Ok(_) => panic!(
            "the kernel did not refuse an open outside every allowed root: {}",
            outside.display()
        ),
    }

    println!("INNERVATE_PROBE_CONFINED abi={:?}", status.abi);
}

#[test]
fn the_kernel_refuses_an_escape_outside_the_allowed_roots() {
    let dir = scratch("escape");
    let root = dir.join("work");
    std::fs::create_dir_all(&root).expect("create allowed root");

    let output = Command::new(std::env::current_exe().expect("current exe"))
        .args([
            "--exact",
            "landlock_escape_probe_child",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(PROBE_ENV, "1")
        .env(PROBE_ROOT_ENV, &root)
        .output()
        .expect("re-execute the test binary as the confined probe");

    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(
        output.status.success(),
        "the confined probe failed:\n{stdout}\n{stderr}"
    );

    if stdout.contains("INNERVATE_PROBE_UNAVAILABLE") {
        // Never a silent pass: the claim is untested on this kernel and the test says so.
        eprintln!(
            "SKIP the kernel-refusal case: Landlock is not available on this kernel\n{stdout}"
        );
        return;
    }
    assert!(
        stdout.contains("INNERVATE_PROBE_CONFINED"),
        "the probe did not report a confined run:\n{stdout}\n{stderr}"
    );
}

// ---------------------------------------------------------------------------
// 2. The daemon still serves the socket while confined
// ---------------------------------------------------------------------------

fn write_config(dir: &Path, roots: Option<&Path>, require_confinement: bool) -> (PathBuf, PathBuf) {
    let policy_path = dir.join("policy.toml");
    let mut policy = String::new();
    if let Some(root) = roots {
        policy.push_str(&format!("allowed_roots = [\"{}\"]\n", root.display()));
    }
    if require_confinement {
        policy.push_str("require_confinement = true\n");
    }
    std::fs::write(&policy_path, policy).expect("write policy");

    let config_path = dir.join("config.toml");
    std::fs::write(
        &config_path,
        format!(
            "confinement = \"landlock\"\npolicy_profile_path = \"{}\"\n",
            policy_path.display()
        ),
    )
    .expect("write config");
    (config_path, policy_path)
}

fn wait_for_socket(socket: &Path, child: &mut Child) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if socket.exists() {
            return true;
        }
        if let Ok(Some(status)) = child.try_wait() {
            panic!("the daemon exited before binding the socket: {status}");
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    false
}

fn send_frame(stream: &mut UnixStream, envelope: &Envelope) {
    let bytes = serde_json::to_vec(envelope).expect("encode envelope");
    stream
        .write_all(&(bytes.len() as u32).to_be_bytes())
        .expect("write frame length");
    stream.write_all(&bytes).expect("write frame");
}

fn receive_frame(stream: &mut UnixStream) -> Envelope {
    let mut header = [0u8; 4];
    stream.read_exact(&mut header).expect("read frame length");
    let len = u32::from_be_bytes(header) as usize;
    let mut body = vec![0u8; len];
    stream.read_exact(&mut body).expect("read frame body");
    serde_json::from_slice(&body).expect("parse envelope")
}

fn hello() -> Envelope {
    Envelope::hello(Hello {
        protocol_version: PROTOCOL_VERSION,
        instance_id: None,
        features: vec![],
        max_frame: innervate_rs::domain::protocol::DEFAULT_MAX_FRAME as u32,
    })
}

#[test]
fn the_daemon_serves_the_socket_while_confined() {
    let dir = scratch("daemon");
    let work = dir.join("work");
    std::fs::create_dir_all(&work).expect("create allowed root");
    let runtime_dir = dir.join("runtime");
    std::fs::create_dir_all(&runtime_dir).expect("create runtime dir");
    let (config_path, _) = write_config(&dir, Some(&work), false);

    let mut child = Command::new(env!("CARGO_BIN_EXE_innervate"))
        .args(["start", "--config", config_path.to_str().unwrap()])
        .env("XDG_RUNTIME_DIR", &runtime_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn the daemon");

    let socket_path = runtime_dir
        .join("innervate")
        .join("v1")
        .join("control.sock");
    if !wait_for_socket(&socket_path, &mut child) {
        let _ = child.kill();
        let mut stderr = String::new();
        if let Some(mut pipe) = child.stderr.take() {
            let _ = pipe.read_to_string(&mut stderr);
        }
        panic!(
            "the daemon never bound {}:\n{stderr}",
            socket_path.display()
        );
    }

    let mut stream = UnixStream::connect(&socket_path).expect("connect to the confined daemon");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("read timeout");
    send_frame(&mut stream, &hello());
    let server = receive_frame(&mut stream);
    assert!(
        matches!(server.payload, EnvelopePayload::Hello(_)),
        "the confined daemon must complete the handshake"
    );

    send_frame(
        &mut stream,
        &Envelope::request(1, "runtime.status", Some(json!({}))),
    );
    let status = receive_frame(&mut stream);
    let result = match status.payload {
        EnvelopePayload::Result { result, .. } => result,
        other => panic!("runtime.status returned {other:?}"),
    };
    let confinement = &result["confinement"];
    let state = confinement["state"].as_str().unwrap_or("");
    if state == "unavailable" {
        eprintln!(
            "SKIP the confined-daemon case: Landlock is not available on this kernel ({confinement})"
        );
    } else {
        assert_eq!(
            state, "confined",
            "the daemon reports the kernel's state: {confinement}"
        );
        assert!(
            confinement["abi"].as_u64().unwrap_or(0) >= 1,
            "a confined daemon reports the negotiated Landlock ABI: {confinement}"
        );
    }

    // The socket still works for a command that is not the status query.
    send_frame(
        &mut stream,
        &Envelope::request(2, "tools.list", Some(json!({}))),
    );
    let tools = receive_frame(&mut stream);
    assert!(
        matches!(tools.payload, EnvelopePayload::Result { .. }),
        "tools.list must answer while confined"
    );

    send_frame(
        &mut stream,
        &Envelope::request(3, "runtime.stop", Some(json!({}))),
    );
    let stopped = receive_frame(&mut stream);
    assert!(matches!(stopped.payload, EnvelopePayload::Result { .. }));

    let status = child.wait().expect("wait for the daemon");
    assert!(
        status.success(),
        "the confined daemon must exit cleanly on runtime.stop: {status}"
    );
    assert!(
        !socket_path.exists(),
        "a clean exit unlinks the control socket even when confined (R4)"
    );
}

// ---------------------------------------------------------------------------
// 3. A policy that requires confinement refuses to start without a boundary
// ---------------------------------------------------------------------------

#[test]
fn required_confinement_without_a_boundary_fails_closed() {
    let dir = scratch("required");
    let runtime_dir = dir.join("runtime");
    std::fs::create_dir_all(&runtime_dir).expect("create runtime dir");
    // No `allowed_roots`: the policy demands confinement, but there is nothing to confine to.
    let (config_path, _) = write_config(&dir, None, true);

    let output = Command::new(env!("CARGO_BIN_EXE_innervate"))
        .args(["start", "--config", config_path.to_str().unwrap()])
        .env("XDG_RUNTIME_DIR", &runtime_dir)
        .stdin(Stdio::null())
        .output()
        .expect("run the daemon");

    assert!(
        !output.status.success(),
        "a policy that demands confinement must not start unbounded"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("allowed_roots"),
        "the refusal names the missing boundary: {stderr}"
    );
    assert!(
        !runtime_dir
            .join("innervate")
            .join("v1")
            .join("control.sock")
            .exists(),
        "the socket must never bind when confinement cannot be enforced"
    );
}

/// The status type is what the host sees; a default-constructed one must not claim confinement.
#[test]
fn the_default_status_is_honest_about_being_unconfined() {
    let status = ConfinementStatus::off();
    assert_eq!(status.state, ConfinementState::Off);
    assert!(status.abi.is_none());
}
