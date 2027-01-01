//! The null objects (R8/D17): one per contract, registered before anything real.
//!
//! D17 clause 2 makes these the registry's **default**, not an optional stand-in: `boot.rs`
//! registers a null object for every contract type first and only then replaces it with the
//! real module. `app::get` therefore never answers "absent", no caller branches on presence,
//! and a missing, failed or retired module *is* its null object.
//!
//! Two rules keep this module honest:
//!
//! - Every fallible method returns `capability_missing` with the module named, so a caller
//!   learns *which* capability is gone without a second lookup.
//! - Every infallible method returns the fail-closed, empty value its contract already defines
//!   (no approval, no denial, no storage, an unconfined status). A null object is a contract
//!   implementation of a few lines, never behaviour.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::json;
use tokio_util::sync::CancellationToken;

use crate::contracts::approval::{ApprovalRegistry, ApprovalSource};
use crate::contracts::clock::Clock;
use crate::contracts::config::Config;
use crate::contracts::confinement::Confinement;
use crate::contracts::conversation::ConversationStore;
use crate::contracts::diagnostics::{Diagnostic, Diagnostics};
use crate::contracts::fs::{Fs, FsStat};
use crate::contracts::network::{HttpResponse, Network};
use crate::contracts::policy::Policy;
use crate::contracts::process::{Process, ProcessOutput, ProcessRequest};
use crate::contracts::provider::{Provider, ProviderIdentity, ProviderStream};
use crate::contracts::run_service::{RunEventStream, RunService};
use crate::contracts::session::{Session, SessionStore};
use crate::contracts::tool::{ToolCatalog, ToolRegistry};
use crate::contracts::transform::Transform;
use crate::domain::approval::{ApprovalOutcome, ApprovalRequest};
use crate::domain::confinement::{
    ConfinementMode, ConfinementRules, ConfinementState, ConfinementStatus,
};
use crate::domain::effect::Effect;
use crate::domain::error::{Error, ErrorCode};
use crate::domain::event::{RunEvent, RunEventKind};
use crate::domain::message::Message;
use crate::domain::policy::{PolicyDecision, PolicySnapshot};
use crate::domain::request::{ModelRequest, RunRequest};
use crate::domain::session::{SessionEntry, SessionRecord};
use crate::domain::tool::ToolCall;

/// The one error a null object produces: the capability is not there, and here is which one.
pub fn missing(module: &'static str) -> Error {
    Error::with_detail(
        ErrorCode::CapabilityMissing,
        json!({ "module": module, "kind": "null_object" }),
    )
}

/// A null object's one type-level fact: it can produce the `Arc` of the contract it nullifies.
/// `boot`'s [`crate::boot::module_builder::build_module`] is generic over this, alongside
/// [`crate::boot::guarded::GuardedAdapter`], so a plain function replaces a macro.
pub trait NullObject<C: ?Sized + Send + Sync + 'static>: Send + Sync + 'static {
    fn null() -> Arc<C>;
}

/// A clock with no time source: `now` reports the epoch.
pub struct NullClock {
    module: &'static str,
}

impl NullClock {
    pub fn new(module: &'static str) -> Self {
        Self { module }
    }

    /// The error every fallible method of this null object returns.
    pub fn missing(&self) -> Error {
        missing(self.module)
    }

    /// The module name this null object reports (`runtime.status` uses the same name).
    pub fn module(&self) -> &'static str {
        self.module
    }
}

impl Default for NullClock {
    fn default() -> Self {
        Self::new("clock")
    }
}

impl NullObject<dyn Clock> for NullClock {
    fn null() -> Arc<dyn Clock> {
        Arc::new(Self::default())
    }
}

/// No file system: every operation fails closed.
pub struct NullFs {
    module: &'static str,
}

impl NullFs {
    pub fn new(module: &'static str) -> Self {
        Self { module }
    }

    /// The error every fallible method of this null object returns.
    pub fn missing(&self) -> Error {
        missing(self.module)
    }

    /// The module name this null object reports (`runtime.status` uses the same name).
    pub fn module(&self) -> &'static str {
        self.module
    }
}

impl Default for NullFs {
    fn default() -> Self {
        Self::new("fs")
    }
}

