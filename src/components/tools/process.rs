//! `process.run` (R12/R16): one argv-only execution over one resource domain (the working
//! directory).
//!
//! The tool never builds a shell command line: `argv` is an array the OS receives literally, so
//! `|`, `>`, `$(…)` and quotes are ordinary characters. It refuses an empty argv, a shell
//! (`sh`/`bash`/`zsh`/`dash` and other common ones) even when the host allow-listed it, an
//! executable outside the run's allow-list (R13: the snapshot decides) and a working directory
//! the loop has not canonicalised and authorised (R14/R15).

use std::collections::BTreeMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

use serde_json::{json, Map, Value};
use tokio_util::sync::CancellationToken;

use crate::contracts::process::{Process, ProcessOutput, ProcessRequest};
use crate::contracts::tool::Tool;
use crate::domain::effect::Effect;
use crate::domain::error::{Error, ErrorCode};
use crate::domain::policy::ResourceLimits;
use crate::domain::tool::{ToolArguments, ToolId};

/// The shell names refused as `argv[0]`, whatever the allow-list says: R16 is "not `bash`
/// renamed", so a shell is a configuration error, not a capability.
const SHELLS: &[&str] = &[
    "sh", "bash", "zsh", "dash", "ksh", "ash", "csh", "tcsh", "fish",
];

/// `process.run`: run one allow-listed executable with explicit arguments.
pub struct ProcessRunTool {
    process: Arc<dyn Process>,
    id: ToolId,
}

impl ProcessRunTool {
    pub fn new(process: Arc<dyn Process>) -> Self {
        Self {
            process,
            id: ToolId::new("process.run"),
        }
    }
}

impl Tool for ProcessRunTool {
    fn id(&self) -> &ToolId {
        &self.id
    }
    fn name(&self) -> &str {
        "process.run"
    }
    fn description(&self) -> &str {
        "Run one program with explicit arguments. There is no shell: the `argv` array is passed to \
         the OS literally, so `|`, `>`, `$(…)`, `*` and quotes are ordinary characters and cannot \
         chain or redirect anything. Use it to run a build, a test or a repository command whose \
         executable the host allowed for this run; do not use it for file work (use fs.*), for \
         read-only git queries (use git.read) or for anything that needs shell syntax — compose \
         with more than one call instead."
    }
    fn effect(&self) -> Effect {
        // An allow-listed executable can do anything the host allowed it to do; the effect is
        // therefore the strongest class, never read-only (R11).
        Effect::destructive()
    }
    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "argv": {
                    "type": "array",
                    "items": { "type": "string" },
                    "minItems": 1,
                    "description": "program and arguments, in order; argv[0] must be allow-listed",
                },
                "cwd": {
                    "type": "string",
                    "description": "working directory, resolved and authorised before the call",
                },
            },
            "required": ["argv", "cwd"],
            "additionalProperties": false,
        })
    }
    fn resource_field(&self) -> Option<&'static str> {
        Some("cwd")
    }
    fn execute<'a>(
        &'a self,
        args: &'a ToolArguments,
        limits: &'a ResourceLimits,
        cancel: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<Value, Error>> + Send + 'a>> {
        Box::pin(async move {
            let object = strict_object(args, &["argv", "cwd"], &[])?;
            let argv = argv_field(object)?;
            let cwd = cwd_field(object)?;

            check_executable(&argv[0], &limits.allowed_executables)?;

            let request = ProcessRequest {
                argv: argv.clone(),
                cwd: PathBuf::from(&cwd),
                env: scrubbed_env(),
                stdin: None,
                timeout: limits.process_timeout(),
                max_output_bytes: usize::try_from(limits.output_cap()).unwrap_or(usize::MAX),
                max_cpu_ms: limits.max_subprocess_cpu_ms,
                max_memory_bytes: limits.max_subprocess_memory_bytes,
            };
            let output = reject_timeout(self.process.run(request, cancel).await?)?;
            Ok(result_value(json!({ "argv": argv, "cwd": cwd }), &output))
        })
    }
}

