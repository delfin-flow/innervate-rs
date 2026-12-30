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
use crate::contracts::confinement::Confinement;
use crate::contracts::conversation::ConversationStore;
use crate::contracts::fs::{Fs, FsStat};
use crate::contracts::network::{HttpResponse, Network};
use crate::contracts::policy::Policy;
use crate::contracts::process::{Process, ProcessOutput, ProcessRequest};
use crate::contracts::provider::{Provider, ProviderIdentity, ProviderStream};
use crate::contracts::run_service::{RunEventStream, RunService};
use crate::contracts::session::{Session, SessionStore};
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

use crate::components::session::NullSession;

/// The one error a null object produces: the capability is not there, and here is which one.
pub fn missing(module: &'static str) -> Error {
    Error::with_detail(
        ErrorCode::CapabilityMissing,
        json!({ "module": module, "kind": "null_object" }),
    )
}

/// A null object's one type-level fact: it can produce the `Arc` of the contract it nullifies.
/// `boot`'s [`crate::components::module_builder::build_module`] is generic over this, alongside
/// [`crate::components::guarded::GuardedAdapter`], so a plain function replaces a macro.
pub trait NullObject<C: ?Sized + Send + Sync + 'static>: Send + Sync + 'static {
    fn null() -> Arc<C>;
}

/// Declare one null object: the `module` name it reports, a constructor, and the canonical
/// default name. The trait impls below stay explicit — a macro that guessed every method shape
/// would be the thing this card deliberately avoids.
macro_rules! null_object {
    ($name:ident, $contract:ty, $default:literal, $doc:literal) => {
        #[doc = $doc]
        pub struct $name {
            module: &'static str,
        }

        impl $name {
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

        impl Default for $name {
            fn default() -> Self {
                Self::new($default)
            }
        }

        impl NullObject<$contract> for $name {
            fn null() -> Arc<$contract> {
                Arc::new(Self::default())
            }
        }
    };
}

null_object!(
    NullClock,
    dyn Clock,
    "clock",
    "A clock with no time source: `now` reports the epoch."
);
null_object!(
    NullFs,
    dyn Fs,
    "fs",
    "No file system: every operation fails closed."
);
null_object!(
    NullProcess,
    dyn Process,
    "process",
    "No process supervisor: nothing can be spawned."
);
null_object!(
    NullNetwork,
    dyn Network,
    "network",
    "No egress: every request fails closed."
);
null_object!(
    NullConfinement,
    dyn Confinement,
    "confinement",
    "No kernel boundary: `apply` fails closed, `status` reports `unavailable`."
);
null_object!(
    NullProvider,
    dyn Provider,
    "provider",
    "No model provider: no turn can be streamed."
);
null_object!(
    NullPolicy,
    dyn Policy,
    "policy",
    "No policy: every decision is a denial."
);
null_object!(
    NullTransform,
    dyn Transform,
    "transform",
    "No transform: no raw output passes."
);
null_object!(
    NullApprovalSource,
    dyn ApprovalSource,
    "approval",
    "Nobody to ask: an approval request expires (fail closed)."
);
null_object!(
    NullApprovalRegistry,
    dyn ApprovalRegistry,
    "approval",
    "No pending approvals: nothing can be bound, resolved or aborted."
);
null_object!(
    NullSessionStore,
    dyn SessionStore,
    "session_store",
    "No session storage: nothing is recorded, nothing replays."
);
null_object!(
    NullRunService,
    dyn RunService,
    "run_service",
    "No run loop: every run fails closed as `capability_missing`."
);
null_object!(
    NullConversationStore,
    dyn ConversationStore,
    "conversation_store",
    "No conversation storage: nothing is loaded or saved."
);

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
                            tools: crate::domain::tool::ToolCatalog::new(),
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
                    tools: crate::domain::tool::ToolCatalog::new(),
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