impl NullObject<dyn Fs> for NullFs {
    fn null() -> Arc<dyn Fs> {
        Arc::new(Self::default())
    }
}

/// No process supervisor: nothing can be spawned.
pub struct NullProcess {
    module: &'static str,
}

impl NullProcess {
    pub fn new(module: &'static str) -> Self {
        Self { module }
    }

    /// The error every fallible method of this null object returns.
    pub fn missing(&self) -> Error {
        missing(self.module)
    }

    /// The module name this null object reports (`runtime.status` uses the same name).
    pub fn module(&self) -> &'static str {
        self.module
    }
}

impl Default for NullProcess {
    fn default() -> Self {
        Self::new("process")
    }
}

impl NullObject<dyn Process> for NullProcess {
    fn null() -> Arc<dyn Process> {
        Arc::new(Self::default())
    }
}

/// No egress: every request fails closed.
pub struct NullNetwork {
    module: &'static str,
}

impl NullNetwork {
    pub fn new(module: &'static str) -> Self {
        Self { module }
    }

    /// The error every fallible method of this null object returns.
    pub fn missing(&self) -> Error {
        missing(self.module)
    }

    /// The module name this null object reports (`runtime.status` uses the same name).
    pub fn module(&self) -> &'static str {
        self.module
    }
}

impl Default for NullNetwork {
    fn default() -> Self {
        Self::new("network")
    }
}

impl NullObject<dyn Network> for NullNetwork {
    fn null() -> Arc<dyn Network> {
        Arc::new(Self::default())
    }
}

/// No kernel boundary: `apply` fails closed, `status` reports `unavailable`.
pub struct NullConfinement {
    module: &'static str,
}

impl NullConfinement {
    pub fn new(module: &'static str) -> Self {
        Self { module }
    }

    /// The error every fallible method of this null object returns.
    pub fn missing(&self) -> Error {
        missing(self.module)
    }

    /// The module name this null object reports (`runtime.status` uses the same name).
    pub fn module(&self) -> &'static str {
        self.module
    }
}

impl Default for NullConfinement {
    fn default() -> Self {
        Self::new("confinement")
    }
}

impl NullObject<dyn Confinement> for NullConfinement {
    fn null() -> Arc<dyn Confinement> {
        Arc::new(Self::default())
    }
}

/// No model provider: no turn can be streamed.
pub struct NullProvider {
    module: &'static str,
}

impl NullProvider {
    pub fn new(module: &'static str) -> Self {
        Self { module }
    }

    /// The error every fallible method of this null object returns.
    pub fn missing(&self) -> Error {
        missing(self.module)
    }

    /// The module name this null object reports (`runtime.status` uses the same name).
    pub fn module(&self) -> &'static str {
        self.module
    }
}

impl Default for NullProvider {
    fn default() -> Self {
        Self::new("provider")
    }
}

impl NullObject<dyn Provider> for NullProvider {
    fn null() -> Arc<dyn Provider> {
        Arc::new(Self::default())
    }
}

/// No policy: every decision is a denial.
pub struct NullPolicy {
    module: &'static str,
}

impl NullPolicy {
    pub fn new(module: &'static str) -> Self {
        Self { module }
    }

    /// The error every fallible method of this null object returns.
    pub fn missing(&self) -> Error {
        missing(self.module)
    }

    /// The module name this null object reports (`runtime.status` uses the same name).
    pub fn module(&self) -> &'static str {
        self.module
    }
}

impl Default for NullPolicy {
    fn default() -> Self {
        Self::new("policy")
    }
}

impl NullObject<dyn Policy> for NullPolicy {
    fn null() -> Arc<dyn Policy> {
        Arc::new(Self::default())
    }
}

/// No transform: no raw output passes.
pub struct NullTransform {
    module: &'static str,
}

impl NullTransform {
    pub fn new(module: &'static str) -> Self {
        Self { module }
    }

    /// The error every fallible method of this null object returns.
    pub fn missing(&self) -> Error {
        missing(self.module)
    }

    /// The module name this null object reports (`runtime.status` uses the same name).
    pub fn module(&self) -> &'static str {
        self.module
    }
}

