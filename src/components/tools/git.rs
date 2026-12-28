//! `git.read` (R12/R16): three read-only git views over one resource domain (the repository
//! root).
//!
//! The verb set is closed — `status`, a bounded `log`, and `show <rev>:<path>` — and the tool
//! builds the argv itself from validated arguments: `git`, `--no-pager`, `-C <canonical root>`,
//! then the verb. It executes through the same [`Process`] contract as `process.run`, with a
//! scrubbed environment (`GIT_PAGER=cat`, no terminal prompt, no optional locks) and the run's
//! output cap. No shell is involved, and no verb can write to the repository.

use std::future::Future;
use std::path::{Component, Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

use serde_json::{json, Map, Value};
use tokio_util::sync::CancellationToken;

use crate::components::tools::process::{
    check_executable, invalid_input, reject_timeout, result_value, scrubbed_env, strict_object,
    string_field,
};
use crate::contracts::process::{Process, ProcessRequest};
use crate::contracts::tool::Tool;
use crate::domain::effect::Effect;
use crate::domain::error::{Error, ErrorCode};
use crate::domain::policy::ResourceLimits;
use crate::domain::tool::{ToolArguments, ToolId};

/// The one executable this tool may spawn (and the run must allow-list).
const GIT: &str = "git";
/// The most `log` entries one call may ask for.
const MAX_LOG_ENTRIES: u64 = 100;
/// The `log` bound when the model does not set one: never an unbounded history dump.
const DEFAULT_LOG_ENTRIES: u64 = 20;

/// `git.read`: read-only `status`, `log` and `show`.
pub struct GitReadTool {
    process: Arc<dyn Process>,
    id: ToolId,
}

impl GitReadTool {
    pub fn new(process: Arc<dyn Process>) -> Self {
        Self {
            process,
            id: ToolId::new("git.read"),
        }
    }
}

impl Tool for GitReadTool {
    fn id(&self) -> &ToolId {
        &self.id
    }
    fn name(&self) -> &str {
        "git.read"
    }
    fn description(&self) -> &str {
        "Read one of three read-only views of a repository: `status` (working tree, short), a \
         bounded `log` (`limit` entries, newest first) or `show` (the blob at `<rev>:<file>`). Use \
         it when you need the repository's state or history without changing it; do not use it to \
         commit, stage, checkout or run other git commands — the verb set is closed, there is no \
         shell, and nothing it runs can write to the repository."
    }
    fn effect(&self) -> Effect {
        Effect::read_only()
    }
    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "repository root, resolved and authorised before the call",
                },
                "verb": {
                    "type": "string",
                    "enum": ["status", "log", "show"],
                    "description": "the read-only view to run",
                },
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": MAX_LOG_ENTRIES,
                    "description": "how many log entries to return (verb `log` only)",
                },
                "rev": {
                    "type": "string",
                    "description": "revision to read from (verb `show` only)",
                },
                "file": {
                    "type": "string",
                    "description": "repository-relative file (verb `show` only)",
                },
            },
            "required": ["path", "verb"],
            "additionalProperties": false,
        })
    }
    fn execute<'a>(
        &'a self,
        args: &'a ToolArguments,
        limits: &'a ResourceLimits,
        cancel: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<Value, Error>> + Send + 'a>> {
        Box::pin(async move {
            let object = strict_object(args, &["path", "verb"], &["limit", "rev", "file"])?;
            let path = string_field(object, "path")?;
            let verb = string_field(object, "verb")?;

            if path.contains('\0') {
                return Err(invalid_input("nul_in_path", Some("path")));
            }
            if !Path::new(&path).is_absolute() {
                return Err(invalid_input("path_not_canonical", Some("path")));
            }
            check_executable(GIT, &limits.allowed_executables)?;

            let mut argv = vec![
                GIT.to_string(),
                "--no-pager".to_string(),
                "-C".to_string(),
                path.clone(),
            ];
            argv.extend(verb_arguments(&verb, object)?);

            let request = ProcessRequest {
                argv: argv.clone(),
                cwd: PathBuf::from(&path),
                env: git_env(),
                stdin: None,
                timeout: limits.process_timeout(),
                max_output_bytes: usize::try_from(limits.output_cap()).unwrap_or(usize::MAX),
                max_cpu_ms: limits.max_subprocess_cpu_ms,
                max_memory_bytes: limits.max_subprocess_memory_bytes,
            };
            let output = reject_timeout(self.process.run(request, cancel).await?)?;
            Ok(result_value(
                json!({ "verb": verb, "path": path, "argv": argv }),
                &output,
            ))
        })
    }
}