// ---------------------------------------------------------------------------
// Argument validation (strict: unknown and missing fields are invalid input)
// ---------------------------------------------------------------------------

pub(crate) fn invalid_input(reason: &str, field: Option<&str>) -> Error {
    Error::with_detail(
        ErrorCode::ToolInvalidInput,
        json!({ "reason": reason, "field": field }),
    )
}

pub(crate) fn policy_denied(reason: &str, detail: Value) -> Error {
    let mut object = json!({ "reason": reason });
    if let (Some(target), Some(extension)) = (object.as_object_mut(), detail.as_object()) {
        for (key, value) in extension {
            target.insert(key.clone(), value.clone());
        }
    }
    Error::with_detail(ErrorCode::PolicyDenied, object)
}

/// Accept an object with exactly the declared fields: every required field present, no unknown
/// field allowed (R12: a narrow, statically-checkable surface).
pub(crate) fn strict_object<'a>(
    args: &'a ToolArguments,
    required: &[&str],
    optional: &[&str],
) -> Result<&'a Map<String, Value>, Error> {
    let value = args.as_value();
    let Some(object) = value.as_object() else {
        return Err(invalid_input("arguments_must_be_an_object", None));
    };
    for key in required {
        if !object.contains_key(*key) {
            return Err(invalid_input("missing_field", Some(key)));
        }
    }
    for key in object.keys() {
        if !required.contains(&key.as_str()) && !optional.contains(&key.as_str()) {
            return Err(invalid_input("unknown_field", Some(key)));
        }
    }
    Ok(object)
}

pub(crate) fn string_field(object: &Map<String, Value>, key: &str) -> Result<String, Error> {
    object
        .get(key)
        .and_then(|value| value.as_str())
        .map(|value| value.to_string())
        .ok_or_else(|| invalid_input("field_must_be_a_string", Some(key)))
}

fn argv_field(object: &Map<String, Value>) -> Result<Vec<String>, Error> {
    let Some(values) = object.get("argv").and_then(|value| value.as_array()) else {
        return Err(invalid_input("field_must_be_an_array", Some("argv")));
    };
    if values.is_empty() {
        return Err(invalid_input("argv_empty", Some("argv")));
    }
    values
        .iter()
        .map(|value| {
            value
                .as_str()
                .map(|value| value.to_string())
                .ok_or_else(|| invalid_input("argv_must_contain_only_strings", Some("argv")))
        })
        .collect()
}

/// The working directory arrives canonical and absolute (the loop resolved it, R14/R15); a
/// relative value means the pipeline was bypassed, which is a refusal rather than a guess.
fn cwd_field(object: &Map<String, Value>) -> Result<String, Error> {
    let cwd = string_field(object, "cwd")?;
    if cwd.contains('\0') {
        return Err(invalid_input("nul_in_path", Some("cwd")));
    }
    if !Path::new(&cwd).is_absolute() {
        return Err(invalid_input("cwd_not_canonical", Some("cwd")));
    }
    Ok(cwd)
}

/// The executable must be a bare name or an absolute path the run allow-listed, and never a
/// shell (R16). Checked before the supervisor is touched: a refusal runs nothing.
pub(crate) fn check_executable(
    executable: &str,
    allowed: &Option<Vec<String>>,
) -> Result<(), Error> {
    if executable.is_empty() {
        return Err(invalid_input("argv0_empty", Some("argv")));
    }
    let path = Path::new(executable);
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(executable);
    if SHELLS.contains(&name) {
        return Err(invalid_input("shell_refused", Some("argv")));
    }
    if executable.contains('/') && !path.is_absolute() {
        return Err(invalid_input("executable_not_a_bare_name", Some("argv")));
    }
    let permitted = allowed
        .as_ref()
        .is_some_and(|list| list.iter().any(|entry| entry == executable));
    if !permitted {
        return Err(policy_denied(
            "executable_not_allowed",
            json!({ "executable": executable, "kind": "executable_not_allowed" }),
        ));
    }
    Ok(())
}