impl Default for NullTransform {
    fn default() -> Self {
        Self::new("transform")
    }
}

impl NullObject<dyn Transform> for NullTransform {
    fn null() -> Arc<dyn Transform> {
        Arc::new(Self::default())
    }
}

/// Nobody to ask: an approval request expires (fail closed).
pub struct NullApprovalSource {
    module: &'static str,
}

impl NullApprovalSource {
    pub fn new(module: &'static str) -> Self {
        Self { module }
    }

    /// The error every fallible method of this null object returns.
    pub fn missing(&self) -> Error {
        missing(self.module)
    }

    /// The module name this null object reports (`runtime.status` uses the same name).
    pub fn module(&self) -> &'static str {
        self.module
    }
}

impl Default for NullApprovalSource {
    fn default() -> Self {
        Self::new("approval")
    }
}

impl NullObject<dyn ApprovalSource> for NullApprovalSource {
    fn null() -> Arc<dyn ApprovalSource> {
        Arc::new(Self::default())
    }
}

/// No pending approvals: nothing can be bound, resolved or aborted.
pub struct NullApprovalRegistry {
    module: &'static str,
}

impl NullApprovalRegistry {
    pub fn new(module: &'static str) -> Self {
        Self { module }
    }

    /// The error every fallible method of this null object returns.
    pub fn missing(&self) -> Error {
        missing(self.module)
    }

    /// The module name this null object reports (`runtime.status` uses the same name).
    pub fn module(&self) -> &'static str {
        self.module
    }
}

impl Default for NullApprovalRegistry {
    fn default() -> Self {
        Self::new("approval")
    }
}

impl NullObject<dyn ApprovalRegistry> for NullApprovalRegistry {
    fn null() -> Arc<dyn ApprovalRegistry> {
        Arc::new(Self::default())
    }
}

/// No session storage: nothing is recorded, nothing replays.
pub struct NullSessionStore {
    module: &'static str,
}

impl NullSessionStore {
    pub fn new(module: &'static str) -> Self {
        Self { module }
    }

    /// The error every fallible method of this null object returns.
    pub fn missing(&self) -> Error {
        missing(self.module)
    }

    /// The module name this null object reports (`runtime.status` uses the same name).
    pub fn module(&self) -> &'static str {
        self.module
    }
}

impl Default for NullSessionStore {
    fn default() -> Self {
        Self::new("session_store")
    }
}

impl NullObject<dyn SessionStore> for NullSessionStore {
    fn null() -> Arc<dyn SessionStore> {
        Arc::new(Self::default())
    }
}

/// No run loop: every run fails closed as `capability_missing`.
pub struct NullRunService {
    module: &'static str,
}

impl NullRunService {
    pub fn new(module: &'static str) -> Self {
        Self { module }
    }

    /// The error every fallible method of this null object returns.
    pub fn missing(&self) -> Error {
        missing(self.module)
    }

    /// The module name this null object reports (`runtime.status` uses the same name).
    pub fn module(&self) -> &'static str {
        self.module
    }
}

impl Default for NullRunService {
    fn default() -> Self {
        Self::new("run_service")
    }
}

impl NullObject<dyn RunService> for NullRunService {
    fn null() -> Arc<dyn RunService> {
        Arc::new(Self::default())
    }
}

/// No conversation storage: nothing is loaded or saved.
pub struct NullConversationStore {
    module: &'static str,
}

impl NullConversationStore {
    pub fn new(module: &'static str) -> Self {
        Self { module }
    }

    /// The error every fallible method of this null object returns.
    pub fn missing(&self) -> Error {
        missing(self.module)
    }

    /// The module name this null object reports (`runtime.status` uses the same name).
    pub fn module(&self) -> &'static str {
        self.module
    }
}

impl Default for NullConversationStore {
    fn default() -> Self {
        Self::new("conversation_store")
    }
}

impl NullObject<dyn ConversationStore> for NullConversationStore {
    fn null() -> Arc<dyn ConversationStore> {
        Arc::new(Self::default())
    }
}

/// No diagnostics sink: reports are dropped.
#[derive(Default)]
pub struct NullDiagnostics;

