//! The narrow `fs.*` tool family (R12): `fs.list`, `fs.stat`, `fs.read`, `fs.write`,
//! `fs.write_tmp`.
//!
//! Each tool declares one verb over one resource domain, states when to use and when not to use
//! it, validates its arguments strictly (`tool_invalid_input` on an unknown or missing field) and
//! executes through the [`Fs`] contract. The run loop canonicalises every `path` argument and
//! authorises the result *before* the tool runs (R14/R15); the tool therefore receives a canonical
//! absolute path and never re-derives authority from it.

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use serde_json::{json, Map, Value};
use tokio_util::sync::CancellationToken;

use crate::contracts::fs::Fs;
use crate::contracts::tool::Tool;
use crate::contracts::tool::ToolCatalog;
use crate::domain::effect::Effect;
use crate::domain::error::{Error, ErrorCode};
use crate::domain::policy::ResourceLimits;
use crate::domain::tool::{ToolArguments, ToolId};

/// Build the `fs.*` tool set over one `Fs` facade. `temp_root` is the run-scoped directory
/// `fs.write_tmp` writes into (granted by the host at construction, never by the model).
pub fn fs_tools(fs: Arc<dyn Fs>, temp_root: PathBuf) -> Vec<Arc<dyn Tool>> {
    let temp_root = Arc::new(temp_root);
    vec![
        Arc::new(FsListTool {
            fs: fs.clone(),
            id: ToolId::new("fs.list"),
        }),
        Arc::new(FsStatTool {
            fs: fs.clone(),
            id: ToolId::new("fs.stat"),
        }),
        Arc::new(FsReadTool {
            fs: fs.clone(),
            id: ToolId::new("fs.read"),
        }),
        Arc::new(FsWriteTool {
            fs: fs.clone(),
            id: ToolId::new("fs.write"),
        }),
        Arc::new(FsWriteTmpTool {
            fs,
            temp_root,
            sequence: AtomicU64::new(0),
            id: ToolId::new("fs.write_tmp"),
        }),
    ]
}

/// Build a catalogue from `fs_tools` alone (tests and embedders that do not want the demo set).
pub fn fs_catalog(fs: Arc<dyn Fs>, temp_root: PathBuf) -> ToolCatalog {
    fs_tools(fs, temp_root)
        .into_iter()
        .fold(ToolCatalog::new(), |catalog, tool| catalog.with(tool))
}

// ---------------------------------------------------------------------------
// Argument validation (strict: unknown and missing fields are invalid input)
// ---------------------------------------------------------------------------

fn invalid_input(reason: &str, field: Option<&str>) -> Error {
    Error::with_detail(
        ErrorCode::ToolInvalidInput,
        json!({ "reason": reason, "field": field }),
    )
}

/// Accept an object with exactly the declared fields: every required field present, no unknown
/// field allowed (R12: a narrow, statically-checkable surface).
fn strict_object<'a>(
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

fn string_field(object: &Map<String, Value>, key: &str) -> Result<String, Error> {
    object
        .get(key)
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .ok_or_else(|| invalid_input("field_must_be_a_string", Some(key)))
}

fn path_arg(args: &ToolArguments) -> Result<String, Error> {
    string_field(strict_object(args, &["path"], &[])?, "path")
}

fn path_schema(extra: Option<(&str, &str)>) -> Value {
    let mut properties = Map::new();
    properties.insert(
        "path".to_string(),
        json!({ "type": "string", "description": "file or directory path" }),
    );
    let mut required = vec![json!("path")];
    if let Some((name, description)) = extra {
        properties.insert(
            name.to_string(),
            json!({ "type": "string", "description": description }),
        );
        required.push(json!(name));
    }
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false,
    })
}

// ---------------------------------------------------------------------------
// fs.list
// ---------------------------------------------------------------------------

pub struct FsListTool {
    fs: Arc<dyn Fs>,
    id: ToolId,
}

