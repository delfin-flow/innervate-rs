//! Singleton containment (D17/R32, clause 3): one guard per module, applied at construction.
//!
//! A JigsawFlow singleton is assumed reliable by construction. When one is not — third-party
//! code, an unforeseen panic — the failure must not take the daemon with it and must not make
//! every call site check for it. The guard owns the module's **slot**:
//!
//! ```text
//! call → catch_unwind → (panic) report · drop the instance · swap the slot to the null object
//!                     → `internal { module }`
//! ```
//!
//! Every later call reaches the null object and fails closed as `capability_missing`. The real
//! instance is never retried, rebuilt or re-registered: **retired until restart** (D17 clause 4).
//!
//! Why the guard owns the slot: `singleton-registry` replaces a registration atomically but keeps
//! existing `Arc`s valid, and the run loop holds its collaborators as injected fields. A
//! registry-level swap alone would never reach the call sites; the slot inside the `Arc` does.
//! Boot re-registers the null as well so the registry tells the same truth, but the slot is the
//! mechanism.

use std::panic::AssertUnwindSafe;
use std::pin::Pin;
use std::sync::{Arc, Mutex, RwLock};
use std::task::{Context, Poll};

use futures_util::FutureExt;

use serde::Serialize;
use serde_json::json;

use crate::contracts::diagnostics::{Diagnostic, Diagnostics};
use crate::domain::error::{Error, ErrorCode};

/// What the daemon tells the host about one module (`runtime.status`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModuleHealth {
    pub name: &'static str,
    /// `false` means the module is its null object: it failed to construct, or it panicked and
    /// was retired. It is never "probably fine".
    pub healthy: bool,
}

/// The module roster: which capabilities exist and which are still their real instance.
///
/// Boot declares every module once; the guard marks one unavailable when it retires it. A single
/// small aggregate, so `runtime.status` never reaches into a guard or the registry — and so a
/// module's health is one fact, held once.
#[derive(Default)]
pub struct ModuleStatus {
    /// Declaration order, so the report is stable across runs.
    order: Mutex<Vec<&'static str>>,
    unhealthy: Mutex<Vec<&'static str>>,
}

impl ModuleStatus {
    pub fn new() -> Self {
        Self::default()
    }

    /// Boot's declaration: the module exists (healthy unless already marked otherwise).
    pub fn declare(&self, module: &'static str) {
        let mut order = self.order.lock().unwrap_or_else(|p| p.into_inner());
        if !order.contains(&module) {
            order.push(module);
        }
    }

    /// The module is its null object: it never constructed, or it panicked and was retired.
    pub fn retire(&self, module: &'static str) {
        self.declare(module);
        let mut unhealthy = self.unhealthy.lock().unwrap_or_else(|p| p.into_inner());
        if !unhealthy.contains(&module) {
            unhealthy.push(module);
        }
    }

    pub fn is_healthy(&self, module: &'static str) -> bool {
        !self
            .unhealthy
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .contains(&module)
    }

    /// The roster in declaration order, as `runtime.status` serialises it.
    pub fn modules(&self) -> Vec<ModuleHealth> {
        let unhealthy = self.unhealthy.lock().unwrap_or_else(|p| p.into_inner());
        self.order
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .map(|module| ModuleHealth {
                name: module,
                healthy: !unhealthy.contains(module),
            })
            .collect()
    }
}

/// One module's guarded slot.
///
/// `C` is the contract type (`dyn Fs`, `dyn Provider`, …), so the wrapper per contract is a thin
/// adapter and the containment itself exists once.
pub struct Guarded<C: ?Sized + 'static> {
    slot: RwLock<Arc<C>>,
    null: Arc<C>,
    module: &'static str,
    diagnostics: Arc<dyn Diagnostics>,
    status: Arc<ModuleStatus>,
}