/// A deadline is a typed failure, never a partial success (R20). Shared with `git.read` so no
/// process-backed tool can forget it.
pub(crate) fn reject_timeout(output: ProcessOutput) -> Result<ProcessOutput, Error> {
    if output.timed_out {
        return Err(Error::with_detail(
            ErrorCode::ToolFailed,
            json!({ "kind": "process_timeout" }),
        ));
    }
    Ok(output)
}

/// The published result of a supervised run: the streams, the exit status and the truncation
/// facts. A non-zero exit is a completed run, not a tool failure (the command ran and said no).
pub(crate) fn result_value(prefix: Value, output: &ProcessOutput) -> Value {
    let mut object = match prefix {
        Value::Object(object) => object,
        other => {
            let mut object = Map::new();
            object.insert("context".to_string(), other);
            object
        }
    };
    object.insert("exit_code".to_string(), json!(output.exit_code));
    object.insert("stdout".to_string(), json!(output.stdout));
    object.insert("stderr".to_string(), json!(output.stderr));
    object.insert(
        "stdout_truncated".to_string(),
        json!(output.stdout_truncated),
    );
    object.insert(
        "stderr_truncated".to_string(),
        json!(output.stderr_truncated),
    );
    object.insert("success".to_string(), json!(output.exit_code == Some(0)));
    Value::Object(object)
}