/// The verb-specific arguments, built here from validated inputs — never parsed out of a string
/// the model chose. Fields that belong to another verb are refused rather than ignored.
fn verb_arguments(verb: &str, object: &Map<String, Value>) -> Result<Vec<String>, Error> {
    match verb {
        "status" => {
            refuse_present(object, &["limit", "rev", "file"], "status")?;
            Ok(vec!["status".to_string(), "--short".to_string()])
        }
        "log" => {
            refuse_present(object, &["rev", "file"], "log")?;
            let limit = match object.get("limit") {
                None => DEFAULT_LOG_ENTRIES,
                Some(value) => {
                    let limit = value.as_u64().ok_or_else(|| {
                        invalid_input("limit_must_be_a_positive_integer", Some("limit"))
                    })?;
                    if limit == 0 || limit > MAX_LOG_ENTRIES {
                        return Err(invalid_input("limit_out_of_range", Some("limit")));
                    }
                    limit
                }
            };
            Ok(vec![
                "log".to_string(),
                "--no-color".to_string(),
                "-n".to_string(),
                limit.to_string(),
                "--format=%h %ad %s".to_string(),
                "--date=short".to_string(),
            ])
        }
        "show" => {
            refuse_present(object, &["limit"], "show")?;
            let rev = string_field(object, "rev")?;
            let file = string_field(object, "file")?;
            check_rev(&rev)?;
            check_file(&file)?;
            Ok(vec![
                "show".to_string(),
                "--no-color".to_string(),
                format!("{rev}:{file}"),
            ])
        }
        other => Err(Error::with_detail(
            ErrorCode::ToolInvalidInput,
            json!({ "reason": "unknown_verb", "field": "verb", "verb": other }),
        )),
    }
}

fn refuse_present(object: &Map<String, Value>, fields: &[&str], verb: &str) -> Result<(), Error> {
    for field in fields {
        if object.contains_key(*field) {
            return Err(Error::with_detail(
                ErrorCode::ToolInvalidInput,
                json!({
                    "reason": "field_not_allowed_for_verb",
                    "field": field,
                    "verb": verb,
                }),
            ));
        }
    }
    Ok(())
}

/// A revision must be a plain revision expression: no colon (it joins `<rev>:<path>`), no
/// leading dash (never an option), no whitespace or shell-special characters.
fn check_rev(rev: &str) -> Result<(), Error> {
    let allowed = |character: char| {
        character.is_ascii_alphanumeric()
            || matches!(
                character,
                '.' | '/' | '_' | '-' | '^' | '~' | '@' | '{' | '}' | '+'
            )
    };
    if rev.is_empty() || rev.len() > 128 || rev.starts_with('-') || !rev.chars().all(allowed) {
        return Err(invalid_input("invalid_revision", Some("rev")));
    }
    Ok(())
}

/// A file must stay repository-relative: no root, no `.`/`..`, no NUL, no colon (it joins
/// `<rev>:<path>`), no leading dash.
fn check_file(file: &str) -> Result<(), Error> {
    if file.is_empty() || file.contains('\0') || file.contains(':') || file.starts_with('-') {
        return Err(invalid_input("invalid_file", Some("file")));
    }
    let path = Path::new(file);
    if path.is_absolute()
        || path
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(invalid_input("invalid_file", Some("file")));
    }
    Ok(())
}