impl Tool for FsListTool {
    fn id(&self) -> &ToolId {
        &self.id
    }
    fn name(&self) -> &str {
        "fs.list"
    }
    fn description(&self) -> &str {
        "List the entries of one directory, sorted by name. Use when you need the contents of a \
         directory you already know; do not use it to search recursively, to read file contents \
         (use fs.read) or to check a single path (use fs.stat)."
    }
    fn effect(&self) -> Effect {
        Effect::read_only()
    }
    fn input_schema(&self) -> Value {
        path_schema(None)
    }
    fn execute<'a>(
        &'a self,
        args: &'a ToolArguments,
        limits: &'a ResourceLimits,
        _cancel: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<Value, Error>> + Send + 'a>> {
        Box::pin(async move {
            let path = path_arg(args)?;
            let entries = self.fs.list(&path, limits.max_list_entries).await?;
            Ok(json!({
                "path": path,
                "entries": entries,
                "count": entries.len(),
            }))
        })
    }
}

// ---------------------------------------------------------------------------
// fs.stat
// ---------------------------------------------------------------------------

pub struct FsStatTool {
    fs: Arc<dyn Fs>,
    id: ToolId,
}

impl Tool for FsStatTool {
    fn id(&self) -> &ToolId {
        &self.id
    }
    fn name(&self) -> &str {
        "fs.stat"
    }
    fn description(&self) -> &str {
        "Report whether one path exists and, if so, whether it is a file or directory and how many \
         bytes it holds. Use when you need to check existence or size before reading or writing; \
         do not use it to enumerate a directory (use fs.list) or to read contents (use fs.read)."
    }
    fn effect(&self) -> Effect {
        Effect::read_only()
    }
    fn input_schema(&self) -> Value {
        path_schema(None)
    }
    fn execute<'a>(
        &'a self,
        args: &'a ToolArguments,
        _limits: &'a ResourceLimits,
        _cancel: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<Value, Error>> + Send + 'a>> {
        Box::pin(async move {
            let path = path_arg(args)?;
            let stat = self.fs.stat(&path).await?;
            Ok(json!({
                "path": path,
                "exists": stat.exists,
                "is_file": stat.is_file,
                "is_dir": stat.is_dir,
                "size_bytes": stat.size_bytes,
            }))
        })
    }
}

// ---------------------------------------------------------------------------
// fs.read
// ---------------------------------------------------------------------------

pub struct FsReadTool {
    fs: Arc<dyn Fs>,
    id: ToolId,
}

impl Tool for FsReadTool {
    fn id(&self) -> &ToolId {
        &self.id
    }
    fn name(&self) -> &str {
        "fs.read"
    }
    fn description(&self) -> &str {
        "Read one text file and return its contents plus its byte size, capped by the run's \
         read limit. Use when you need the content of a file you already know; do not use it on \
         directories (use fs.list), on binary files, or to search many files."
    }
    fn effect(&self) -> Effect {
        Effect::read_only()
    }
    fn input_schema(&self) -> Value {
        path_schema(None)
    }
    fn execute<'a>(
        &'a self,
        args: &'a ToolArguments,
        limits: &'a ResourceLimits,
        _cancel: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<Value, Error>> + Send + 'a>> {
        Box::pin(async move {
            let path = path_arg(args)?;
            let bytes = self.fs.read(&path, limits.max_read_bytes).await?;
            Ok(json!({
                "path": path,
                "contents": String::from_utf8_lossy(&bytes),
                "size_bytes": bytes.len(),
            }))
        })
    }
}

// ---------------------------------------------------------------------------
// fs.write
// ---------------------------------------------------------------------------

pub struct FsWriteTool {
    fs: Arc<dyn Fs>,
    id: ToolId,
}

