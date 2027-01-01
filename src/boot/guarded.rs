//! The per-contract guards (D17): one thin adapter per contract, forwarding through the slot.
//!
//! [`Guarded`](crate::boot::containment::Guarded) owns the containment; this module is the
//! honest, mechanical cost of applying it to twelve contracts with twelve different method
//! shapes. There is deliberately no macro that "knows every method": a wrapper you can read in
//! one screen is worth more than a generator that guesses.
//!
//! Boot constructs one of these per registered module and hands the same `Arc` to the components
//! (the run loop, the runtime, the tools), so the guarded slot — not the registry — is what every
//! call site actually holds.
//!
//! Two rules:
//!
//! - A stream is guarded through [`GuardedStream`]: polling is contained too, and a panic
//!   mid-stream becomes the contract's own terminal item, so a consumer is never left waiting.
//! - One boundary per module. No adapter calls another adapter.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use futures_util::FutureExt;

use serde_json::json;
use tokio_util::sync::CancellationToken;

use crate::boot::containment::{Guarded, GuardedStream, ModuleStatus};
use crate::boot::null::NullSession;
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
use crate::domain::confinement::{ConfinementRules, ConfinementStatus};
use crate::domain::effect::Effect;
use crate::domain::error::Error;
use crate::domain::event::{RunEvent, RunEventKind, StopReason, PROVIDER_ERROR_STOP_REASON};
use crate::domain::message::Message;
use crate::domain::policy::{PolicyDecision, PolicySnapshot};
use crate::domain::request::{ModelRequest, RunRequest};
use crate::domain::session::{SessionEntry, SessionRecord};
use crate::domain::tool::ToolCall;

/// The adapter's one type-level fact: given the guard, produce the `Arc` of the contract it
/// implements. `boot`'s `build_module` is generic over this trait, which is what lets a plain
/// function replace a macro (a design pattern over metaprogramming).
pub trait GuardedAdapter<C: ?Sized + Send + Sync + 'static>: Send + Sync + 'static {
    fn wrap(inner: Arc<Guarded<C>>) -> Arc<C>;
}

/// Declare one adapter: the guard it owns and the two constructors boot needs.
macro_rules! guarded_adapter {
    ($name:ident, $contract:ty, $doc:literal) => {
        #[doc = $doc]
        pub struct $name {
            inner: Arc<Guarded<$contract>>,
        }

        impl $name {
            pub fn new(
                module: &'static str,
                live: Arc<$contract>,
                null: Arc<$contract>,
                diagnostics: Arc<dyn Diagnostics>,
                status: Arc<ModuleStatus>,
            ) -> Self {
                Self::from_guard(Arc::new(Guarded::new(
                    module,
                    live,
                    null,
                    diagnostics,
                    status,
                )))
            }

            /// Wrap a guard boot already built (so the same slot serves the registry, the
            /// components and the status report).
            pub fn from_guard(inner: Arc<Guarded<$contract>>) -> Self {
                Self { inner }
            }
        }

        impl GuardedAdapter<$contract> for $name {
            fn wrap(inner: Arc<Guarded<$contract>>) -> Arc<$contract> {
                Arc::new(Self::from_guard(inner))
            }
        }
    };
}

/// Build the future of one fallible call and await it under the module's boundary: a panic in
/// the facade's synchronous part and a panic while the future is polled are both contained, and
/// both retire the module and return `internal { module }`.
macro_rules! guarded_await {
    ($guard:expr, |$live:ident| $build:expr) => {{
        let guard = Arc::clone($guard);
        Box::pin(async move {
            let $live = guard.live();
            let built = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| $build));
            let future = match built {
                Ok(future) => future,
                Err(_) => {
                    guard.retire();
                    return Err(guard.retired_error());
                }
            };
            guard.contained(future).await
        })
    }};
}