/// The git child environment: the scrubbed baseline plus "never page, never prompt, no optional
/// locks" (read-only verbs need no lock, and a blocked lock must not stall a run).
fn git_env() -> std::collections::BTreeMap<String, String> {
    let mut env = scrubbed_env();
    env.insert("GIT_PAGER".to_string(), "cat".to_string());
    env.insert("GIT_TERMINAL_PROMPT".to_string(), "0".to_string());
    env.insert("GIT_OPTIONAL_LOCKS".to_string(), "0".to_string());
    env
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::facades::process::RealProcess;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "innervate-git-tool-{}-{}",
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

    fn tool() -> GitReadTool {
        GitReadTool::new(Arc::new(RealProcess::new()))
    }

    fn run(tool: &dyn Tool, args: Value, limits: ResourceLimits) -> Result<Value, Error> {
        let arguments = ToolArguments::from_json(args);
        runtime().block_on(tool.execute(&arguments, &limits, CancellationToken::new()))
    }

    /// A one-commit repository, created directly (a test fixture, not the tool).
    fn repository(name: &str) -> PathBuf {
        let root = scratch(name);
        let git = |args: &[&str]| {
            let status = std::process::Command::new("git")
                .args([
                    "-c",
                    "user.name=fixture",
                    "-c",
                    "user.email=fixture@example.test",
                    "-C",
                ])
                .arg(&root)
                .args(args)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("HOME", &root)
                .status()
                .expect("run git for the fixture");
            assert!(status.success(), "fixture git {args:?} failed");
        };
        git(&["init", "-q"]);
        std::fs::write(root.join("a.txt"), b"hello from the fixture\n").unwrap();
        git(&["add", "a.txt"]);
        git(&["commit", "-q", "-m", "first commit"]);
        root
    }

    #[test]
    fn status_log_and_show_are_the_only_verbs() {
        let root = repository("reads");
        let path = root.to_string_lossy().into_owned();
        let tool = tool();

        let status = run(
            &tool,
            json!({ "path": path, "verb": "status" }),
            limits(&["git"]),
        )
        .expect("status");
        assert_eq!(status["exit_code"], 0);
        assert_eq!(status["argv"][0], "git");
        assert_eq!(status["argv"][1], "--no-pager");
        assert_eq!(status["argv"][2], "-C");
        assert_eq!(status["argv"][3], json!(path));
        assert_eq!(status["argv"][4], "status");

        let log = run(
            &tool,
            json!({ "path": path, "verb": "log", "limit": 1 }),
            limits(&["git"]),
        )
        .expect("log");
        assert!(log["stdout"].as_str().unwrap().contains("first commit"));
        assert!(log["argv"]
            .as_array()
            .unwrap()
            .iter()
            .any(|arg| arg == "-n"));

        let show = run(
            &tool,
            json!({ "path": path, "verb": "show", "rev": "HEAD", "file": "a.txt" }),
            limits(&["git"]),
        )
        .expect("show");
        assert_eq!(show["stdout"], "hello from the fixture\n");
    }

    #[test]
    fn unknown_verbs_and_foreign_fields_are_refused() {
        let root = repository("refusals");
        let path = root.to_string_lossy().into_owned();
        for args in [
            json!({ "path": path.clone(), "verb": "push" }),
            json!({ "path": path.clone(), "verb": "commit" }),
            json!({ "path": path.clone(), "verb": "status", "rev": "HEAD", "file": "a.txt" }),
            json!({ "path": path.clone(), "verb": "log", "file": "a.txt" }),
            json!({ "path": path.clone(), "verb": "log", "limit": 0 }),
            json!({ "path": path.clone(), "verb": "log", "limit": MAX_LOG_ENTRIES + 1 }),
            json!({ "path": path.clone(), "verb": "show", "rev": "HEAD:leak", "file": "a.txt" }),
            json!({ "path": path.clone(), "verb": "show", "rev": "HEAD", "file": "../leak" }),
            json!({ "path": path.clone(), "verb": "show", "rev": "HEAD", "file": "/etc/passwd" }),
            json!({ "path": "relative/repo", "verb": "status" }),
        ] {
            let error = run(&tool(), args.clone(), limits(&["git"])).unwrap_err();
            assert_eq!(
                error.code(),
                ErrorCode::ToolInvalidInput,
                "expected invalid input for {args}"
            );
        }
    }

    #[test]
    fn git_must_be_allow_listed_for_the_run() {
        let root = repository("not-allowed");
        let error = run(
            &tool(),
            json!({ "path": root.to_string_lossy(), "verb": "status" }),
            limits(&["echo"]),
        )
        .unwrap_err();
        assert_eq!(error.code(), ErrorCode::PolicyDenied);
        assert_eq!(error.detail().unwrap()["executable"], "git");
    }

    #[test]
    fn the_child_environment_never_pages_or_prompts() {
        let env = git_env();
        assert_eq!(env.get("GIT_PAGER").map(String::as_str), Some("cat"));
        assert_eq!(
            env.get("GIT_TERMINAL_PROMPT").map(String::as_str),
            Some("0")
        );
        assert!(!env.contains_key("HOME"), "nothing inherited (R21)");
    }
}