impl Tool for FsWriteTool {
    fn id(&self) -> &ToolId {
        &self.id
    }
    fn name(&self) -> &str {
        "fs.write"
    }
    fn description(&self) -> &str {
        "Write one file, replacing its contents, capped by the run's write limit. Use when the \
         host expects a file at a known path; do not use it to make scratch output (use \
         fs.write_tmp) or to append to a file (it replaces)."
    }
    fn effect(&self) -> Effect {
        Effect::write()
    }
    fn input_schema(&self) -> Value {
        path_schema(Some((
            "contents",
            "the exact bytes to store, as a UTF-8 string",
        )))
    }
    fn execute<'a>(
        &'a self,
        args: &'a ToolArguments,
        limits: &'a ResourceLimits,
        _cancel: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<Value, Error>> + Send + 'a>> {
        Box::pin(async move {
            let object = strict_object(args, &["path", "contents"], &[])?;
            let path = string_field(object, "path")?;
            let contents = string_field(object, "contents")?;
            self.fs
                .write(&path, contents.as_bytes(), limits.max_write_bytes)
                .await?;
            Ok(json!({
                "path": path,
                "bytes_written": contents.len(),
            }))
        })
    }
}

// ---------------------------------------------------------------------------
// fs.write_tmp
// ---------------------------------------------------------------------------

pub struct FsWriteTmpTool {
    fs: Arc<dyn Fs>,
    temp_root: Arc<PathBuf>,
    sequence: AtomicU64,
    id: ToolId,
}

