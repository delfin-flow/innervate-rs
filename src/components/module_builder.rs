//! The boot wiring helpers (D17): declare a module, register its null object, guard the real
//! instance, and register the guarded one — as plain generic functions, not a macro.
//!
//! `boot.rs` is the only constructor/registrar (R7); this module holds the *shape* of that
//! wiring so `boot.rs` reads as a list of module declarations. A design pattern (one trait,
//! [`GuardedAdapter`], plus one generic function, [`build_module`]) replaces the `module!` macro:
//! the compiler monomorphises `build_module` per contract, so the three steps exist once in
//! source and N times in the binary (a design pattern over metaprogramming).

use std::sync::Arc;

use serde_json::json;

use crate::components::containment::{Guarded, ModuleStatus};
use crate::components::guarded::GuardedAdapter;
use crate::components::null::NullObject;
use crate::contracts::diagnostics::{Diagnostic, Diagnostics};
use crate::domain::error::Error;
use crate::registry::app;

/// The two reporting collaborators every module step needs, in one place.
pub struct Wiring {
    pub diagnostics: Arc<dyn Diagnostics>,
    pub status: Arc<ModuleStatus>,
}

impl Wiring {
    pub fn new(diagnostics: Arc<dyn Diagnostics>, status: Arc<ModuleStatus>) -> Self {
        Self {
            diagnostics,
            status,
        }
    }
}

/// Build one module's guard, reporting a construction failure instead of returning it.
///
/// The failure is not silent and it is not fatal: the operator reads it, `runtime.status` names
/// the module, and the null object answers every call as `capability_missing`.
fn build_guard<C: ?Sized + Send + Sync + 'static>(
    module: &'static str,
    built: Result<Arc<C>, Error>,
    null: Arc<C>,
    diagnostics: &Arc<dyn Diagnostics>,
    status: &Arc<ModuleStatus>,
) -> Arc<Guarded<C>> {
    status.declare(module);
    match built {
        Ok(live) => Arc::new(Guarded::new(
            module,
            live,
            null,
            Arc::clone(diagnostics),
            Arc::clone(status),
        )),
        Err(error) => {
            diagnostics.report(
                Diagnostic::error(
                    module,
                    "module failed to construct; its null object is serving instead",
                )
                .with_detail(json!({ "error": error })),
            );
            status.retire(module);
            Arc::new(Guarded::new(
                module,
                Arc::clone(&null),
                null,
                Arc::clone(diagnostics),
                Arc::clone(status),
            ))
        }
    }
}

/// Declare one module: register its null object first (D17 clause 2), build the real one, guard
/// whatever was built, register the guarded instance, and hand it back for the components.
///
/// `C` is the contract type (`dyn Fs`, `dyn Provider`, …), `N` the null object type
/// ([`NullObject`]), `A` the adapter that wraps the guard as `Arc<C>` ([`GuardedAdapter`]).
/// The three steps are written once; the compiler generates one copy per module.
pub fn build_module<C, N, A>(
    wiring: &Wiring,
    module: &'static str,
    built: Result<Arc<C>, Error>,
) -> Arc<C>
where
    C: ?Sized + Send + Sync + 'static,
    N: NullObject<C>,
    A: GuardedAdapter<C>,
{
    let null: Arc<C> = N::null();
    app::register(Arc::clone(&null));
    let guard = build_guard(module, built, null, &wiring.diagnostics, &wiring.status);
    let retired = guard.is_retired();
    let live: Arc<C> = A::wrap(guard);
    app::register(Arc::clone(&live));
    // One lifecycle line per module: the operator sees what boot actually registered and in
    // which order (a failed module already reported itself in `build_guard`).
    if !retired {
        wiring
            .diagnostics
            .report(Diagnostic::info("boot", format!("registered {module}")));
    }
    live
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::containment::ModuleStatus;
    use crate::components::null::NullFs;
    use crate::contracts::fs::Fs;
    use crate::facades::diagnostics::NullDiagnostics;

    #[test]
    fn a_module_that_cannot_construct_leaves_its_null_object_serving() {
        let status = Arc::new(ModuleStatus::new());
        let diagnostics: Arc<dyn Diagnostics> = Arc::new(NullDiagnostics);
        let guard = build_guard::<dyn Fs>(
            "fs",
            Err(Error::internal("fixture: the facade refused its root")),
            Arc::new(NullFs::default()) as Arc<dyn Fs>,
            &diagnostics,
            &status,
        );
        // The daemon is still serving: the module answers, as its null object.
        assert!(guard.is_retired());
        assert!(!status.is_healthy("fs"));
        let call = guard.call(|_live| Ok(()));
        assert!(call.is_ok(), "the null object still fills the contract");
    }
}