guarded_adapter!(GuardedClock, dyn Clock, "The clock behind its guard.");
guarded_adapter!(
    GuardedFs,
    dyn Fs,
    "The file-system contract behind its guard."
);
guarded_adapter!(
    GuardedProcess,
    dyn Process,
    "The process supervisor behind its guard."
);
guarded_adapter!(
    GuardedNetwork,
    dyn Network,
    "The egress contract behind its guard."
);
guarded_adapter!(
    GuardedConfinement,
    dyn Confinement,
    "The kernel-boundary contract behind its guard."
);
guarded_adapter!(
    GuardedProvider,
    dyn Provider,
    "The provider seam behind its guard."
);
guarded_adapter!(
    GuardedPolicy,
    dyn Policy,
    "The policy contract behind its guard."
);
guarded_adapter!(
    GuardedTransform,
    dyn Transform,
    "The transform contract behind its guard."
);
guarded_adapter!(
    GuardedApprovalSource,
    dyn ApprovalSource,
    "The approval source behind its guard."
);
guarded_adapter!(
    GuardedApprovalRegistry,
    dyn ApprovalRegistry,
    "The approval registry behind its guard."
);
guarded_adapter!(
    GuardedSessionStore,
    dyn SessionStore,
    "The session store behind its guard."
);
guarded_adapter!(
    GuardedConversationStore,
    dyn ConversationStore,
    "The conversation store behind its guard."
);
guarded_adapter!(
    GuardedRunService,
    dyn RunService,
    "The run loop behind its guard."
);
guarded_adapter!(
    GuardedDiagnostics,
    dyn Diagnostics,
    "The diagnostics sink behind its guard."
);
guarded_adapter!(
    GuardedConfig,
    dyn Config,
    "The host configuration behind its guard."
);
guarded_adapter!(
    GuardedToolRegistry,
    dyn ToolRegistry,
    "The tool catalogue behind its guard."
);

#[cfg(feature = "cli")]
mod control_guard {
    use super::*;
    use crate::contracts::control::{BindOutcome, Control};

    guarded_adapter!(
        GuardedControl,
        dyn Control,
        "The control plane behind its guard."
    );

    impl Control for GuardedControl {
        fn runtime_dir(&self) -> Result<std::path::PathBuf, Error> {
            self.inner.call(|live| live.runtime_dir())
        }

        fn control_socket_path(&self, dir: &std::path::Path) -> Result<std::path::PathBuf, Error> {
            self.inner.call(|live| live.control_socket_path(dir))
        }

        fn prepare_dir(&self, dir: &std::path::Path) -> Result<(), Error> {
            self.inner.call(|live| live.prepare_dir(dir))
        }

        fn acquire_lock(&self, dir: &std::path::Path) -> Result<Box<dyn Send + Sync>, Error> {
            self.inner.call(|live| live.acquire_lock(dir))
        }

        fn bind<'a>(
            &'a self,
            path: &'a std::path::Path,
        ) -> Pin<Box<dyn Future<Output = Result<BindOutcome, Error>> + Send + 'a>> {
            guarded_await!(&self.inner, |live| live.bind(path))
        }

        fn connect<'a>(
            &'a self,
            path: &'a std::path::Path,
        ) -> Pin<
            Box<
                dyn Future<Output = Result<Arc<dyn crate::contracts::transport::Transport>, Error>>
                    + Send
                    + 'a,
            >,
        > {
            guarded_await!(&self.inner, |live| live.connect(path))
        }

        fn unlink(&self, path: &std::path::Path) -> Result<(), Error> {
            self.inner.call(|live| live.unlink(path))
        }
    }
}

#[cfg(feature = "cli")]
pub use control_guard::GuardedControl;

#[cfg(feature = "cli")]
mod daemon_guard {
    use super::*;
    use crate::contracts::control::ServerSocket;
    use crate::contracts::daemon::Daemon;
    use crate::domain::config::Limits;
    use crate::domain::policy::PolicySnapshot;
    use crate::domain::pricing::PricingTable;

    guarded_adapter!(GuardedDaemon, dyn Daemon, "The daemon behind its guard.");

    impl Daemon for GuardedDaemon {
        fn instance_id(&self) -> String {
            self.inner.value(String::new, |live| live.instance_id())
        }