impl Tool for FsWriteTmpTool {
    fn id(&self) -> &ToolId {
        &self.id
    }
    fn name(&self) -> &str {
        "fs.write_tmp"
    }
    fn description(&self) -> &str {
        "Write scratch content into the run's temp directory and return the absolute path. Use \
         when you need somewhere to put intermediate output; do not use it for files the host \
         should keep (use fs.write) — the run's temp directory is disposable."
    }
    fn effect(&self) -> Effect {
        Effect::write()
    }
    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "contents": { "type": "string", "description": "the scratch content to store" },
            },
            "required": ["contents"],
            "additionalProperties": false,
        })
    }
    fn execute<'a>(
        &'a self,
        args: &'a ToolArguments,
        limits: &'a ResourceLimits,
        _cancel: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<Value, Error>> + Send + 'a>> {
        Box::pin(async move {
            let object = strict_object(args, &["contents"], &[])?;
            let contents = string_field(object, "contents")?;
            let sequence = self.sequence.fetch_add(1, Ordering::Relaxed) + 1;
            let path = self
                .temp_root
                .join(format!("tmp-{sequence}.txt"))
                .to_string_lossy()
                .into_owned();
            self.fs
                .write(&path, contents.as_bytes(), limits.max_write_bytes)
                .await?;
            Ok(json!({
                "path": path,
                "bytes_written": contents.len(),
            }))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("innervate-tools-{}-{}", std::process::id(), name));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create scratch dir");
        std::fs::canonicalize(dir).expect("canonical scratch dir")
    }

    fn blocking<F: Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime")
            .block_on(future)
    }

    fn run(tool: &dyn Tool, args: Value, limits: &ResourceLimits) -> Result<Value, Error> {
        let arguments = ToolArguments::from_json(args);
        blocking(async move {
            tool.execute(&arguments, limits, CancellationToken::new())
                .await
        })
    }

    fn real_fs(name: &str) -> (Arc<dyn Fs>, PathBuf) {
        let root = scratch(name);
        let temp = root.join("tmp");
        let fs = Arc::new(crate::facades::fs::RealFs::new(temp)) as Arc<dyn Fs>;
        (fs, root)
    }

    #[test]
    fn the_family_declares_one_verb_and_one_resource_domain_each() {
        let (fs, root) = real_fs("family");
        let catalog = fs_catalog(fs, root.join("tmp"));
        let names: Vec<&str> = catalog.names().collect();
        assert_eq!(
            names,
            vec!["fs.list", "fs.read", "fs.stat", "fs.write", "fs.write_tmp"]
        );
        for name in names {
            let tool = catalog.get(name).expect("registered").clone();
            assert!(
                tool.description().contains("Use when")
                    && tool.description().contains("do not use"),
                "{name} must say when to use and when not to use it"
            );
            assert_eq!(tool.input_schema()["additionalProperties"], false);
        }
    }

    #[test]
    fn read_and_write_round_trip_through_the_contract() {
        let (fs, root) = real_fs("roundtrip");
        let list_tool = FsListTool {
            fs: fs.clone(),
            id: ToolId::new("fs.list"),
        };
        let stat_tool = FsStatTool {
            fs: fs.clone(),
            id: ToolId::new("fs.stat"),
        };
        let read_tool = FsReadTool {
            fs: fs.clone(),
            id: ToolId::new("fs.read"),
        };
        let write_tool = FsWriteTool {
            fs: fs.clone(),
            id: ToolId::new("fs.write"),
        };
        let limits = ResourceLimits::default();
        let file = root.join("a.txt").to_string_lossy().into_owned();

        let written = run(
            &write_tool,
            json!({ "path": file, "contents": "hello" }),
            &limits,
        )
        .unwrap();
        assert_eq!(written["bytes_written"], 5);

        let read = run(&read_tool, json!({ "path": file }), &limits).unwrap();
        assert_eq!(read["contents"], "hello");

        let stat = run(&stat_tool, json!({ "path": file }), &limits).unwrap();
        assert_eq!(stat["exists"], true);
        assert_eq!(stat["size_bytes"], 5);

        let listed = run(
            &list_tool,
            json!({ "path": root.to_string_lossy() }),
            &limits,
        )
        .unwrap();
        assert_eq!(listed["entries"], json!(["a.txt", "tmp"]));
    }

    #[test]
    fn strict_schemas_reject_missing_and_unknown_fields() {
        let (fs, _root) = real_fs("strict");
        let tool = FsReadTool {
            fs,
            id: ToolId::new("fs.read"),
        };
        let limits = ResourceLimits::default();

        for bad in [
            json!({}),
            json!({ "path": 4 }),
            json!({ "path": "/tmp/x", "mode": "r" }),
            json!({ "other": "/tmp/x" }),
            json!(null),
        ] {
            let err = run(&tool, bad.clone(), &limits).unwrap_err();
            assert_eq!(
                err.code(),
                ErrorCode::ToolInvalidInput,
                "expected invalid input for {bad}"
            );
        }
    }

    #[test]
    fn the_write_cap_comes_from_the_run_limits() {
        let (fs, root) = real_fs("cap");
        let tool = FsWriteTool {
            fs,
            id: ToolId::new("fs.write"),
        };
        let limits = ResourceLimits {
            max_write_bytes: Some(2),
            ..ResourceLimits::default()
        };
        let file = root.join("cap.txt").to_string_lossy().into_owned();
        let err = run(&tool, json!({ "path": file, "contents": "three" }), &limits).unwrap_err();
        assert_eq!(err.detail().unwrap()["kind"], "write_cap_exceeded");
        assert!(
            !root.join("cap.txt").exists(),
            "nothing is written on refusal"
        );
    }

    #[test]
    fn write_tmp_stays_inside_the_run_temp_directory() {
        let (fs, root) = real_fs("tmp");
        let temp_root = root.join("tmp");
        let tool = FsWriteTmpTool {
            fs,
            temp_root: Arc::new(temp_root.clone()),
            sequence: AtomicU64::new(0),
            id: ToolId::new("fs.write_tmp"),
        };
        let limits = ResourceLimits::default();

        let first = run(&tool, json!({ "contents": "one" }), &limits).unwrap();
        let second = run(&tool, json!({ "contents": "two" }), &limits).unwrap();
        assert_eq!(
            first["path"],
            json!(temp_root.join("tmp-1.txt").to_string_lossy())
        );
        assert_eq!(
            second["path"],
            json!(temp_root.join("tmp-2.txt").to_string_lossy()),
            "each write gets its own name"
        );
        assert_eq!(std::fs::read(temp_root.join("tmp-1.txt")).unwrap(), b"one");
    }

    #[test]
    fn a_stat_of_a_missing_path_is_a_result_not_an_error() {
        let (fs, root) = real_fs("missing");
        let tool = FsStatTool {
            fs,
            id: ToolId::new("fs.stat"),
        };
        let missing = root.join("nope.txt").to_string_lossy().into_owned();
        let stat = run(
            &tool,
            json!({ "path": missing }),
            &ResourceLimits::default(),
        )
        .unwrap();
        assert_eq!(stat["exists"], false);
    }
}
