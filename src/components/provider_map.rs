//! Per-request provider routing (R6's provider axis, D10/R31).
//!
//! The run loop streams from one injected [`Provider`] contract; this component is the
//! plain, boot-wired map behind it. A request with no selection uses the boot default (the
//! run's selection lives in config); a request carrying a [`ModelSelection`] routes by
//! provider name, so an expert call (S5) picks a cheaper model without a second locator or
//! a global model (R8) — `boot.rs` remains the only constructor.
//!
//! An unknown provider name fails closed (`capability_missing`): silently falling back to
//! the default provider would run an expert call on the parent's model, which is exactly
//! the cost the selection exists to avoid (R20).

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use serde_json::json;
use tokio_util::sync::CancellationToken;

use crate::contracts::provider::{Provider, ProviderIdentity, ProviderStream};
use crate::domain::error::{Error, ErrorCode};
use crate::domain::request::{ModelRequest, ModelSelection};

/// A provider map: a boot default plus providers keyed by stable provider name.
pub struct ProviderMap {
    default: Arc<dyn Provider>,
    by_provider: BTreeMap<String, Arc<dyn Provider>>,
}

impl ProviderMap {
    pub fn new(default: Arc<dyn Provider>) -> Self {
        Self {
            default,
            by_provider: BTreeMap::new(),
        }
    }

    /// Register a provider under its own identity's provider name. The adapter itself
    /// honours a per-request model, so one entry serves every model of that provider.
    pub fn with(mut self, provider: Arc<dyn Provider>) -> Self {
        let name = provider.provider_identity().provider;
        self.by_provider.insert(name, provider);
        self
    }

    /// The provider that serves a request: the boot default when the request selects
    /// nothing, otherwise the named provider or a typed refusal. A selection naming the
    /// default provider's own identity resolves to the default (so a `ProviderMap::new(default)`
    /// works without re-registering it); an unknown name still fails closed (D29/R20).
    fn resolve(&self, selection: Option<&ModelSelection>) -> Result<&Arc<dyn Provider>, Error> {
        match selection {
            None => Ok(&self.default),
            Some(selection) => {
                if let Some(provider) = self.by_provider.get(&selection.provider) {
                    return Ok(provider);
                }
                if selection.provider == self.default.provider_identity().provider {
                    return Ok(&self.default);
                }
                Err(Error::with_detail(
                    ErrorCode::CapabilityMissing,
                    json!({
                        "reason": "provider_not_registered",
                        "provider": selection.provider.as_str(),
                        "model": selection.model.as_str(),
                    }),
                ))
            }
        }
    }
}

impl Provider for ProviderMap {
    fn stream<'a>(
        &'a self,
        request: &'a ModelRequest,
        cancel: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<ProviderStream, Error>> + Send + 'a>> {
        Box::pin(async move {
            let provider = self.resolve(request.selection.as_ref())?;
            provider.stream(request, cancel).await
        })
    }

    fn provider_identity(&self) -> ProviderIdentity {
        self.default.provider_identity()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use futures_util::stream;
    use serde_json::Value;

    use super::*;
    use crate::contracts::provider::ProviderEvent;
    use crate::contracts::tool::ToolCatalog;
    use crate::domain::event::StopReason;
    use crate::domain::message::Message;

    /// A provider whose identity is fixed and which records the model it was asked for.
    struct NamedProvider {
        provider: &'static str,
        model: &'static str,
        seen: Mutex<Vec<Option<String>>>,
    }

    impl Provider for NamedProvider {
        fn stream<'a>(
            &'a self,
            request: &'a ModelRequest,
            _cancel: CancellationToken,
        ) -> Pin<Box<dyn Future<Output = Result<ProviderStream, Error>> + Send + 'a>> {
            Box::pin(async move {
                self.seen.lock().unwrap().push(
                    request
                        .selection
                        .as_ref()
                        .map(|selection| selection.model.clone()),
                );
                let events = vec![ProviderEvent::RunEnded {
                    stop_reason: StopReason::Completed,
                    provider_details: Value::Null,
                }];
                Ok(Box::pin(stream::iter(events)) as ProviderStream)
            })
        }

        fn provider_identity(&self) -> ProviderIdentity {
            ProviderIdentity {
                provider: self.provider.to_string(),
                model: self.model.to_string(),
            }
        }
    }

    fn request(selection: Option<ModelSelection>) -> ModelRequest {
        ModelRequest {
            messages: vec![Message::user("hi")],
            tools: ToolCatalog::new(),
            budget: crate::domain::budget::Budget::default(),
            provider_details: Value::Null,
            selection,
        }
    }

    #[tokio::test]
    async fn no_selection_uses_the_boot_default() {
        let default = Arc::new(NamedProvider {
            provider: "demo",
            model: "demo-model",
            seen: Mutex::new(Vec::new()),
        });
        let map = ProviderMap::new(default.clone());
        let _ = map
            .stream(&request(None), CancellationToken::new())
            .await
            .expect("the default provider streams");
        assert_eq!(default.seen.lock().unwrap().len(), 1);
        assert_eq!(map.provider_identity().provider, "demo");
    }

    #[tokio::test]
    async fn a_selection_routes_by_provider_name() {
        let default = Arc::new(NamedProvider {
            provider: "demo",
            model: "demo-model",
            seen: Mutex::new(Vec::new()),
        });
        let genai = Arc::new(NamedProvider {
            provider: "genai",
            model: "expensive",
            seen: Mutex::new(Vec::new()),
        });
        let map = ProviderMap::new(default.clone()).with(genai.clone());

        let selection = ModelSelection::new("genai", "cheap");
        let _ = map
            .stream(&request(Some(selection)), CancellationToken::new())
            .await
            .expect("the named provider streams");

        assert!(
            default.seen.lock().unwrap().is_empty(),
            "the default must not run the expert call"
        );
        assert_eq!(
            genai.seen.lock().unwrap().as_slice(),
            &[Some("cheap".to_string())],
            "the per-request model reaches the adapter"
        );
    }

    #[tokio::test]
    async fn a_selection_naming_the_default_identity_uses_the_default() {
        let default = Arc::new(NamedProvider {
            provider: "demo",
            model: "demo-model",
            seen: Mutex::new(Vec::new()),
        });
        // Only the default is registered; a ProviderMap like this used to refuse `demo`.
        let map = ProviderMap::new(default.clone());
        let selection = ModelSelection::new("demo", "overridden-model");
        let _ = map
            .stream(&request(Some(selection)), CancellationToken::new())
            .await
            .expect("the default identity resolves to the default provider");
        assert_eq!(
            default.seen.lock().unwrap().as_slice(),
            &[Some("overridden-model".to_string())],
            "the per-request model still reaches the adapter"
        );
    }

    #[tokio::test]
    async fn an_unregistered_provider_fails_closed() {
        let map = ProviderMap::new(Arc::new(NamedProvider {
            provider: "demo",
            model: "demo-model",
            seen: Mutex::new(Vec::new()),
        }));
        let selection = ModelSelection::new("genai", "cheap");
        let err = map
            .stream(&request(Some(selection)), CancellationToken::new())
            .await
            .err()
            .expect("no silent fallback to the default model");
        assert_eq!(err.code(), ErrorCode::CapabilityMissing);
    }
}
