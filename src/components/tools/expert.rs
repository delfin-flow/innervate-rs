//! Reasoning-only experts (D10/R31): one `ModelRequest`, an empty `ToolCatalog`, a capped answer.
//!
//! An expert tool is a narrow capability, not a second run loop. `execute` issues **exactly one**
//! provider request — system prompt + the caller's task (and optional material) — with no tools
//! published at all. Depth is one by construction: there is no expert capability inside the
//! request, so there is nothing to recurse into. No filesystem, process, git or network authority
//! exists here; the parent supplies every piece of material in the arguments (D10).
//!
//! Statelessness is equally structural: nothing is kept between calls, so each `execute` re-briefs
//! the expert from its arguments alone and no hidden conversation can grow across a run.
//!
//! The answer is canonical and capped: text deltas are accumulated up to
//! `ExpertProfile::max_output_bytes` (cut on a UTF-8 boundary, flagged `truncated`), and the
//! provider's usage is returned under the reserved `$meta` envelope the run loop lifts out of the
//! model-visible output (D16). `material` larger than `max_material_bytes` is **refused**, never
//! truncated — a silently shortened brief changes the meaning of the call (R14's
//! refuse-or-canonical-form rule).

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use serde_json::{json, Map, Value};
use tokio_util::sync::CancellationToken;

use crate::contracts::provider::{Provider, ProviderEvent};
use crate::contracts::tool::Tool;
use crate::contracts::tool::ToolCatalog;
use crate::domain::budget::Budget;
use crate::domain::effect::{Effect, EffectClass};
use crate::domain::error::{Error, ErrorCode};
use crate::domain::event::StopReason;
use crate::domain::expert::ExpertProfile;
use crate::domain::message::Message;
use crate::domain::policy::ResourceLimits;
use crate::domain::request::ModelRequest;
use crate::domain::tool::{ToolArguments, ToolId};
use crate::domain::usage::Usage;

/// Build one expert tool per configured profile, all sharing one provider (the boot-wired
/// map that routes each request by its typed selection).
///
/// The provider is taken as the contract, never as a sibling component's concrete type (R7).
pub fn expert_tools(profiles: &[ExpertProfile], provider: Arc<dyn Provider>) -> Vec<Arc<dyn Tool>> {
    profiles
        .iter()
        .map(|profile| {
            Arc::new(ExpertTool::new(
                Arc::new(profile.clone()),
                Arc::clone(&provider),
            )) as Arc<dyn Tool>
        })
        .collect()
}

fn invalid_input(reason: &str, field: Option<&str>) -> Error {
    Error::with_detail(
        ErrorCode::ToolInvalidInput,
        json!({ "reason": reason, "field": field }),
    )
}