        fn serve<'a>(
            &'a self,
            listener: Arc<dyn ServerSocket>,
            policy: PolicySnapshot,
            limits: Limits,
            pricing: PricingTable,
            socket_path: std::path::PathBuf,
        ) -> Pin<Box<dyn Future<Output = Result<(), Error>> + Send + 'a>> {
            guarded_await!(&self.inner, |live| live.serve(
                listener,
                policy,
                limits,
                pricing,
                socket_path
            ))
        }
    }
}

#[cfg(feature = "cli")]
pub use daemon_guard::GuardedDaemon;

// ---------------------------------------------------------------------------
// Clock
// ---------------------------------------------------------------------------

impl Clock for GuardedClock {
    fn now(&self) -> SystemTime {
        // An unavailable clock reports the epoch, never the wall clock: a plausible time would
        // hide that the module is gone.
        self.inner.value(SystemTime::now, |live| live.now())
    }
}

// ---------------------------------------------------------------------------
// Fs
// ---------------------------------------------------------------------------

impl Fs for GuardedFs {
    fn canonicalize<'a>(
        &'a self,
        path: &'a str,
        base: Option<&'a str>,
        follow_symlinks: bool,
    ) -> Pin<Box<dyn Future<Output = Result<String, Error>> + Send + 'a>> {
        guarded_await!(&self.inner, |live| live.canonicalize(
            path,
            base,
            follow_symlinks
        ))
    }

    fn read<'a>(
        &'a self,
        path: &'a str,
        max_bytes: Option<u64>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<u8>, Error>> + Send + 'a>> {
        guarded_await!(&self.inner, |live| live.read(path, max_bytes))
    }

    fn write<'a>(
        &'a self,
        path: &'a str,
        data: &'a [u8],
        max_bytes: Option<u64>,
    ) -> Pin<Box<dyn Future<Output = Result<(), Error>> + Send + 'a>> {
        guarded_await!(&self.inner, |live| live.write(path, data, max_bytes))
    }

    fn list<'a>(
        &'a self,
        path: &'a str,
        max_entries: Option<u64>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<String>, Error>> + Send + 'a>> {
        guarded_await!(&self.inner, |live| live.list(path, max_entries))
    }

    fn stat<'a>(
        &'a self,
        path: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<FsStat, Error>> + Send + 'a>> {
        guarded_await!(&self.inner, |live| live.stat(path))
    }

    fn prepare_temp_root(&self) -> Result<std::path::PathBuf, Error> {
        self.inner.call(|live| live.prepare_temp_root())
    }

    fn create_dir_all(&self, path: &str) -> Result<(), Error> {
        self.inner.call(|live| live.create_dir_all(path))
    }

    fn write_file(&self, path: &str, data: &[u8]) -> Result<(), Error> {
        self.inner.call(|live| live.write_file(path, data))
    }

    fn remove_file(&self, path: &str) -> Result<(), Error> {
        self.inner.call(|live| live.remove_file(path))
    }
}

// ---------------------------------------------------------------------------
// Process
// ---------------------------------------------------------------------------

impl Process for GuardedProcess {
    fn run(
        &self,
        request: ProcessRequest,
        cancel: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<ProcessOutput, Error>> + Send + '_>> {
        guarded_await!(&self.inner, |live| live.run(request, cancel))
    }
}

// ---------------------------------------------------------------------------
// Network
// ---------------------------------------------------------------------------

impl Network for GuardedNetwork {
    fn get<'a>(
        &'a self,
        url: &'a str,
        timeout: Duration,
        max_bytes: u64,
        cancel: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<HttpResponse, Error>> + Send + 'a>> {
        guarded_await!(&self.inner, |live| live
            .get(url, timeout, max_bytes, cancel))
    }
}

// ---------------------------------------------------------------------------
// Confinement
// ---------------------------------------------------------------------------

impl Confinement for GuardedConfinement {
    fn apply(&self, rules: &ConfinementRules) -> Result<ConfinementStatus, Error> {
        self.inner.call(|live| live.apply(rules))
    }

