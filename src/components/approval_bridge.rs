//! The approval bridge (R20): the [`ApprovalSource`] the run loop waits on, plus the
//! [`ApprovalRegistry`] the daemon routes a client's `approval.respond` through.
//!
//! A pending approval is keyed by its token and bound to its run when the runtime first
//! forwards the `ApprovalRequired` event. A late or duplicate response is ignored
//! deterministically; a run's pending approvals are resolved as `Expired` (fail closed)
//! when its client disconnects. A timeout (the loop's bounded wait) drops the pending
//! future, which removes its own entry — no stale approvals accumulate.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use tokio::sync::oneshot;

use crate::contracts::approval::{ApprovalRegistry, ApprovalSource};
use crate::domain::approval::{ApprovalOutcome, ApprovalRequest};

struct Pending {
    run_id: Option<String>,
    call_id: String,
    tx: Option<oneshot::Sender<ApprovalOutcome>>,
}

/// The single approval source/registry for a daemon lifetime.
#[derive(Clone, Default)]
pub struct ApprovalBridge {
    pending: Arc<Mutex<HashMap<String, Pending>>>,
}

impl ApprovalBridge {
    pub fn new() -> Self {
        Self::default()
    }

    fn random_token() -> String {
        crate::facades::random::hex(8)
    }
}

impl ApprovalSource for ApprovalBridge {
    fn next_token(&self) -> String {
        Self::random_token()
    }

    fn request<'a>(
        &'a self,
        request: &'a ApprovalRequest,
    ) -> Pin<Box<dyn Future<Output = ApprovalOutcome> + Send + 'a>> {
        let (tx, rx) = oneshot::channel();
        let token = request.token.clone();
        let call_id = request.tool_call.id.as_str().to_string();
        self.pending
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(
                token.clone(),
                Pending {
                    run_id: None,
                    call_id,
                    tx: Some(tx),
                },
            );

        let pending = self.pending.clone();
        Box::pin(async move {
            // On drop (the loop's bounded wait elapsing) remove the pending entry so an
            // expired approval does not leak. A resolved approval is removed by `respond`/
            // `abort_run`; this second removal is a no-op.
            struct Cleanup {
                pending: Arc<Mutex<HashMap<String, Pending>>>,
                token: String,
            }
            impl Drop for Cleanup {
                fn drop(&mut self) {
                    self.pending
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .remove(&self.token);
                }
            }
            let _cleanup = Cleanup { pending, token };
            // A dropped sender (abort_run) or an error resolves to Expired — fail closed.
            rx.await.unwrap_or(ApprovalOutcome::Expired)
        })
    }
}

impl ApprovalRegistry for ApprovalBridge {
    fn bind(&self, run_id: &str, token: &str) {
        let mut guard = self.pending.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(pending) = guard.get_mut(token) {
            pending.run_id = Some(run_id.to_string());
        }
    }

    fn respond(&self, run_id: &str, call_id: &str, token: &str, outcome: ApprovalOutcome) -> bool {
        let mut guard = self.pending.lock().unwrap_or_else(|p| p.into_inner());
        let Some(pending) = guard.get_mut(token) else {
            return false; // late or duplicate: unknown token
        };
        if pending.run_id.as_deref() != Some(run_id) || pending.call_id != call_id {
            return false; // mismatched response
        }
        if let Some(tx) = pending.tx.take() {
            let _ = tx.send(outcome);
        }
        guard.remove(token);
        true
    }

    fn abort_run(&self, run_id: &str) {
        let tokens: Vec<String> = {
            let guard = self.pending.lock().unwrap_or_else(|p| p.into_inner());
            guard
                .iter()
                .filter(|(_, p)| p.run_id.as_deref() == Some(run_id))
                .map(|(t, _)| t.clone())
                .collect()
        };
        let mut guard = self.pending.lock().unwrap_or_else(|p| p.into_inner());
        for token in tokens {
            if let Some(pending) = guard.get_mut(&token) {
                if let Some(tx) = pending.tx.take() {
                    let _ = tx.send(ApprovalOutcome::Expired);
                }
            }
            guard.remove(&token);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::approval::ApprovalId;
    use crate::domain::tool::{ToolArguments, ToolCall, ToolId};

    fn approval_request(token: &str, call_id: &str) -> ApprovalRequest {
        ApprovalRequest {
            id: ApprovalId::new(1),
            tool_call: ToolCall {
                id: ToolId::new(call_id),
                name: "echo".to_string(),
                arguments: ToolArguments::from_json(serde_json::json!({})),
            },
            wait_ms: 1000,
            reason: "test".to_string(),
            token: token.to_string(),
            resource: None,
            effect: None,
        }
    }

    #[tokio::test]
    async fn respond_resolves_the_pending_approval() {
        let bridge = ApprovalBridge::new();
        let token = "tok1";
        let request = approval_request(token, "call1");
        let fut = bridge.request(&request);
        bridge.bind("run1", token);
        assert!(bridge.respond("run1", "call1", token, ApprovalOutcome::Approved));
        assert_eq!(fut.await, ApprovalOutcome::Approved);
    }

    #[tokio::test]
    async fn late_or_duplicate_response_is_ignored() {
        let bridge = ApprovalBridge::new();
        let token = "tok2";
        let request = approval_request(token, "call1");
        let fut = bridge.request(&request);
        bridge.bind("run1", token);
        assert!(bridge.respond("run1", "call1", token, ApprovalOutcome::Denied));
        assert!(!bridge.respond("run1", "call1", token, ApprovalOutcome::Approved));
        assert_eq!(fut.await, ApprovalOutcome::Denied);
    }

    #[tokio::test]
    async fn mismatched_run_or_call_is_ignored() {
        let bridge = ApprovalBridge::new();
        let token = "tok3";
        let request = approval_request(token, "call1");
        let fut = bridge.request(&request);
        bridge.bind("run1", token);
        assert!(!bridge.respond("run2", "call1", token, ApprovalOutcome::Approved));
        assert!(!bridge.respond("run1", "call9", token, ApprovalOutcome::Approved));
        bridge.abort_run("run1");
        assert_eq!(fut.await, ApprovalOutcome::Expired);
    }

    #[tokio::test]
    async fn abort_run_fails_closed() {
        let bridge = ApprovalBridge::new();
        let token = "tok4";
        let request = approval_request(token, "call1");
        let fut = bridge.request(&request);
        bridge.bind("run1", token);
        bridge.abort_run("run1");
        assert_eq!(fut.await, ApprovalOutcome::Expired);
    }

    #[tokio::test]
    async fn timeout_removes_the_pending_entry() {
        let bridge = ApprovalBridge::new();
        let token = "tok5";
        let request = approval_request(token, "call1");
        let fut = bridge.request(&request);
        bridge.bind("run1", token);
        // The loop's bounded wait drops the pending future on timeout; the dropped future
        // must remove its own entry.
        let _ = tokio::time::timeout(std::time::Duration::from_millis(1), fut).await;
        assert!(
            bridge
                .pending
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .is_empty(),
            "a timed-out approval must not leak its pending entry"
        );
    }
}