fn failed(reason: &str, expert: &str, extra: Value) -> Error {
    let mut detail = Map::new();
    detail.insert("reason".to_string(), json!(reason));
    detail.insert("expert".to_string(), json!(expert));
    if let Value::Object(extra) = extra {
        for (key, value) in extra {
            detail.insert(key, value);
        }
    }
    Error::with_detail(ErrorCode::ToolFailed, Value::Object(detail))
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

/// Append `text` to `answer` without exceeding `cap` bytes; returns whether it was cut.
///
/// The cut is on a UTF-8 character boundary, so the answer is always valid text (the cap is a
/// byte cap because that is what costs tokens, but a half-written code point is not an answer).
fn append_capped(answer: &mut String, text: &str, cap: usize) -> bool {
    if answer.len() >= cap {
        return !text.is_empty();
    }
    let remaining = cap - answer.len();
    if text.len() <= remaining {
        answer.push_str(text);
        return false;
    }
    let mut end = remaining;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    answer.push_str(&text[..end]);
    true
}

/// `expert.<name>`: one reasoning-only provider query over the host-owned profile.
pub struct ExpertTool {
    profile: Arc<ExpertProfile>,
    provider: Arc<dyn Provider>,
    id: ToolId,
    name: String,
    description: String,
}

impl ExpertTool {
    pub fn new(profile: Arc<ExpertProfile>, provider: Arc<dyn Provider>) -> Self {
        let name = profile.tool_name();
        Self {
            id: ToolId::new(name.clone()),
            name,
            description: profile.description(),
            profile,
            provider,
        }
    }
}

impl Tool for ExpertTool {
    fn id(&self) -> &ToolId {
        &self.id
    }

    fn name(&self) -> &str {
        &self.name
    }

    /// The host-authored charter plus its mandatory "Not for:" clause (R31/D10).
    fn description(&self) -> &str {
        &self.description
    }

    /// A reading expert: no write authority, but the peer is a model provider outside our
    /// control and a model call is neither free nor retry-safe (R11/D10).
    fn effect(&self) -> Effect {
        Effect {
            class: EffectClass::ReadOnly,
            external_network: true,
            credential_bearing: true,
            idempotent: false,
        }
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "task": {
                    "type": "string",
                    "description": "the reasoning task, with every fact the expert needs in the prompt",
                },
                "material": {
                    "type": "string",
                    "description": "optional text the expert should reason over (the parent supplies it; the expert cannot fetch anything)",
                },
            },
            "required": ["task"],
            "additionalProperties": false,
        })
    }

    /// No resource domain: an expert reads nothing on this host, so there is no path to
    /// canonicalise before execution (R12/R14).
    fn resource_field(&self) -> Option<&'static str> {
        None
    }

    fn execute<'a>(
        &'a self,
        args: &'a ToolArguments,
        _limits: &'a ResourceLimits,
        cancel: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<Value, Error>> + Send + 'a>> {
        Box::pin(async move {
            let object = strict_object(args, &["task"], &["material"])?;
            let task = string_field(object, "task")?;
            if task.trim().is_empty() {
                return Err(invalid_input("field_must_not_be_empty", Some("task")));
            }
            let material =
                match object.get("material") {
                    None | Some(Value::Null) => None,
                    Some(value) => Some(value.as_str().ok_or_else(|| {
                        invalid_input("field_must_be_a_string", Some("material"))
                    })?),
                };
            if let Some(material) = material {
                if material.len() > self.profile.max_material_bytes {
                    // Refused, never truncated: a shortened brief means a different question.
                    return Err(Error::with_detail(
                        ErrorCode::ToolInvalidInput,
                        json!({
                            "reason": "material_too_large",
                            "field": "material",
                            "bytes": material.len(),
                            "max_material_bytes": self.profile.max_material_bytes,
                        }),
                    ));
                }
            }
            let mut user = task;
            if let Some(material) = material {
                user.push_str("\n\n");
                user.push_str(material);
            }

            // The whole capability, in one request: empty catalogue, typed selection, no
            // continuation state. This is what makes depth one structural (D10/R31).
            let request = ModelRequest {
                messages: vec![
                    Message::system(self.profile.system_prompt.clone()),
                    Message::user(user),
                ],
                tools: ToolCatalog::new(),
                budget: Budget::default(),
                provider_details: Value::Null,
                selection: Some(self.profile.selection.clone()),
            };

            let expert = self.profile.name.clone();
            let call = async {
                let mut stream = match self.provider.stream(&request, cancel.clone()).await {
                    Ok(stream) => stream,
                    Err(error) if error.code() == ErrorCode::Cancelled => return Err(error),
                    Err(error) => {
                        return Err(failed(
                            "expert_provider_error",
                            &expert,
                            json!({
                                "provider_code": error.code_str(),
                                "detail": error.detail().cloned(),
                            }),
                        ))
                    }
                };

                let mut answer = String::new();
                let mut truncated = false;
                let mut usage = Usage::default();
                let mut stop_reason: Option<StopReason> = None;

                loop {
                    let next = tokio::select! {
                        // The parent's token reaches the provider *and* this await, so a run
                        // cancelled mid-answer stops waiting even if the adapter is slow.
                        _ = cancel.cancelled() => {
                            return Err(Error::new(ErrorCode::Cancelled));
                        }
                        event = stream.next() => event,
                    };
                    let Some(event) = next else { break };
                    match event {
                        ProviderEvent::TextDelta { text } => {
                            if !truncated
                                && append_capped(&mut answer, &text, self.profile.max_output_bytes)
                            {
                                truncated = true;
                            }
                        }
                        ProviderEvent::UsageUpdated { usage: reported } => {
                            usage.accumulate(&reported);
                        }
                        // No tools are published, so these cannot occur. Treating them as a
                        // failure keeps the no-recursion guarantee honest if an adapter invents
                        // one anyway.
                        ProviderEvent::ToolCallStarted { .. }
                        | ProviderEvent::ToolCallReady { .. } => {
                            return Err(failed("expert_issued_a_tool_call", &expert, json!({})));
                        }
                        ProviderEvent::RunEnded {
                            stop_reason: reason,
                            ..
                        } => {
                            stop_reason = Some(reason);
                            break;
                        }
                    }
                }

                match stop_reason {
                    Some(StopReason::Completed) => {}
                    Some(StopReason::Cancelled) => return Err(Error::new(ErrorCode::Cancelled)),
                    Some(other) => {
                        return Err(failed(
                            "expert_stop_reason",
                            &expert,
                            json!({ "stop_reason": other }),
                        ))
                    }
                    None => return Err(failed("expert_stream_ended", &expert, json!({}))),
                }

                Ok(json!({
                    "answer": answer,
                    "model": self.profile.selection.model,
                    "truncated": truncated,
                    // The reserved envelope (D16): lifted into `ToolResult.meta` and rolled into
                    // the run's usage totals, never shown to the model.
                    "$meta": {
                        "usage": usage,
                        "provider": self.profile.selection.provider,
                        "model": self.profile.selection.model,
                    },
                }))
            };

            let deadline = Duration::from_millis(self.profile.timeout_ms);
            match tokio::time::timeout(deadline, call).await {
                Ok(result) => result,
                Err(_elapsed) => Err(failed(
                    "expert_timeout",
                    &self.profile.name,
                    json!({ "timeout_ms": self.profile.timeout_ms }),
                )),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use futures_util::stream;

    use super::*;
    use crate::contracts::provider::{ProviderIdentity, ProviderStream};
    use crate::domain::request::ModelSelection;

    /// A provider that records every request it is handed and replays a scripted stream.
    struct CapturingProvider {
        requests: Mutex<Vec<ModelRequest>>,
        script: Mutex<VecDeque<Vec<ProviderEvent>>>,
        hang: bool,
    }

    impl CapturingProvider {
        fn new(turns: Vec<Vec<ProviderEvent>>) -> Arc<Self> {
            Arc::new(Self {
                requests: Mutex::new(Vec::new()),
                script: Mutex::new(turns.into()),
                hang: false,
            })
        }

        fn hanging() -> Arc<Self> {
            Arc::new(Self {
                requests: Mutex::new(Vec::new()),
                script: Mutex::new(VecDeque::new()),
                hang: true,
            })
        }

        fn requests(&self) -> Vec<ModelRequest> {
            self.requests.lock().unwrap().clone()
        }
    }

    impl Provider for CapturingProvider {
        fn stream<'a>(
            &'a self,
            request: &'a ModelRequest,
            _cancel: CancellationToken,
        ) -> Pin<Box<dyn Future<Output = Result<ProviderStream, Error>> + Send + 'a>> {
            Box::pin(async move {
                self.requests.lock().unwrap().push(request.clone());
                if self.hang {
                    return Ok(Box::pin(stream::pending()) as ProviderStream);
                }
                let turn = self.script.lock().unwrap().pop_front().unwrap_or_default();
                Ok(Box::pin(stream::iter(turn)) as ProviderStream)
            })
        }

        fn provider_identity(&self) -> ProviderIdentity {
            ProviderIdentity {
                provider: "genai".to_string(),
                model: "cheap-model".to_string(),
            }
        }
    }

    fn profile() -> Arc<ExpertProfile> {
        Arc::new(ExpertProfile {
            name: "review".to_string(),
            charter: "Review a patch for correctness".to_string(),
            not_for: "fetching files; use fs.read".to_string(),
            system_prompt: "You review code.".to_string(),
            selection: ModelSelection::new("genai", "cheap-model"),
            max_material_bytes: 8,
            max_output_bytes: 8,
            timeout_ms: 5_000,
        })
    }

    fn text(value: &str) -> ProviderEvent {
        ProviderEvent::TextDelta {
            text: value.to_string(),
        }
    }

    fn ended(reason: StopReason) -> ProviderEvent {
        ProviderEvent::RunEnded {
            stop_reason: reason,
            provider_details: Value::Null,
        }
    }

    fn args(value: Value) -> ToolArguments {
        ToolArguments::from_json(value)
    }

    fn limits() -> ResourceLimits {
        ResourceLimits::default()
    }

    async fn run(tool: &ExpertTool, value: Value) -> Result<Value, Error> {
        tool.execute(&args(value), &limits(), CancellationToken::new())
            .await
    }

    #[tokio::test]
    async fn one_call_is_one_tool_free_request_on_the_profile_selection() {
        let provider =
            CapturingProvider::new(vec![vec![text("looks good"), ended(StopReason::Completed)]]);
        let tool = ExpertTool::new(profile(), provider.clone());

        let output = run(&tool, json!({ "task": "review this patch" }))
            .await
            .expect("the expert answers");

        assert_eq!(output["answer"], "looks go");
        assert!(
            output["truncated"].as_bool().unwrap(),
            "8-byte cap cuts the answer"
        );
        assert_eq!(output["model"], "cheap-model");

        let requests = provider.requests();
        assert_eq!(requests.len(), 1, "exactly one provider request per call");
        let request = &requests[0];
        assert!(
            request.tools.is_empty(),
            "an expert request publishes zero tools — recursion is impossible by construction"
        );
        assert_eq!(
            request.selection,
            Some(ModelSelection::new("genai", "cheap-model")),
            "the request carries the profile's typed model selection"
        );
        assert_eq!(request.messages.len(), 2);
        assert_eq!(
            request.messages[0].role,
            crate::domain::message::Role::System
        );
        assert_eq!(request.messages[1].role, crate::domain::message::Role::User);
    }

    #[tokio::test]
    async fn two_consecutive_calls_are_independent_requests() {
        let provider = CapturingProvider::new(vec![
            vec![text("a"), ended(StopReason::Completed)],
            vec![text("b"), ended(StopReason::Completed)],
        ]);
        let tool = ExpertTool::new(profile(), provider.clone());

        let first = run(&tool, json!({ "task": "first", "material": "one" }))
            .await
            .expect("first answer");
        let second = run(&tool, json!({ "task": "second" }))
            .await
            .expect("second answer");

        assert_eq!(first["answer"], "a");
        assert_eq!(second["answer"], "b");
        let requests = provider.requests();
        assert_eq!(requests.len(), 2, "each call is its own request");
        for request in &requests {
            assert!(request.tools.is_empty());
            assert_eq!(
                request.messages.len(),
                2,
                "no continuation is carried: every call is re-briefed from scratch"
            );
        }
        assert!(
            !requests[1].messages[1]
                .content
                .eq(&requests[0].messages[1].content),
            "the second request cannot inherit the first call's context"
        );
    }

    #[tokio::test]
    async fn material_over_the_cap_is_refused_not_truncated() {
        let provider = CapturingProvider::new(vec![vec![ended(StopReason::Completed)]]);
        let tool = ExpertTool::new(profile(), provider.clone());

        let error = run(&tool, json!({ "task": "review", "material": "123456789" }))
            .await
            .expect_err("oversized material is a refusal");
        assert_eq!(error.code(), ErrorCode::ToolInvalidInput);
        assert_eq!(error.detail().unwrap()["reason"], "material_too_large");
        assert!(
            provider.requests().is_empty(),
            "nothing is sent when the brief does not fit"
        );
    }

    #[tokio::test]
    async fn an_answer_over_the_cap_is_flagged_truncated() {
        let provider =
            CapturingProvider::new(vec![vec![text("0123456789"), ended(StopReason::Completed)]]);
        let tool = ExpertTool::new(profile(), provider.clone());
        let output = run(&tool, json!({ "task": "review" })).await.unwrap();
        assert_eq!(output["answer"], "01234567");
        assert_eq!(output["truncated"], true);
    }

    #[tokio::test]
    async fn a_cancelled_stop_reason_is_a_cancellation_not_a_tool_failure() {
        let provider =
            CapturingProvider::new(vec![vec![text("partial"), ended(StopReason::Cancelled)]]);
        let tool = ExpertTool::new(profile(), provider.clone());
        let error = run(&tool, json!({ "task": "review" }))
            .await
            .expect_err("cancelled");
        assert_eq!(error.code(), ErrorCode::Cancelled);
    }

    #[tokio::test]
    async fn a_cancelled_token_stops_the_wait() {
        let provider = CapturingProvider::hanging();
        let tool = ExpertTool::new(profile(), provider);
        let cancel = CancellationToken::new();
        cancel.cancel();
        let error = tool
            .execute(&args(json!({ "task": "review" })), &limits(), cancel)
            .await
            .expect_err("cancelled");
        assert_eq!(error.code(), ErrorCode::Cancelled);
    }

    #[tokio::test]
    async fn a_never_ending_answer_hits_the_profile_timeout() {
        let provider = CapturingProvider::hanging();
        let mut tight = (*profile()).clone();
        tight.timeout_ms = 10;
        let tool = ExpertTool::new(Arc::new(tight), provider);
        let error = run(&tool, json!({ "task": "review" }))
            .await
            .expect_err("timeout");
        assert_eq!(error.code(), ErrorCode::ToolFailed);
        assert_eq!(error.detail().unwrap()["reason"], "expert_timeout");
    }

    #[tokio::test]
    async fn an_incomplete_stop_reason_fails_closed() {
        let provider = CapturingProvider::new(vec![vec![ended(StopReason::MaxTokens)]]);
        let tool = ExpertTool::new(profile(), provider);
        let error = run(&tool, json!({ "task": "review" }))
            .await
            .expect_err("not a completed answer");
        assert_eq!(error.code(), ErrorCode::ToolFailed);
        assert_eq!(error.detail().unwrap()["reason"], "expert_stop_reason");
    }

    #[tokio::test]
    async fn strict_arguments_refuse_missing_and_unknown_fields() {
        let provider = CapturingProvider::new(vec![]);
        let tool = ExpertTool::new(profile(), provider.clone());

        let missing = run(&tool, json!({ "material": "x" }))
            .await
            .expect_err("task is required");
        assert_eq!(missing.code(), ErrorCode::ToolInvalidInput);

        let unknown = run(&tool, json!({ "task": "t", "ticket": "x" }))
            .await
            .expect_err("unknown fields are refused");
        assert_eq!(unknown.code(), ErrorCode::ToolInvalidInput);
        assert!(provider.requests().is_empty());
    }

    #[test]
    fn the_effect_is_an_honest_reading_expert() {
        let tool = ExpertTool::new(profile(), CapturingProvider::new(vec![]));
        let effect = tool.effect();
        assert_eq!(effect.class, EffectClass::ReadOnly);
        assert!(effect.external_network);
        assert!(effect.credential_bearing);
        assert!(!effect.idempotent, "a model call is not retry-safe");
        assert_eq!(tool.resource_field(), None);
    }

    #[test]
    fn the_published_description_carries_the_charter_and_the_not_for_clause() {
        let tool = ExpertTool::new(profile(), CapturingProvider::new(vec![]));
        assert_eq!(tool.name(), "expert.review");
        assert!(tool
            .description()
            .contains("Review a patch for correctness"));
        assert!(tool
            .description()
            .contains("Not for: fetching files; use fs.read"));
    }

    #[test]
    fn append_capped_cuts_on_a_character_boundary() {
        let mut answer = String::new();
        assert!(!append_capped(&mut answer, "abc", 8));
        assert!(append_capped(&mut answer, "de\u{1f600}", 8));
        assert_eq!(
            answer, "abcde",
            "the 4-byte emoji does not fit and is dropped whole"
        );
        assert!(answer.is_char_boundary(answer.len()));
    }
}