/// The scrubbed child environment (R21): nothing inherited, no credentials, a host-chosen PATH.
pub(crate) fn scrubbed_env() -> BTreeMap<String, String> {
    crate::facades::process::scrubbed_env()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::tool::ToolCatalog;
    use crate::facades::process::RealProcess;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "innervate-proc-tool-{}-{}",
            std::process::id(),
            name
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create scratch dir");
        std::fs::canonicalize(dir).expect("canonical scratch dir")
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("runtime")
    }

    fn limits(executables: &[&str]) -> ResourceLimits {
        ResourceLimits {
            allowed_executables: Some(executables.iter().map(|name| name.to_string()).collect()),
            ..ResourceLimits::default()
        }
    }

    fn run(
        tool: &dyn Tool,
        args: Value,
        limits: ResourceLimits,
        cancel: CancellationToken,
    ) -> Result<Value, Error> {
        let arguments = ToolArguments::from_json(args);
        runtime().block_on(tool.execute(&arguments, &limits, cancel))
    }

    fn tool() -> ProcessRunTool {
        ProcessRunTool::new(Arc::new(RealProcess::new()))
    }

    #[test]
    fn runs_an_allow_listed_executable_with_a_canonical_cwd() {
        let root = scratch("runs");
        let output = run(
            &tool(),
            json!({ "argv": ["echo", "hello"], "cwd": root.to_string_lossy() }),
            limits(&["echo"]),
            CancellationToken::new(),
        )
        .expect("run");

        assert_eq!(output["stdout"], "hello\n");
        assert_eq!(output["exit_code"], 0);
        assert_eq!(output["success"], true);
        assert_eq!(output["cwd"], json!(root.to_string_lossy()));
    }

    #[test]
    fn shell_metacharacters_are_passed_literally() {
        let root = scratch("literal");
        let output = run(
            &tool(),
            json!({
                "argv": ["echo", "$(id)", "|", "cat", ">/tmp/never"],
                "cwd": root.to_string_lossy(),
            }),
            limits(&["echo"]),
            CancellationToken::new(),
        )
        .expect("run");

        assert_eq!(output["stdout"], "$(id) | cat >/tmp/never\n");
    }

    #[test]
    fn a_shell_is_refused_even_when_allow_listed() {
        let root = scratch("shell");
        for shell in ["sh", "bash", "dash", "/bin/sh"] {
            let error = run(
                &tool(),
                json!({ "argv": [shell, "-c", "true"], "cwd": root.to_string_lossy() }),
                limits(&[shell]),
                CancellationToken::new(),
            )
            .unwrap_err();
            assert_eq!(error.code(), ErrorCode::ToolInvalidInput, "for {shell}");
            assert_eq!(error.detail().unwrap()["reason"], "shell_refused");
        }
    }

    #[test]
    fn an_executable_outside_the_allow_list_is_policy_denied() {
        let root = scratch("allow");
        let error = run(
            &tool(),
            json!({ "argv": ["echo", "hello"], "cwd": root.to_string_lossy() }),
            limits(&["true"]),
            CancellationToken::new(),
        )
        .unwrap_err();
        assert_eq!(error.code(), ErrorCode::PolicyDenied);
        assert_eq!(error.detail().unwrap()["kind"], "executable_not_allowed");

        // No allow-list at all is the fail-closed default: nothing may run.
        let error = run(
            &tool(),
            json!({ "argv": ["echo", "hello"], "cwd": root.to_string_lossy() }),
            ResourceLimits::default(),
            CancellationToken::new(),
        )
        .unwrap_err();
        assert_eq!(error.code(), ErrorCode::PolicyDenied);
    }

    #[test]
    fn invalid_arguments_are_refused_before_anything_runs() {
        let root = scratch("invalid");
        let cwd = root.to_string_lossy();
        for args in [
            json!({ "argv": [], "cwd": cwd }),
            json!({ "argv": ["echo"], "cwd": "relative/path" }),
            json!({ "argv": ["echo", 4], "cwd": cwd }),
            json!({ "argv": "echo", "cwd": cwd }),
            json!({ "argv": ["echo"] }),
            json!({ "argv": ["echo"], "cwd": cwd, "env": {} }),
            json!({ "argv": ["bin/echo"], "cwd": cwd }),
        ] {
            let error = run(
                &tool(),
                args.clone(),
                limits(&["echo", "bin/echo"]),
                CancellationToken::new(),
            )
            .unwrap_err();
            assert_eq!(
                error.code(),
                ErrorCode::ToolInvalidInput,
                "expected invalid input for {args}"
            );
        }
    }

    #[test]
    fn a_timeout_is_a_typed_failure_not_an_empty_success() {
        let root = scratch("timeout");
        let limits = ResourceLimits {
            process_timeout_ms: Some(50),
            ..limits(&["sleep"])
        };
        let error = run(
            &tool(),
            json!({ "argv": ["sleep", "30"], "cwd": root.to_string_lossy() }),
            limits,
            CancellationToken::new(),
        )
        .unwrap_err();
        assert_eq!(error.code(), ErrorCode::ToolFailed);
        assert_eq!(error.detail().unwrap()["kind"], "process_timeout");
    }

    #[test]
    fn a_cancel_is_reported_as_cancelled() {
        let root = scratch("cancel");
        let tool = tool();
        let limits = limits(&["sleep"]);
        let arguments = ToolArguments::from_json(
            json!({ "argv": ["sleep", "30"], "cwd": root.to_string_lossy() }),
        );
        let cancel = CancellationToken::new();
        let token = cancel.clone();

        let error = runtime()
            .block_on(async move {
                let trigger = tokio::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                    token.cancel();
                });
                let result = tool.execute(&arguments, &limits, cancel).await;
                trigger.await.ok();
                result
            })
            .unwrap_err();
        assert_eq!(error.code(), ErrorCode::Cancelled);
    }

    #[test]
    fn the_output_cap_comes_from_the_run_limits() {
        let root = scratch("cap");
        let limits = ResourceLimits {
            max_output_bytes: Some(8),
            ..limits(&["echo"])
        };
        let output = run(
            &tool(),
            json!({ "argv": ["echo", "0123456789"], "cwd": root.to_string_lossy() }),
            limits,
            CancellationToken::new(),
        )
        .expect("run");
        assert_eq!(output["stdout"], "01234567");
        assert_eq!(output["stdout_truncated"], true);
    }

    #[test]
    fn the_tool_catalogue_publishes_one_verb_over_one_resource_domain() {
        let catalog = ToolCatalog::new().with(Arc::new(tool()));
        let declared = catalog.get("process.run").expect("registered");
        assert!(declared.description().contains("Use it"));
        assert!(declared.description().contains("do not use"));
        assert!(declared.description().contains("no shell"));
        assert_eq!(declared.resource_field(), Some("cwd"));
        assert_eq!(declared.input_schema()["additionalProperties"], false);
    }
}