impl<C: ?Sized + 'static> Guarded<C> {
    pub fn new(
        module: &'static str,
        live: Arc<C>,
        null: Arc<C>,
        diagnostics: Arc<dyn Diagnostics>,
        status: Arc<ModuleStatus>,
    ) -> Self {
        Self {
            slot: RwLock::new(live),
            null,
            module,
            diagnostics,
            status,
        }
    }

    pub fn module(&self) -> &'static str {
        self.module
    }

    /// The instance a call must use right now: the real module, or its null object once retired.
    pub fn live(&self) -> Arc<C> {
        Arc::clone(&self.slot.read().unwrap_or_else(|p| p.into_inner()))
    }

    /// Whether the module is serving as its null object.
    pub fn is_retired(&self) -> bool {
        Arc::ptr_eq(
            &self.slot.read().unwrap_or_else(|p| p.into_inner()),
            &self.null,
        )
    }

    /// Retire the module: report, drop the instance, swap the slot to the null object.
    ///
    /// Called from the containment paths below. Idempotent — a second panic during unwinding
    /// still lands on the null object (and reports again, which is honest, not noisy).
    pub fn retire(&self) {
        {
            let mut slot = self.slot.write().unwrap_or_else(|p| p.into_inner());
            *slot = Arc::clone(&self.null);
        }
        self.status.retire(self.module);
        self.diagnostics.report(
            Diagnostic::error(
                self.module,
                "module panicked; it has been retired to its null object until restart",
            )
            .with_detail(json!({ "kind": "module_retired" })),
        );
    }

    /// The typed error a contained panic returns: `internal`, naming the module (R5).
    pub fn retired_error(&self) -> Error {
        Error::with_detail(
            ErrorCode::Internal,
            json!({ "module": self.module, "kind": "module_retired" }),
        )
    }

    /// Run one fallible call under the boundary.
    ///
    /// The closure receives the live instance; a panic in it (or in a facade's synchronous part)
    /// retires the module and returns `internal { module }`. The error is built here, once.
    pub fn call<T>(&self, f: impl FnOnce(&Arc<C>) -> Result<T, Error>) -> Result<T, Error> {
        match self.contain(f) {
            Some(result) => result,
            None => Err(self.retired_error()),
        }
    }

    /// Run one infallible call under the boundary. On panic the module is retired and the
    /// caller-supplied fail-closed value is returned instead.
    pub fn value<T>(&self, fallback: impl FnOnce() -> T, f: impl FnOnce(&Arc<C>) -> T) -> T {
        match self.contain(f) {
            Some(value) => value,
            None => fallback(),
        }
    }

    /// Await one fallible call whose future the adapter already built from the live instance.
    ///
    /// The interesting panic is the second one: a facade that panics half-way through an I/O
    /// wait must not leave the caller without an answer (the adapter contains the *build* half
    /// with `catch_unwind` and hands the future here).
    pub async fn contained<T>(
        &self,
        future: Pin<Box<dyn std::future::Future<Output = Result<T, Error>> + Send + '_>>,
    ) -> Result<T, Error> {
        match AssertUnwindSafe(future).catch_unwind().await {
            Ok(result) => result,
            Err(_) => {
                self.retire();
                Err(self.retired_error())
            }
        }
    }

    /// One stream poll under the boundary: `Some(poll)` when it returned, `None` when it
    /// panicked (the module is retired). The adapter turns the `None` into its contract's
    /// terminal event, so a consumer is never left waiting on a dead stream.
    pub fn poll_stream<T>(
        &self,
        poll: impl FnOnce() -> Poll<Option<T>>,
    ) -> Option<Poll<Option<T>>> {
        self.contain(|_| poll())
    }

    fn contain<T>(&self, f: impl FnOnce(&Arc<C>) -> T) -> Option<T> {
        let live = self.live();
        match std::panic::catch_unwind(AssertUnwindSafe(|| f(&live))) {
            Ok(value) => Some(value),
            Err(_) => {
                self.retire();
                None
            }
        }
    }
}

/// A stream that guards every poll of an inner stream (D17: containment covers the *stream*,
/// not only the call that produced it — a panic mid-stream would otherwise end a client's
/// connection with no terminal event).
///
/// `terminal` produces the contract's terminal item once, on the first panic; after that the
/// stream is exhausted.
pub struct GuardedStream<G: ?Sized + 'static, T> {
    inner: Pin<Box<dyn futures_core::Stream<Item = T> + Send + 'static>>,
    guard: Arc<Guarded<G>>,
    /// How many items were yielded: the run-event stream numbers its items from zero, so this
    /// is also the sequence number the synthetic terminal event must carry.
    next_seq: u64,
    done: bool,
    terminal: fn(&Guarded<G>, u64) -> T,
}