    fn status(&self) -> ConfinementStatus {
        self.inner.value(
            || {
                let mut status = ConfinementStatus::off();
                status.state = crate::domain::confinement::ConfinementState::Unavailable;
                status.detail = Some("the confinement module is unavailable".to_string());
                status
            },
            |live| live.status(),
        )
    }
}

// ---------------------------------------------------------------------------
// Provider
// ---------------------------------------------------------------------------

/// The provider's terminal item when a poll panics: the contract's own in-band failure shape, so
/// the loop turns it into `RunFailed { internal }` instead of ending the stream silently.
fn provider_terminal(
    guard: &Guarded<dyn Provider>,
    _seq: u64,
) -> crate::contracts::provider::ProviderEvent {
    crate::contracts::provider::ProviderEvent::RunEnded {
        stop_reason: StopReason::Other(PROVIDER_ERROR_STOP_REASON.to_string()),
        provider_details: json!({
            "code": "internal",
            "module": guard.module(),
            "kind": "module_retired",
        }),
    }
}

impl Provider for GuardedProvider {
    fn stream<'a>(
        &'a self,
        request: &'a ModelRequest,
        cancel: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<ProviderStream, Error>> + Send + 'a>> {
        let guard = Arc::clone(&self.inner);
        Box::pin(async move {
            let inner = guarded_await!(&guard, |live| live.stream(request, cancel)).await?;
            Ok(Box::pin(GuardedStream::new(inner, guard, provider_terminal)) as ProviderStream)
        })
    }

    fn provider_identity(&self) -> ProviderIdentity {
        self.inner.value(
            || ProviderIdentity {
                provider: "unavailable".to_string(),
                model: "unavailable".to_string(),
            },
            |live| live.provider_identity(),
        )
    }
}

// ---------------------------------------------------------------------------
// Policy
// ---------------------------------------------------------------------------

impl Policy for GuardedPolicy {
    fn authorize(
        &self,
        call: &ToolCall,
        effect: Effect,
        resource: Option<&str>,
        snapshot: &PolicySnapshot,
    ) -> PolicyDecision {
        // Fail closed: an unavailable policy never allows anything.
        self.inner.value(
            || PolicyDecision::Deny {
                reason: "the policy module is unavailable".to_string(),
            },
            |live| live.authorize(call, effect, resource, snapshot),
        )
    }
}

// ---------------------------------------------------------------------------
// Transform
// ---------------------------------------------------------------------------

impl Transform for GuardedTransform {
    fn transform(
        &self,
        raw: &serde_json::Value,
        call: &ToolCall,
    ) -> Result<serde_json::Value, Error> {
        self.inner.call(|live| live.transform(raw, call))
    }
}

// ---------------------------------------------------------------------------
// Approval
// ---------------------------------------------------------------------------

impl ApprovalSource for GuardedApprovalSource {
    /// A fresh token comes from the live source; a retired source yields an empty token, which
    /// can never match a real response — fail closed (R20).
    fn next_token(&self) -> String {
        self.inner.value(String::new, |live| live.next_token())
    }

    /// A panic while asking resolves to `Expired` — fail closed, never an implicit yes (R20).
    fn request<'a>(
        &'a self,
        request: &'a ApprovalRequest,
    ) -> Pin<Box<dyn Future<Output = ApprovalOutcome> + Send + 'a>> {
        let guard = Arc::clone(&self.inner);
        Box::pin(async move {
            let live = guard.live();
            let built =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| live.request(request)));
            let future = match built {
                Ok(future) => future,
                Err(_) => {
                    guard.retire();
                    return ApprovalOutcome::Expired;
                }
            };
            match std::panic::AssertUnwindSafe(future).catch_unwind().await {
                Ok(outcome) => outcome,
                Err(_) => {
                    guard.retire();
                    ApprovalOutcome::Expired
                }
            }
        })
    }
}

impl ApprovalRegistry for GuardedApprovalRegistry {
    fn bind(&self, run_id: &str, token: &str) {
        self.inner.value(|| (), |live| live.bind(run_id, token))
    }