impl NullObject<dyn Diagnostics> for NullDiagnostics {
    fn null() -> Arc<dyn Diagnostics> {
        Arc::new(NullDiagnostics)
    }
}

impl Diagnostics for NullDiagnostics {
    fn report(&self, _event: Diagnostic) {}
}

/// No configuration capability: every lookup fails closed as `capability_missing`.
pub struct NullConfig {
    module: &'static str,
}

impl NullConfig {
    pub fn new(module: &'static str) -> Self {
        Self { module }
    }

    pub fn missing(&self) -> Error {
        missing(self.module)
    }

    pub fn module(&self) -> &'static str {
        self.module
    }
}

impl Default for NullConfig {
    fn default() -> Self {
        Self::new("config")
    }
}

impl NullObject<dyn Config> for NullConfig {
    fn null() -> Arc<dyn Config> {
        Arc::new(Self::default())
    }
}

impl Config for NullConfig {
    fn app(&self) -> Result<crate::domain::config::AppConfig, Error> {
        Err(self.missing())
    }

    fn policy(
        &self,
        _profile: Option<&str>,
    ) -> Result<crate::domain::policy::PolicySnapshot, Error> {
        Err(self.missing())
    }

    fn resolve_path(&self) -> Result<std::path::PathBuf, Error> {
        Err(self.missing())
    }

    fn load_candidate(
        &self,
        _path: &std::path::Path,
        _overrides: crate::domain::config::ConfigOverrides,
        _mcp_servers: Vec<crate::contracts::config::McpServerConfig>,
    ) -> Result<crate::domain::config::AppConfig, Error> {
        Err(self.missing())
    }
}

/// No registered tools: the empty catalogue (a run with no tools is valid).
pub struct NullToolRegistry {
    module: &'static str,
}

impl NullToolRegistry {
    pub fn new(module: &'static str) -> Self {
        Self { module }
    }

    pub fn missing(&self) -> Error {
        missing(self.module)
    }

    pub fn module(&self) -> &'static str {
        self.module
    }
}

impl Default for NullToolRegistry {
    fn default() -> Self {
        Self::new("tool_registry")
    }
}

impl NullObject<dyn ToolRegistry> for NullToolRegistry {
    fn null() -> Arc<dyn ToolRegistry> {
        Arc::new(Self::default())
    }
}

impl ToolRegistry for NullToolRegistry {
    fn catalogue(&self) -> ToolCatalog {
        ToolCatalog::new()
    }
}

#[cfg(feature = "cli")]
mod control_null {
    use super::*;
    use crate::contracts::control::{BindOutcome, Control};

    /// No control plane: socket operations fail closed as `capability_missing`.
    pub struct NullControl {
        module: &'static str,
    }

    impl NullControl {
        pub fn new(module: &'static str) -> Self {
            Self { module }
        }

        pub fn missing(&self) -> Error {
            missing(self.module)
        }

        pub fn module(&self) -> &'static str {
            self.module
        }
    }

    impl Default for NullControl {
        fn default() -> Self {
            Self::new("control")
        }
    }

    impl NullObject<dyn Control> for NullControl {
        fn null() -> Arc<dyn Control> {
            Arc::new(Self::default())
        }
    }

    impl Control for NullControl {
        fn runtime_dir(&self) -> Result<std::path::PathBuf, Error> {
            Err(self.missing())
        }

        fn control_socket_path(&self, _dir: &std::path::Path) -> Result<std::path::PathBuf, Error> {
            Err(self.missing())
        }

        fn prepare_dir(&self, _dir: &std::path::Path) -> Result<(), Error> {
            Err(self.missing())
        }

        fn acquire_lock(&self, _dir: &std::path::Path) -> Result<Box<dyn Send + Sync>, Error> {
            Err(self.missing())
        }

        fn bind<'a>(
            &'a self,
            _path: &'a std::path::Path,
        ) -> Pin<Box<dyn Future<Output = Result<BindOutcome, Error>> + Send + 'a>> {
            Box::pin(async move { Err(self.missing()) })
        }

        fn connect<'a>(
            &'a self,
            _path: &'a std::path::Path,
        ) -> Pin<
            Box<
                dyn Future<Output = Result<Arc<dyn crate::contracts::transport::Transport>, Error>>
                    + Send
                    + 'a,
            >,
        > {
            Box::pin(async move { Err(self.missing()) })
        }

        fn unlink(&self, _path: &std::path::Path) -> Result<(), Error> {
            Err(self.missing())
        }
    }
}

