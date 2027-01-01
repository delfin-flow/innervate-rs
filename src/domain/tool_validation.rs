//! Pure tool-argument validation and process-output shaping shared by the tool families.
//!
//! These rules are deterministic and have no I/O or registry access: strict argument shape,
//! executable allow-list and shell refusal, deadline refusal, and the scrubbed child
//! environment. Moving them here keeps one definition across the process-backed tools.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{json, Map, Value};

use crate::contracts::process::ProcessOutput;
use crate::domain::error::{Error, ErrorCode};
use crate::domain::tool::ToolArguments;

const SHELLS: &[&str] = &[
    "sh", "bash", "zsh", "dash", "ksh", "ash", "csh", "tcsh", "fish",
];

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

pub fn argv_field(object: &Map<String, Value>) -> Result<Vec<String>, Error> {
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
pub fn cwd_field(object: &Map<String, Value>) -> Result<String, Error> {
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
    BTreeMap::from([
        (
            "PATH".to_string(),
            "/usr/local/bin:/usr/bin:/bin".to_string(),
        ),
        ("LC_ALL".to_string(), "C".to_string()),
    ])
}