impl<G: ?Sized + 'static, T> GuardedStream<G, T> {
    pub fn new(
        inner: Pin<Box<dyn futures_core::Stream<Item = T> + Send + 'static>>,
        guard: Arc<Guarded<G>>,
        terminal: fn(&Guarded<G>, u64) -> T,
    ) -> Self {
        Self {
            inner,
            guard,
            next_seq: 0,
            done: false,
            terminal,
        }
    }
}

impl<G: ?Sized + 'static, T> futures_core::Stream for GuardedStream<G, T> {
    type Item = T;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        if this.done {
            return Poll::Ready(None);
        }
        let inner = &mut this.inner;
        match this.guard.poll_stream(move || inner.as_mut().poll_next(cx)) {
            Some(poll) => {
                match poll {
                    Poll::Ready(None) => this.done = true,
                    Poll::Ready(Some(_)) => this.next_seq = this.next_seq.saturating_add(1),
                    Poll::Pending => {}
                }
                poll
            }
            None => {
                this.done = true;
                let seq = this.next_seq;
                Poll::Ready(Some((this.terminal)(&this.guard, seq)))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The live instance and its null object: the null variant is what a retired slot holds.
    struct Boom {
        is_null: bool,
    }

    impl Boom {
        fn live() -> Arc<Boom> {
            Arc::new(Boom { is_null: false })
        }

        fn null() -> Arc<Boom> {
            Arc::new(Boom { is_null: true })
        }

        fn ok(&self) -> Result<u8, Error> {
            if self.is_null {
                return Err(Error::internal("the null object"));
            }
            Ok(7)
        }

        fn bang(&self) -> Result<u8, Error> {
            panic!("fixture panic")
        }

        fn number(&self) -> u8 {
            7
        }

        fn explode(&self) -> u8 {
            panic!("fixture panic")
        }
    }

    fn guarded() -> (Arc<Guarded<Boom>>, Arc<ModuleStatus>) {
        let status = Arc::new(ModuleStatus::new());
        status.declare("boom");
        let guard = Arc::new(Guarded::new(
            "boom",
            Boom::live(),
            Boom::null(),
            Arc::new(crate::facades::diagnostics::NullDiagnostics),
            Arc::clone(&status),
        ));
        (guard, status)
    }

    #[test]
    fn a_healthy_call_passes_through() {
        let (guard, status) = guarded();
        assert_eq!(guard.call(|live| live.ok()).unwrap_or(0), 7);
        assert!(status.is_healthy("boom"));
        assert!(!guard.is_retired());
    }

    #[test]
    fn a_panic_retires_the_module_and_the_next_call_fails_closed() {
        let (guard, status) = guarded();
        // The first panic is contained: the call reports `internal`, naming the module.
        let error = guard
            .call(|live| live.bang())
            .expect_err("the panicking call fails closed");
        assert_eq!(error.code(), ErrorCode::Internal);
        assert_eq!(
            error.detail().and_then(|d| d["module"].as_str()),
            Some("boom")
        );
        // Retired: unhealthy, slot swapped, and the next call still fails (as the null object).
        assert!(!status.is_healthy("boom"));
        assert!(guard.is_retired());
        assert!(guard.call(|live| live.ok()).is_err());
        assert_eq!(
            status.modules(),
            vec![ModuleHealth {
                name: "boom",
                healthy: false
            }]
        );
    }

    #[test]
    fn the_infallible_boundary_returns_its_fallback() {
        let (guard, _status) = guarded();
        assert_eq!(guard.value(|| 0, |live| live.number()), 7);
        assert_eq!(guard.value(|| 0, |live| live.explode()), 0);
        assert!(guard.is_retired());
    }

    #[tokio::test]
    async fn an_async_panic_is_contained_while_the_future_is_polled() {
        let (guard, _status) = guarded();
        let ok = guard.live();
        let ok = guard.contained(Box::pin(async move { ok.ok() })).await;
        assert_eq!(ok.unwrap_or(0), 7);

        let boom = guard.live();
        let failed = guard.contained(Box::pin(async move { boom.bang() })).await;
        assert!(failed.is_err());
        assert!(guard.is_retired());
    }
}