#[cfg(feature = "cli")]
pub use control_null::NullControl;
#[cfg(feature = "cli")]
mod daemon_null {
    use super::*;
    use crate::contracts::daemon::Daemon;

    /// No daemon: serving fails closed as `capability_missing`; there is no instance id.
    pub struct NullDaemon {
        module: &'static str,
    }

    impl NullDaemon {
        pub fn new(module: &'static str) -> Self {
            Self { module }
        }

        pub fn missing(&self) -> Error {
            missing(self.module)
        }

        pub fn module(&self) -> &'static str {
            self.module
        }
    }

    impl Default for NullDaemon {
        fn default() -> Self {
            Self::new("daemon")
        }
    }

    impl NullObject<dyn Daemon> for NullDaemon {
        fn null() -> Arc<dyn Daemon> {
            Arc::new(Self::default())
        }
    }

    impl Daemon for NullDaemon {
        fn instance_id(&self) -> String {
            String::new()
        }

        fn serve<'a>(
            &'a self,
            _listener: Arc<dyn crate::contracts::control::ServerSocket>,
            _policy: crate::domain::policy::PolicySnapshot,
            _limits: crate::domain::config::Limits,
            _pricing: crate::domain::pricing::PricingTable,
            _socket_path: std::path::PathBuf,
        ) -> Pin<Box<dyn Future<Output = Result<(), Error>> + Send + 'a>> {
            Box::pin(async move { Err(self.missing()) })
        }
    }
}

#[cfg(feature = "cli")]
pub use daemon_null::NullDaemon;

impl Clock for NullClock {
    /// The epoch, not the wall clock: a timestamp of zero says "no clock", while a plausible
    /// time would silently pretend the capability is present.
    fn now(&self) -> SystemTime {
        SystemTime::UNIX_EPOCH
    }
}

impl Fs for NullFs {
    fn canonicalize<'a>(
        &'a self,
        _path: &'a str,
        _base: Option<&'a str>,
        _follow_symlinks: bool,
    ) -> Pin<Box<dyn Future<Output = Result<String, Error>> + Send + 'a>> {
        Box::pin(async move { Err(self.missing()) })
    }

    fn read<'a>(
        &'a self,
        _path: &'a str,
        _max_bytes: Option<u64>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<u8>, Error>> + Send + 'a>> {
        Box::pin(async move { Err(self.missing()) })
    }

    fn write<'a>(
        &'a self,
        _path: &'a str,
        _data: &'a [u8],
        _max_bytes: Option<u64>,
    ) -> Pin<Box<dyn Future<Output = Result<(), Error>> + Send + 'a>> {
        Box::pin(async move { Err(self.missing()) })
    }

    fn list<'a>(
        &'a self,
        _path: &'a str,
        _max_entries: Option<u64>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<String>, Error>> + Send + 'a>> {
        Box::pin(async move { Err(self.missing()) })
    }

    fn stat<'a>(
        &'a self,
        _path: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<FsStat, Error>> + Send + 'a>> {
        Box::pin(async move { Err(self.missing()) })
    }

    fn prepare_temp_root(&self) -> Result<std::path::PathBuf, Error> {
        Err(self.missing())
    }

    fn create_dir_all(&self, _path: &str) -> Result<(), Error> {
        Err(self.missing())
    }

    fn write_file(&self, _path: &str, _data: &[u8]) -> Result<(), Error> {
        Err(self.missing())
    }

    fn remove_file(&self, _path: &str) -> Result<(), Error> {
        Err(self.missing())
    }
}

impl Process for NullProcess {
    fn run(
        &self,
        _request: ProcessRequest,
        _cancel: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<ProcessOutput, Error>> + Send + '_>> {
        Box::pin(async move { Err(self.missing()) })
    }
}

impl Network for NullNetwork {
    fn get<'a>(
        &'a self,
        _url: &'a str,
        _timeout: Duration,
        _max_bytes: u64,
        _cancel: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<HttpResponse, Error>> + Send + 'a>> {
        Box::pin(async move { Err(self.missing()) })
    }
}