    fn respond(&self, run_id: &str, call_id: &str, token: &str, outcome: ApprovalOutcome) -> bool {
        self.inner.value(
            || false,
            |live| live.respond(run_id, call_id, token, outcome),
        )
    }

    fn abort_run(&self, run_id: &str) {
        self.inner.value(|| (), |live| live.abort_run(run_id))
    }
}

// ---------------------------------------------------------------------------
// Session store
// ---------------------------------------------------------------------------

impl SessionStore for GuardedSessionStore {
    /// `open` never fails by contract: an unavailable store hands back the null log, so the run
    /// proceeds (its audit trail is simply absent) rather than failing on storage.
    fn open(&self, run_id: &str) -> Arc<dyn Session> {
        self.inner.value(
            || Arc::new(NullSession) as Arc<dyn Session>,
            |live| live.open(run_id),
        )
    }

    fn recorded(&self) -> Result<Vec<SessionRecord>, Error> {
        self.inner.call(|live| live.recorded())
    }

    fn replay(&self, run_id: &str) -> Result<Vec<SessionEntry>, Error> {
        self.inner.call(|live| live.replay(run_id))
    }
}

// ---------------------------------------------------------------------------
// Conversation store
// ---------------------------------------------------------------------------

impl ConversationStore for GuardedConversationStore {
    fn load(&self, session_id: &str) -> Result<Vec<Message>, Error> {
        self.inner.call(|live| live.load(session_id))
    }

    fn save(&self, session_id: &str, messages: &[Message]) -> Result<(), Error> {
        self.inner.call(|live| live.save(session_id, messages))
    }
}

// ---------------------------------------------------------------------------
// Run service
// ---------------------------------------------------------------------------

/// The run stream's terminal item when a poll panics: `RunFailed { internal }` at the next
/// sequence number, so the client sees a failure instead of a truncated stream.
fn run_terminal(guard: &Guarded<dyn RunService>, seq: u64) -> RunEvent {
    RunEvent {
        seq,
        kind: RunEventKind::RunFailed {
            error: guard.retired_error(),
        },
    }
}

impl RunService for GuardedRunService {
    fn run(&self, request: RunRequest, cancel: CancellationToken) -> RunEventStream {
        let guard = Arc::clone(&self.inner);
        let live = guard.live();
        let built =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| live.run(request, cancel)));
        match built {
            Ok(stream) => {
                Box::pin(GuardedStream::new(stream, guard, run_terminal)) as RunEventStream
            }
            Err(_) => {
                // The call itself panicked: retire and stream one terminal failure.
                guard.retire();
                let event = run_terminal(&guard, 0);
                Box::pin(futures_util::stream::iter(vec![event])) as RunEventStream
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Diagnostics, config, tool registry
// ---------------------------------------------------------------------------

impl Diagnostics for GuardedDiagnostics {
    fn report(&self, event: Diagnostic) {
        self.inner.value(|| (), move |live| live.report(event));
    }
}

impl Config for GuardedConfig {
    fn app(&self) -> Result<crate::domain::config::AppConfig, Error> {
        self.inner.call(|live| live.app())
    }

    fn policy(
        &self,
        profile: Option<&str>,
    ) -> Result<crate::domain::policy::PolicySnapshot, Error> {
        self.inner.call(|live| live.policy(profile))
    }

    fn resolve_path(&self) -> Result<std::path::PathBuf, Error> {
        self.inner.call(|live| live.resolve_path())
    }

    fn load_candidate(
        &self,
        path: &std::path::Path,
        overrides: crate::domain::config::ConfigOverrides,
        mcp_servers: Vec<crate::contracts::config::McpServerConfig>,
    ) -> Result<crate::domain::config::AppConfig, Error> {
        self.inner
            .call(|live| live.load_candidate(path, overrides, mcp_servers))
    }
}

impl ToolRegistry for GuardedToolRegistry {
    fn catalogue(&self) -> ToolCatalog {
        self.inner.value(ToolCatalog::new, |live| live.catalogue())
    }
}