impl Confinement for NullConfinement {
    fn apply(&self, _rules: &ConfinementRules) -> Result<ConfinementStatus, Error> {
        Err(self.missing())
    }

    fn status(&self) -> ConfinementStatus {
        ConfinementStatus {
            mode: ConfinementMode::Off,
            state: ConfinementState::Unavailable,
            abi: None,
            detail: Some(format!(
                "the confinement module is unavailable ({})",
                self.module
            )),
        }
    }
}

impl Provider for NullProvider {
    /// `Err` before the first event is the contract's own pre-stream failure shape, so a run
    /// fails closed with `capability_missing` instead of an empty answer (R20).
    fn stream<'a>(
        &'a self,
        _request: &'a ModelRequest,
        _cancel: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<ProviderStream, Error>> + Send + 'a>> {
        Box::pin(async move { Err(self.missing()) })
    }

    fn provider_identity(&self) -> ProviderIdentity {
        ProviderIdentity {
            provider: self.module.to_string(),
            model: "unavailable".to_string(),
        }
    }
}

impl Policy for NullPolicy {
    /// Fail closed: a missing policy is never a permissive one.
    fn authorize(
        &self,
        _call: &ToolCall,
        _effect: Effect,
        _resource: Option<&str>,
        _snapshot: &PolicySnapshot,
    ) -> PolicyDecision {
        PolicyDecision::Deny {
            reason: format!("the policy module is unavailable ({})", self.module),
        }
    }
}

impl Transform for NullTransform {
    fn transform(
        &self,
        _raw: &serde_json::Value,
        _call: &ToolCall,
    ) -> Result<serde_json::Value, Error> {
        Err(self.missing())
    }
}

impl ApprovalSource for NullApprovalSource {
    /// An empty token can never be matched by a client, so the null source is never answered.
    fn next_token(&self) -> String {
        String::new()
    }

    /// Nobody is there to answer, and an unanswered request is `Expired` — never an implicit
    /// yes (R20).
    fn request<'a>(
        &'a self,
        _request: &'a ApprovalRequest,
    ) -> Pin<Box<dyn Future<Output = ApprovalOutcome> + Send + 'a>> {
        Box::pin(async move { ApprovalOutcome::Expired })
    }
}

impl ApprovalRegistry for NullApprovalRegistry {
    fn bind(&self, _run_id: &str, _token: &str) {}

    fn respond(
        &self,
        _run_id: &str,
        _call_id: &str,
        _token: &str,
        _outcome: ApprovalOutcome,
    ) -> bool {
        false
    }

    fn abort_run(&self, _run_id: &str) {}
}

/// The "disabled" null object (JigsawFlow §3.6): satisfies both contracts, stores nothing.
#[derive(Default)]
pub struct NullSession;

impl Session for NullSession {
    fn append(&self, _entry: SessionEntry) {}

    fn entries(&self) -> Vec<SessionEntry> {
        Vec::new()
    }
}

impl SessionStore for NullSession {
    fn open(&self, _run_id: &str) -> Arc<dyn Session> {
        Arc::new(NullSession)
    }

    fn recorded(&self) -> Result<Vec<SessionRecord>, Error> {
        Ok(Vec::new())
    }

    fn replay(&self, run_id: &str) -> Result<Vec<SessionEntry>, Error> {
        Err(Error::with_detail(
            ErrorCode::Internal,
            serde_json::json!({
                "kind": "session_not_recorded",
                "message": format!("run {run_id} has no recorded log: session storage is disabled"),
            }),
        ))
    }
}

impl SessionStore for NullSessionStore {
    fn open(&self, _run_id: &str) -> std::sync::Arc<dyn Session> {
        std::sync::Arc::new(NullSession)
    }

    fn recorded(&self) -> Result<Vec<SessionRecord>, Error> {
        Ok(Vec::new())
    }

    fn replay(&self, _run_id: &str) -> Result<Vec<SessionEntry>, Error> {
        Err(self.missing())
    }
}

impl ConversationStore for NullConversationStore {
    fn load(&self, _session_id: &str) -> Result<Vec<Message>, Error> {
        Err(self.missing())
    }

    fn save(&self, _session_id: &str, _messages: &[Message]) -> Result<(), Error> {
        Err(self.missing())
    }
}

impl RunService for NullRunService {
    /// `RunService::run` is infallible, so a consumer is never left waiting: the stream yields
    /// one `RunFailed` and ends.
    fn run(&self, _request: RunRequest, _cancel: CancellationToken) -> RunEventStream {
        let error = self.missing();
        let events = vec![RunEvent {
            seq: 0,
            kind: RunEventKind::RunFailed { error },
        }];
        Box::pin(futures_util::stream::iter(events)) as RunEventStream
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn detail_module(error: &Error) -> Option<String> {
        error
            .detail()
            .and_then(|detail| detail.get("module"))
            .and_then(|module| module.as_str())
            .map(|module| module.to_string())
    }

    #[tokio::test]
    async fn every_fallible_null_reports_capability_missing_with_its_module() {
        let cases = vec![
            (NullFs::default().read("x", None).await.err(), "fs"),
            (
                NullProvider::default()
                    .stream(
                        &ModelRequest {
                            messages: vec![],
                            tools: crate::contracts::tool::ToolCatalog::new(),
                            budget: Default::default(),
                            provider_details: serde_json::Value::Null,
                            selection: None,
                        },
                        CancellationToken::new(),
                    )
                    .await
                    .err(),
                "provider",
            ),
            (
                NullSessionStore::default().replay("run").err(),
                "session_store",
            ),
            (
                NullConversationStore::default().load("session").err(),
                "conversation_store",
            ),
            (
                NullConfinement::default()
                    .apply(&ConfinementRules {
                        required: false,
                        read: vec![],
                        read_write: vec![],
                        system_read: vec![],
                        loader: vec![],
                        system_write: vec![],
                        executables: vec![],
                    })
                    .err(),
                "confinement",
            ),
        ];
        for (error, module) in cases {
            let error = error.expect("a null object fails closed");
            assert_eq!(error.code(), ErrorCode::CapabilityMissing);
            assert_eq!(detail_module(&error).as_deref(), Some(module));
        }
    }

    #[test]
    fn the_infallible_nulls_fail_closed() {
        assert_eq!(NullClock::default().now(), SystemTime::UNIX_EPOCH);
        assert_eq!(
            NullConfinement::default().status().state,
            ConfinementState::Unavailable
        );
        assert!(matches!(
            NullPolicy::default().authorize(
                &ToolCall {
                    id: crate::domain::tool::ToolId::new("c1"),
                    name: "t".into(),
                    arguments: crate::domain::tool::ToolArguments::from_json(
                        serde_json::json!({}),
                    ),
                },
                Effect::read_only(),
                None,
                &PolicySnapshot::default()
            ),
            PolicyDecision::Deny { .. }
        ));
        assert!(!NullApprovalRegistry::default().respond("r", "c", "t", ApprovalOutcome::Approved));
    }

    #[tokio::test]
    async fn a_null_run_service_yields_one_failure_and_ends() {
        use futures_util::StreamExt;

        let events: Vec<RunEvent> = NullRunService::default()
            .run(
                RunRequest {
                    run_id: "run".into(),
                    messages: vec![],
                    tools: crate::contracts::tool::ToolCatalog::new(),
                    policy: PolicySnapshot::default(),
                    budget: Default::default(),
                    limits: Default::default(),
                    pricing: Default::default(),
                    provider_details: serde_json::Value::Null,
                    cwd: None,
                    model: None,
                    provider: None,
                    effort: None,
                    session_id: None,
                    fallback_models: Vec::new(),
                    system_prompt: None,
                    context_policy: Default::default(),
                    context_windows: Default::default(),
                    context_policy_hook: None,
                },
                CancellationToken::new(),
            )
            .collect()
            .await;
        assert_eq!(events.len(), 1);
        match &events[0].kind {
            RunEventKind::RunFailed { error } => {
                assert_eq!(error.code(), ErrorCode::CapabilityMissing)
            }
            other => panic!("expected RunFailed, got {other:?}"),
        }
    }
}
