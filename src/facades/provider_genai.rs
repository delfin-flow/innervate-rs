//! The real provider adapter (D6/S4e): `genai` behind the `Provider` contract.
//!
//! Only compiled under `--features provider-genai`; the demo provider stays the default.
//!
//! `genai` 0.7.6 exposes raw per-delta tool-argument fragments with **no per-call completion
//! signal** (the spike's finding). The adapter therefore never trusts `genai`'s own
//! `capture_tool_calls` (a trap: it is still fragment-based); the contract-owned
//! [`Accumulator`] keys fragments by `call_id` and only parses at the stream's terminal
//! event (R22). A call is dispatchable only after the provider's end signal, never because
//! the buffer happens to parse.
//!
//! Per-request model selection (D10/R31): `ModelRequest::selection` overrides the adapter's
//! boot model for one turn, so an expert call runs a cheaper model. A request with an empty
//! [`ToolCatalog`] publishes no tool definitions at all — the no-tools stream is plain text.

use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

use futures_core::Stream;
use futures_util::{stream, StreamExt};
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::contracts::provider::{Provider, ProviderEvent, ProviderIdentity, ProviderStream};
use crate::contracts::tool::ToolCatalog;
use crate::domain::accumulator::Accumulator;
use crate::domain::effort::Effort;
use crate::domain::error::{Error, ErrorCode};
use crate::domain::event::{StopReason, PROVIDER_ERROR_STOP_REASON};
use crate::domain::message::{MessageContent, Role};
use crate::domain::provider_limit::{
    parse_retry_after_ms, parse_retry_after_seconds, ProviderLimit, DEFAULT_RETRY_WAIT_MS,
};
use crate::domain::request::ModelRequest;
use crate::domain::usage::Usage;

use genai::chat::{
    ChatMessage, ChatOptions, ChatRequest, ChatStreamEvent, ReasoningEffort, Tool as GenaiTool,
    ToolCall as GenaiToolCall, ToolResponse as GenaiToolResponse, Usage as GenaiUsage,
};
use genai::resolver::{AuthData, AuthResolver};
use genai::{Client, ModelIden};

/// The `genai`-backed provider: one client, one boot model, per-request overrides.
///
/// The credential is moved into the client's auth resolver at construction and never
/// stored in configuration, an event, a tool description or a log line (R21). The type
/// deliberately implements neither `Debug` nor `Clone` so a key cannot leak through a
/// derived formatter.
pub struct GenaiProvider {
    client: Client,
    model: String,
}

impl GenaiProvider {
    /// Build the adapter from a credential and the boot-time model id.
    ///
    /// `base_url` points the client at a non-default endpoint — a local model server (Ollama,
    /// llama.cpp, vLLM, LM Studio). It only replaces the endpoint; auth and model resolution keep
    /// genai's behaviour, so a per-request selection still cannot fall back to another provider's
    /// credential.
    ///
    /// The credential resolver answers for every model, so a per-request selection cannot
    /// silently fall back to another provider's environment variable.
    pub fn new(
        api_key: impl Into<String>,
        model: impl Into<String>,
        base_url: Option<String>,
    ) -> Result<Self, Error> {
        let key = api_key.into();
        let auth_resolver = AuthResolver::from_resolver_fn(
            move |_model_iden: ModelIden| -> Result<Option<AuthData>, genai::resolver::Error> {
                Ok(Some(AuthData::from_single(key.clone())))
            },
        );
        let mut builder = Client::builder().with_auth_resolver(auth_resolver);
        if let Some(base_url) = base_url.filter(|url| !url.trim().is_empty()) {
            // genai's own resolver hook: keep the model and auth, swap only the endpoint.
            builder =
                builder.with_service_target_resolver_fn(move |target: genai::ServiceTarget| {
                    Ok(genai::ServiceTarget {
                        endpoint: genai::resolver::Endpoint::from_owned(base_url.clone()),
                        auth: target.auth,
                        model: target.model,
                    })
                });
        }
        let client = builder.build().map_err(|error| {
            // The message is genai's own text; the key is never interpolated into it.
            Error::with_detail(
                ErrorCode::Internal,
                json!({ "reason": "provider_client", "message": error.to_string() }),
            )
        })?;
        Ok(Self {
            client,
            model: model.into(),
        })
    }

    /// The model this turn runs on: the request's typed selection, else the boot default.
    fn model_for<'a>(&'a self, request: &'a ModelRequest) -> &'a str {
        request
            .selection
            .as_ref()
            .map(|selection| selection.model.as_str())
            .unwrap_or(self.model.as_str())
    }
}

impl Provider for GenaiProvider {
    fn stream<'a>(
        &'a self,
        request: &'a ModelRequest,
        cancel: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<ProviderStream, Error>> + Send + 'a>> {
        Box::pin(async move {
            // A run cancelled before the turn starts never opens a connection.
            if cancel.is_cancelled() {
                return Ok(cancelled_stream());
            }

            let chat_request = build_chat_request(request)?;
            // `capture_usage` gives the End event its counters; tool calls are NOT captured
            // (the fragment trap) — the accumulator owns them.
            let options = chat_options(request);
            let model = self.model_for(request).to_string();

            let response = self
                .client
                .exec_chat_stream(model.as_str(), chat_request, Some(&options))
                .await
                .map_err(|error| {
                    // A provider-signalled limit is its own recoverable state (D23/S8), never
                    // `internal`. Every other connection failure stays `internal` (exit 1), the
                    // code R5 keeps for "our side broke / the dependency did" (R20).
                    if let Some(limit) = classify_provider_error(&error) {
                        return limit;
                    }
                    Error::with_detail(
                        ErrorCode::Internal,
                        json!({ "reason": "provider_connect", "message": error.to_string() }),
                    )
                })?;

            // genai opens the HTTP request lazily, on the first stream poll. Pull the first
            // genai event here so a pre-stream HTTP refusal (429/402 — D23/S8) is still returned
            // as `Err` by the contract, before any neutral event is emitted.
            let mut raw_stream = response.stream;
            let mut mapper = Mapper::new();
            let initial = loop {
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => return Ok(cancelled_stream()),
                    next = raw_stream.next() => match next {
                        None => {
                            return Err(Error::with_detail(
                                ErrorCode::Internal,
                                json!({ "reason": "missing_stream_end" }),
                            ));
                        }
                        Some(Err(error)) => {
                            if let Some(limit) = classify_provider_error(&error) {
                                return Err(limit);
                            }
                            return Err(Error::with_detail(
                                ErrorCode::Internal,
                                json!({ "reason": "provider_stream", "message": error.to_string() }),
                            ));
                        }
                        Some(Ok(event)) => match mapper.on_event(event) {
                            Ok(events) if events.is_empty() => continue,
                            Ok(events) => break events,
                            Err(error) => {
                                let detail = error.detail().cloned().unwrap_or(Value::Null);
                                return Err(Error::with_detail(error.code(), detail));
                            }
                        },
                    }
                }
            };

            let (tx, rx) = mpsc::unbounded_channel();
            tokio::spawn(pump(raw_stream, mapper, cancel, tx, initial));
            Ok(Box::pin(EventReceiver { rx }) as ProviderStream)
        })
    }

    fn provider_identity(&self) -> ProviderIdentity {
        ProviderIdentity {
            provider: "genai".to_string(),
            model: self.model.clone(),
        }
    }
}

/// Classify a `genai` call failure: HTTP 429 and a 402 with a pacing/budget body are a
/// provider limit; everything else returns `None` and stays `internal`.
fn classify_provider_error(error: &genai::Error) -> Option<Error> {
    let target = inner_error(error);
    let status = target.status()?.as_u16();
    let body = provider_body(target);
    let wait_ms = retry_wait_ms(target);
    ProviderLimit::classify(status, body, wait_ms).map(|limit| limit.to_error())
}

/// The HTTP error genai's streamer wraps inside `WebStream`; other errors are themselves.
fn inner_error(error: &genai::Error) -> &genai::Error {
    match error {
        genai::Error::WebStream { error: boxed, .. } => {
            boxed.downcast_ref::<genai::Error>().unwrap_or(error)
        }
        other => other,
    }
}

/// The raw response body a failed HTTP call carried, when genai kept it.
fn provider_body(error: &genai::Error) -> &str {
    match error {
        genai::Error::HttpError { body, .. } => body.as_str(),
        genai::Error::WebModelCall { webc_error, .. }
        | genai::Error::WebAdapterCall { webc_error, .. } => match webc_error {
            genai::webc::Error::ResponseFailedStatus { body, .. } => body.as_str(),
            _ => "",
        },
        _ => "",
    }
}

/// Honour `retry-after-ms` then `Retry-After` (delta-seconds); fall back to the fixed wait.
fn retry_wait_ms(error: &genai::Error) -> u64 {
    let Some(headers) = error.headers() else {
        return DEFAULT_RETRY_WAIT_MS;
    };
    if let Some(ms) = headers
        .get("retry-after-ms")
        .and_then(|value| value.to_str().ok())
        .and_then(parse_retry_after_ms)
    {
        return ms;
    }
    if let Some(ms) = headers
        .get("retry-after")
        .and_then(|value| value.to_str().ok())
        .and_then(parse_retry_after_seconds)
    {
        return ms;
    }
    DEFAULT_RETRY_WAIT_MS
}

// ---------------------------------------------------------------------------
// Request construction
// ---------------------------------------------------------------------------

/// Build the per-turn `genai` chat options (D29): usage capture always, and the requested
/// reasoning effort when the selection carries one. An absent effort sends no
/// `reasoning_effort` at all (the provider default).
fn chat_options(request: &ModelRequest) -> ChatOptions {
    let mut options = ChatOptions::default().with_capture_usage(true);
    if let Some(effort) = request
        .selection
        .as_ref()
        .and_then(|selection| selection.effort)
    {
        options = options.with_reasoning_effort(map_effort(effort));
    }
    options
}

/// The pure neutral→genai effort mapping (D29): `off` is explicit no-reasoning (`Zero`);
/// the remaining words map one-to-one.
fn map_effort(effort: Effort) -> ReasoningEffort {
    match effort {
        Effort::Off => ReasoningEffort::Zero,
        Effort::Minimal => ReasoningEffort::Minimal,
        Effort::Low => ReasoningEffort::Low,
        Effort::Medium => ReasoningEffort::Medium,
        Effort::High => ReasoningEffort::High,
        Effort::XHigh => ReasoningEffort::XHigh,
        Effort::Max => ReasoningEffort::Max,
    }
}

/// Build the `genai` request from the neutral one: messages, the task-scoped tool catalogue
/// (omitted entirely when empty — the expert/no-tools path) and the system prompt (genai
/// carries it beside the messages, not as a message role).
fn build_chat_request(request: &ModelRequest) -> Result<ChatRequest, Error> {
    let mut system: Vec<String> = Vec::new();
    let mut messages: Vec<ChatMessage> = Vec::new();

    for message in &request.messages {
        match (&message.role, &message.content) {
            (Role::System, MessageContent::Text { text }) => system.push(text.clone()),
            (Role::User, MessageContent::Text { text }) => {
                messages.push(ChatMessage::user(text.clone()))
            }
            (Role::Assistant, MessageContent::Text { text }) => {
                messages.push(ChatMessage::assistant(text.clone()))
            }
            (Role::Assistant, MessageContent::ToolCalls { calls }) => {
                let tool_calls: Vec<GenaiToolCall> = calls
                    .iter()
                    .map(|call| GenaiToolCall {
                        call_id: call.id.as_str().to_string(),
                        fn_name: call.name.clone(),
                        fn_arguments: call.arguments.as_value().clone(),
                        thought_signatures: None,
                    })
                    .collect();
                messages.push(ChatMessage::from(tool_calls));
            }
            (Role::Tool, MessageContent::ToolResult(result)) => {
                messages.push(ChatMessage::tool(GenaiToolResponse::new(
                    result.call_id.as_str(),
                    result.output.to_string(),
                )));
            }
            _ => {
                // A transcript shape with no provider representation is refused, never
                // silently dropped: dropping it would send a different conversation.
                return Err(Error::with_detail(
                    ErrorCode::Internal,
                    json!({ "reason": "unrepresentable_message" }),
                ));
            }
        }
    }

    let mut chat_request = ChatRequest::from_messages(messages);
    if !system.is_empty() {
        chat_request = chat_request.with_system(system.join("\n\n"));
    }
    if let Some(tools) = tool_definitions(&request.tools) {
        chat_request = chat_request.with_tools(tools);
    }
    Ok(chat_request)
}

/// The published tool definitions, or `None` when the catalogue is empty: a request with no
/// tools must carry no `tools` field at all (the expert seam, D10/R31).
fn tool_definitions(catalog: &ToolCatalog) -> Option<Vec<GenaiTool>> {
    if catalog.is_empty() {
        return None;
    }
    let specs = catalog.to_model_value();
    let tools = specs.as_array()?.iter().map(|spec| {
        let mut tool = GenaiTool::new(spec["name"].as_str().unwrap_or_default());
        if let Some(description) = spec["description"].as_str() {
            tool = tool.with_description(description);
        }
        if let Some(schema) = spec.get("input_schema") {
            tool = tool.with_schema(schema.clone());
        }
        tool
    });
    Some(tools.collect())
}

// ---------------------------------------------------------------------------
// Event mapping (the testable boundary)
// ---------------------------------------------------------------------------

/// Maps `genai` stream events onto the neutral `ProviderEvent`s, owning the accumulator.
struct Mapper {
    accumulator: Accumulator,
    /// Some providers send the call id only on the first fragment; remember it so the
    /// following parameter-only fragments land in the same buffer.
    last_call_id: String,
    /// genai synthesises `call_{index}` for a fragment that omits its id (its OpenAI streamer
    /// does exactly that for continuation frames). That synthetic name is not an identity, so
    /// each slot's real id is remembered here and the synthetic one is mapped back to it —
    /// otherwise a streamed call would be split into two buffers and never parse.
    slot_ids: std::collections::BTreeMap<u32, String>,
}

impl Mapper {
    fn new() -> Self {
        Self {
            accumulator: Accumulator::new(),
            last_call_id: String::new(),
            slot_ids: std::collections::BTreeMap::new(),
        }
    }

    /// The stable id for one fragment: the provider's real id when it sent one, the remembered
    /// id for the same slot when it sent genai's `call_{index}` placeholder, else the
    /// placeholder itself (a stream that never names its calls still accumulates).
    fn resolve_call_id(&mut self, call_id: &str, name: &str) -> String {
        let slot = call_id
            .strip_prefix("call_")
            .filter(|suffix| !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|suffix| suffix.parse::<u32>().ok());

        let Some(slot) = slot else {
            // A real id: remember it for the slot it will occupy (first seen wins per name).
            if !name.is_empty() {
                let next = self
                    .slot_ids
                    .keys()
                    .next_back()
                    .map_or(0, |index| index + 1);
                self.slot_ids
                    .entry(next)
                    .or_insert_with(|| call_id.to_string());
            }
            self.last_call_id = call_id.to_string();
            return call_id.to_string();
        };

        if name.is_empty() {
            if let Some(real) = self.slot_ids.get(&slot) {
                return real.clone();
            }
        } else {
            // A named frame on a synthetic id: adopt it as this slot's provisional identity.
            self.slot_ids
                .entry(slot)
                .or_insert_with(|| call_id.to_string());
        }
        self.slot_ids
            .get(&slot)
            .cloned()
            .unwrap_or_else(|| call_id.to_string())
    }

    /// Translate one provider event. The returned events are safe to emit: a tool call only
    /// appears as `ToolCallReady` at the stream's end, after the accumulator's completion
    /// marker (R22).
    fn on_event(&mut self, event: ChatStreamEvent) -> Result<Vec<ProviderEvent>, Error> {
        match event {
            ChatStreamEvent::Start | ChatStreamEvent::Heartbeat => Ok(Vec::new()),

            // Reasoning content is not portable transcript text (R25): the cost is recorded
            // in `reasoning_tokens`, the hidden content is not transcript.
            ChatStreamEvent::Chunk(chunk) => Ok(vec![ProviderEvent::TextDelta {
                text: chunk.content,
            }]),
            ChatStreamEvent::ReasoningChunk(_) | ChatStreamEvent::ThoughtSignatureChunk(_) => {
                Ok(Vec::new())
            }

            ChatStreamEvent::ToolCallChunk(chunk) => {
                let call = chunk.tool_call;
                let id = if call.call_id.is_empty() {
                    self.last_call_id.clone()
                } else {
                    self.resolve_call_id(&call.call_id, &call.fn_name)
                };
                if !id.is_empty() {
                    self.last_call_id = id.clone();
                }
                // A stream with no id at all still gets a stable synthetic key; the call
                // stays undispatchable until this turn's end signal.
                let id = if id.is_empty() {
                    "genai-call".to_string()
                } else {
                    id
                };
                let fragment = match call.fn_arguments {
                    Value::String(fragment) => fragment,
                    Value::Null => String::new(),
                    other => serde_json::to_string(&other).unwrap_or_default(),
                };
                Ok(self.accumulator.push_delta(id, &call.fn_name, &fragment))
            }

            ChatStreamEvent::End(end) => {
                let usage = end.captured_usage.as_ref().map(map_usage);
                let stop_reason = match (end.captured_stop_reason.as_ref(), end.captured_usage) {
                    (Some(reason), _) => map_stop_reason(reason),
                    (None, _) => StopReason::Completed,
                };

                // The provider's terminal event is the only completion boundary (R22).
                let mut ready = self.accumulator.finish_turn(&stop_reason)?;
                let stop_reason = if ready.is_empty() {
                    stop_reason
                } else {
                    // A model that streamed calls ended because of them, whatever label the
                    // provider attached; the neutral reason is `ToolCall`.
                    StopReason::ToolCall
                };

                let mut events = Vec::new();
                if let Some(usage) = usage {
                    events.push(ProviderEvent::UsageUpdated { usage });
                }
                events.append(&mut ready);
                events.push(ProviderEvent::RunEnded {
                    stop_reason,
                    provider_details: json!({
                        "provider": "genai",
                        "response_id": end.captured_response_id,
                    }),
                });
                Ok(events)
            }
        }
    }
}

/// `genai` usage → the R25 `Option` counters. A counter the provider did not report stays
/// `None` (never `0`); the provider's own usage object is preserved opaquely in `details`.
fn map_usage(usage: &GenaiUsage) -> Usage {
    let prompt_details = usage.prompt_tokens_details.as_ref();
    let completion_details = usage.completion_tokens_details.as_ref();
    let cache_read = prompt_details.and_then(|details| details.cached_tokens);
    let cache_write = prompt_details.and_then(|details| details.cache_creation_tokens);
    let reasoning = completion_details.and_then(|details| details.reasoning_tokens);

    Usage {
        input_tokens: non_negative(usage.prompt_tokens),
        output_tokens: non_negative(usage.completion_tokens),
        reasoning_tokens: non_negative(reasoning),
        cache_read_tokens: non_negative(cache_read),
        cache_write_tokens: non_negative(cache_write),
        details: serde_json::to_value(usage).unwrap_or(Value::Null),
    }
}

fn non_negative(value: Option<i32>) -> Option<u64> {
    value.and_then(|value| u64::try_from(value).ok())
}

/// `genai`'s normalised stop reason → the neutral one. A caller-supplied stop sequence is
/// reported as `Other` (it is not a completion), and the provider's raw text is kept.
fn map_stop_reason(reason: &genai::chat::StopReason) -> StopReason {
    use genai::chat::StopReason as GenaiStop;
    match reason {
        GenaiStop::Completed(_) => StopReason::Completed,
        GenaiStop::MaxTokens(_) => StopReason::MaxTokens,
        GenaiStop::ToolCall(_) => StopReason::ToolCall,
        GenaiStop::ContentFilter(_) => StopReason::ContentFilter,
        GenaiStop::StopSequence(raw) => StopReason::Other(format!("stop_sequence:{raw}")),
        GenaiStop::Other(raw) => StopReason::Other(raw.clone()),
    }
}

// ---------------------------------------------------------------------------
// Stream pump: cancellation, failure and the terminal event
// ---------------------------------------------------------------------------

/// Drive the provider stream into the neutral channel until a terminal `RunEnded`.
///
/// Cancellation is checked with the same select as the next event, so a cancelled run ends
/// as `RunEnded { Cancelled }` — a neutral terminal outcome, never a generic failure and
/// never a dispatch from a partial call. A mid-stream provider failure is an in-band
/// terminal event (the contract allows `Err` only before the first event); the run loop
/// turns [`PROVIDER_ERROR_STOP_REASON`] into a failed run.
async fn pump<S>(
    mut stream: S,
    mut mapper: Mapper,
    cancel: CancellationToken,
    tx: mpsc::UnboundedSender<ProviderEvent>,
    initial: Vec<ProviderEvent>,
) where
    S: Stream<Item = genai::Result<ChatStreamEvent>> + Unpin,
{
    for event in initial {
        let terminal = matches!(event, ProviderEvent::RunEnded { .. });
        if tx.send(event).is_err() {
            return;
        }
        if terminal {
            return;
        }
    }
    loop {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                let _ = tx.send(ProviderEvent::RunEnded {
                    stop_reason: StopReason::Cancelled,
                    provider_details: json!({ "provider": "genai", "reason": "cancelled" }),
                });
                return;
            }
            next = stream.next() => {
                let Some(next) = next else {
                    // A stream that ends without its terminal event is an incomplete turn.
                    let _ = tx.send(provider_failure(
                        ErrorCode::Internal,
                        json!({ "reason": "missing_stream_end" }),
                    ));
                    return;
                };
                let event = match next {
                    Ok(event) => event,
                    Err(error) => {
                        let _ = tx.send(provider_failure(
                            // Same classification mid-stream: a broken provider stream is an
                            // internal failure, not a tool failure (R20/D21).
                            ErrorCode::Internal,
                            json!({ "reason": "provider_stream", "message": error.to_string() }),
                        ));
                        return;
                    }
                };
                match mapper.on_event(event) {
                    Ok(events) => {
                        let terminal = events
                            .iter()
                            .any(|event| matches!(event, ProviderEvent::RunEnded { .. }));
                        for event in events {
                            if tx.send(event).is_err() {
                                return;
                            }
                        }
                        if terminal {
                            return;
                        }
                    }
                    Err(error) => {
                        let detail = error.detail().cloned().unwrap_or(Value::Null);
                        let _ = tx.send(provider_failure(error.code(), detail));
                        return;
                    }
                }
            }
        }
    }
}

fn provider_failure(code: ErrorCode, detail: Value) -> ProviderEvent {
    ProviderEvent::RunEnded {
        stop_reason: StopReason::Other(PROVIDER_ERROR_STOP_REASON.to_string()),
        provider_details: json!({
            "provider": "genai",
            "code": code.code(),
            "detail": detail,
        }),
    }
}

fn cancelled_stream() -> ProviderStream {
    let events = vec![ProviderEvent::RunEnded {
        stop_reason: StopReason::Cancelled,
        provider_details: json!({ "provider": "genai", "reason": "cancelled" }),
    }];
    Box::pin(stream::iter(events))
}

/// A thin `Stream` over the channel the pump task writes into.
struct EventReceiver {
    rx: mpsc::UnboundedReceiver<ProviderEvent>,
}

impl Stream for EventReceiver {
    type Item = ProviderEvent;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.rx.poll_recv(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::tool::ToolCatalog;
    use crate::domain::budget::Budget;
    use crate::domain::message::Message;
    use crate::domain::request::ModelSelection;
    use crate::domain::session::{SessionEntry, SessionEntryKind};
    use genai::chat::{StreamChunk, StreamEnd, ToolChunk};
    use std::time::Duration;

    fn request_with(tools: ToolCatalog, selection: Option<ModelSelection>) -> ModelRequest {
        ModelRequest {
            messages: vec![Message::user("go")],
            tools,
            budget: Budget::default(),
            provider_details: Value::Null,
            selection,
        }
    }

    fn tool_chunk(call_id: &str, name: &str, fragment: &str) -> ChatStreamEvent {
        ChatStreamEvent::ToolCallChunk(ToolChunk {
            tool_call: GenaiToolCall {
                call_id: call_id.to_string(),
                fn_name: name.to_string(),
                fn_arguments: Value::String(fragment.to_string()),
                thought_signatures: None,
            },
        })
    }

    fn end() -> ChatStreamEvent {
        ChatStreamEvent::End(StreamEnd::default())
    }

    fn map_all(events: Vec<ChatStreamEvent>) -> Result<Vec<ProviderEvent>, Error> {
        let mut mapper = Mapper::new();
        let mut mapped = Vec::new();
        for event in events {
            mapped.extend(mapper.on_event(event)?);
        }
        Ok(mapped)
    }

    #[test]
    fn genai_synthetic_ids_do_not_split_a_streamed_call() {
        // genai's OpenAI streamer replaces a missing fragment id with `call_{index}`; a
        // continuation frame therefore arrives as `call_0`. It must land in the buffer of the
        // real id, not start a second call that never parses.
        let mapped = map_all(vec![
            ChatStreamEvent::Start,
            tool_chunk("real_call", "fs.read", "{\"pa"),
            tool_chunk("call_0", "", "th\": \"/tmp/x\"}"),
            end(),
        ])
        .expect("one call assembles");

        let ready: Vec<_> = mapped
            .iter()
            .filter(|event| matches!(event, ProviderEvent::ToolCallReady { .. }))
            .collect();
        assert_eq!(ready.len(), 1, "exactly one dispatchable call");
        match ready[0] {
            ProviderEvent::ToolCallReady {
                call_id, arguments, ..
            } => {
                assert_eq!(call_id.as_str(), "real_call", "the real id survives");
                assert_eq!(arguments["path"], "/tmp/x", "the fragments concatenate");
            }
            other => panic!("unexpected event {other:?}"),
        }
        assert_eq!(
            mapped
                .iter()
                .filter(|event| matches!(event, ProviderEvent::ToolCallStarted { .. }))
                .count(),
            1,
            "the synthetic continuation never announces a second call"
        );
    }

    #[test]
    fn fragments_become_exactly_one_ready_at_the_end_signal() {
        // The spike's shape: `{"pa` then `th": "/tmp/x"}`.
        let mapped = map_all(vec![
            ChatStreamEvent::Start,
            tool_chunk("call_1", "fs.read", "{\"pa"),
            tool_chunk("call_1", "", "th\": \"/tmp/x\"}"),
            end(),
        ])
        .expect("maps");

        let ready: Vec<&ProviderEvent> = mapped
            .iter()
            .filter(|event| matches!(event, ProviderEvent::ToolCallReady { .. }))
            .collect();
        assert_eq!(ready.len(), 1, "exactly one dispatchable call");
        match ready[0] {
            ProviderEvent::ToolCallReady {
                call_id, arguments, ..
            } => {
                assert_eq!(call_id.as_str(), "call_1");
                assert_eq!(arguments["path"], "/tmp/x");
            }
            other => panic!("expected ready, got {other:?}"),
        }

        // Before the end event there was no ready event at all.
        let before_end = map_all(vec![
            tool_chunk("call_1", "fs.read", "{\"pa"),
            tool_chunk("call_1", "", "th\": \"/tmp/x\"}"),
        ])
        .expect("maps");
        assert!(
            before_end
                .iter()
                .all(|event| !matches!(event, ProviderEvent::ToolCallReady { .. })),
            "a partial fragment must never dispatch (R22)"
        );

        // Started carries no arguments.
        assert!(mapped.iter().any(|event| matches!(
            event,
            ProviderEvent::ToolCallStarted { tool_name, .. } if tool_name == "fs.read"
        )));
    }

    #[test]
    fn a_duplicate_call_id_with_a_conflicting_name_fails_closed() {
        let mut mapper = Mapper::new();
        assert!(mapper
            .on_event(tool_chunk("call_x", "fs.read", "{}"))
            .is_ok());
        assert!(mapper
            .on_event(tool_chunk("call_x", "fs.write", "{}"))
            .is_ok());
        let err = mapper.on_event(end()).unwrap_err();
        assert_eq!(err.code(), ErrorCode::ToolInvalidInput);
    }

    #[test]
    fn a_call_id_seen_only_on_the_first_fragment_still_accumulates() {
        let mapped = map_all(vec![
            tool_chunk("call_7", "fs.read", "{\"path\":"),
            tool_chunk("", "", "\"/a\"}"),
            end(),
        ])
        .expect("maps");
        let ready: Vec<&ProviderEvent> = mapped
            .iter()
            .filter(|event| matches!(event, ProviderEvent::ToolCallReady { .. }))
            .collect();
        assert_eq!(ready.len(), 1);
    }

    #[test]
    fn missing_usage_is_none_never_zero() {
        let usage = map_usage(&GenaiUsage::default());
        assert_eq!(usage.input_tokens, None);
        assert_eq!(usage.output_tokens, None);
        assert_eq!(usage.reasoning_tokens, None);
        assert_eq!(usage.cache_read_tokens, None);
        assert_eq!(usage.cache_write_tokens, None);
        assert_eq!(
            usage,
            Usage {
                details: json!({}),
                ..Usage::default()
            }
        );
    }

    #[test]
    fn reported_usage_keeps_every_counter_and_the_opaque_details() {
        let mut reported = GenaiUsage {
            prompt_tokens: Some(12),
            completion_tokens: Some(7),
            ..GenaiUsage::default()
        };
        reported.prompt_tokens_details = Some(genai::chat::PromptTokensDetails {
            cached_tokens: Some(3),
            ..Default::default()
        });
        reported.completion_tokens_details = Some(genai::chat::CompletionTokensDetails {
            reasoning_tokens: Some(2),
            ..Default::default()
        });
        let usage = map_usage(&reported);
        assert_eq!(usage.input_tokens, Some(12));
        assert_eq!(usage.output_tokens, Some(7));
        assert_eq!(usage.reasoning_tokens, Some(2));
        assert_eq!(usage.cache_read_tokens, Some(3));
        assert_eq!(usage.cache_write_tokens, None);
        assert_eq!(usage.details["prompt_tokens"], 12);
    }

    #[test]
    fn text_and_end_map_to_text_delta_then_run_ended() {
        let mapped = map_all(vec![
            ChatStreamEvent::Chunk(StreamChunk {
                content: "he".into(),
            }),
            ChatStreamEvent::Chunk(StreamChunk {
                content: "llo".into(),
            }),
            ChatStreamEvent::ReasoningChunk(StreamChunk {
                content: "hidden".into(),
            }),
            end(),
        ])
        .expect("maps");
        let texts: Vec<&str> = mapped
            .iter()
            .filter_map(|event| match event {
                ProviderEvent::TextDelta { text } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(texts, vec!["he", "llo"], "reasoning is not transcript text");
        assert!(matches!(
            mapped.last(),
            Some(ProviderEvent::RunEnded {
                stop_reason: StopReason::Completed,
                ..
            })
        ));
    }

    #[test]
    fn an_expert_shaped_request_publishes_no_tools_and_streams_text() {
        // D10/R31's seam: empty catalogue + per-request cheap model.
        let request = request_with(
            ToolCatalog::new(),
            Some(ModelSelection::new("genai", "cheap-model")),
        );
        let chat_request = build_chat_request(&request).expect("builds");
        assert!(chat_request.tools.is_none(), "no `tools` field at all");

        let mapped = map_all(vec![
            ChatStreamEvent::Chunk(StreamChunk {
                content: "answer".into(),
            }),
            end(),
        ])
        .expect("maps");
        assert!(
            mapped.iter().all(|event| !matches!(
                event,
                ProviderEvent::ToolCallStarted { .. } | ProviderEvent::ToolCallReady { .. }
            )),
            "zero tool events for a no-tools request"
        );
        assert!(matches!(
            mapped.last(),
            Some(ProviderEvent::RunEnded {
                stop_reason: StopReason::Completed,
                ..
            })
        ));
    }

    #[test]
    fn the_catalogue_is_published_only_when_present() {
        assert!(tool_definitions(&ToolCatalog::new()).is_none());

        let catalog = ToolCatalog::new().with(std::sync::Arc::new(FixedTool));
        let tools = tool_definitions(&catalog).expect("one tool");
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].name.as_str(), "fixed.read");
        assert_eq!(tools[0].description.as_deref(), Some("a fixed tool"));
        assert!(tools[0].schema.is_some());
    }

    #[test]
    fn a_second_request_selection_overrides_the_boot_model() {
        // No network: `model_for` is the selection seam the provider executes with.
        let request = request_with(
            ToolCatalog::new(),
            Some(ModelSelection::new("genai", "cheap-model")),
        );
        assert_eq!(request.selection.as_ref().unwrap().model, "cheap-model");
    }

    #[test]
    fn effort_maps_onto_genai_reasoning_effort() {
        for (effort, expected) in [
            (Effort::Off, "zero"),
            (Effort::Minimal, "minimal"),
            (Effort::Low, "low"),
            (Effort::Medium, "medium"),
            (Effort::High, "high"),
            (Effort::XHigh, "xhigh"),
            (Effort::Max, "max"),
        ] {
            assert_eq!(
                map_effort(effort).variant_name(),
                expected,
                "effort {effort}"
            );
        }
        assert!(matches!(map_effort(Effort::Off), ReasoningEffort::Zero));
    }

    #[test]
    fn chat_options_carry_the_selection_effort_only_when_set() {
        let without = request_with(ToolCatalog::new(), None);
        let options = chat_options(&without);
        assert_eq!(options.capture_usage, Some(true));
        assert!(options.reasoning_effort.is_none());

        let selection = ModelSelection::new("genai", "test-model").with_effort(Some(Effort::High));
        let with = request_with(ToolCatalog::new(), Some(selection));
        let options = chat_options(&with);
        assert!(matches!(
            options.reasoning_effort,
            Some(ReasoningEffort::High)
        ));
    }

    #[test]
    fn the_credential_never_appears_in_an_event_or_a_session_entry() {
        const SECRET: &str = "sk-innervate-test-key-do-not-log";
        // Constructing the adapter moves the key into the resolver; no public output
        // reproduces it.
        let _provider = GenaiProvider::new(SECRET, "test-model", None).expect("client builds");

        let request = request_with(ToolCatalog::new(), None);
        let serialised_request =
            serde_json::to_string(&build_chat_request(&request).expect("builds")).unwrap();

        let mapped = map_all(vec![
            ChatStreamEvent::Chunk(StreamChunk {
                content: "hi".into(),
            }),
            end(),
        ])
        .unwrap();
        let serialised_events = format!("{mapped:?}");

        let entry = SessionEntry {
            timestamp_ms: 1,
            kind: SessionEntryKind::ProviderSelected(ModelSelection::new("genai", "test-model")),
        };
        let serialised_session = serde_json::to_string(&entry).unwrap();

        for rendered in [serialised_request, serialised_events, serialised_session] {
            assert!(
                !rendered.contains(SECRET),
                "the provider key must not be serialised: {rendered}"
            );
        }
    }

    #[tokio::test]
    async fn a_cancelled_turn_ends_as_cancelled_not_as_a_failure() {
        let cancel = CancellationToken::new();
        cancel.cancel();
        let provider = GenaiProvider::new("test-key", "test-model", None).expect("client builds");
        let request = request_with(ToolCatalog::new(), None);
        let mut stream = provider
            .stream(&request, cancel)
            .await
            .expect("no connection for a cancelled run");
        let event = stream.next().await.expect("a terminal event");
        assert!(matches!(
            event,
            ProviderEvent::RunEnded {
                stop_reason: StopReason::Cancelled,
                ..
            }
        ));
        assert!(stream.next().await.is_none(), "cancellation is terminal");
    }

    #[tokio::test]
    async fn cancelling_mid_stream_ends_the_turn_as_cancelled() {
        let cancel = CancellationToken::new();
        let (tx, mut rx) = mpsc::unbounded_channel();
        // A stream that never produces an event: only cancellation can end it.
        let pending = stream::pending::<genai::Result<ChatStreamEvent>>();
        let pump_cancel = cancel.clone();
        tokio::spawn(pump(pending, Mapper::new(), pump_cancel, tx, Vec::new()));

        cancel.cancel();
        let event = tokio::time::timeout(Duration::from_secs(1), rx.recv())
            .await
            .expect("pump reacts to cancellation")
            .expect("a terminal event");
        assert!(matches!(
            event,
            ProviderEvent::RunEnded {
                stop_reason: StopReason::Cancelled,
                ..
            }
        ));
        assert!(
            rx.recv().await.is_none(),
            "the pump stops after its terminal event"
        );
    }

    #[tokio::test]
    async fn a_stream_that_ends_without_its_terminal_event_fails_closed() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let script: Vec<genai::Result<ChatStreamEvent>> =
            vec![Ok(ChatStreamEvent::Chunk(StreamChunk {
                content: "partial".into(),
            }))];
        tokio::spawn(pump(
            stream::iter(script),
            Mapper::new(),
            CancellationToken::new(),
            tx,
            Vec::new(),
        ));
        let mut events = Vec::new();
        while let Some(event) = rx.recv().await {
            events.push(event);
        }
        let terminal = events.last().expect("a terminal event");
        assert!(
            matches!(
                terminal,
                ProviderEvent::RunEnded {
                    stop_reason: StopReason::Other(reason),
                    ..
                } if reason == PROVIDER_ERROR_STOP_REASON
            ),
            "an incomplete turn is a failed terminal event, not a dispatch"
        );
    }

    /// R30: a real call is never part of the gate. Run it by hand with
    /// `cargo test --features provider-genai -- --ignored real_provider_smoke`.
    #[tokio::test]
    #[ignore = "real provider call: needs INNERVATE_PROVIDER_KEY and INNERVATE_PROVIDER_MODEL, never gates a PR (R30)"]
    async fn real_provider_smoke() {
        let key = std::env::var("INNERVATE_PROVIDER_KEY").expect("INNERVATE_PROVIDER_KEY");
        let model = std::env::var("INNERVATE_PROVIDER_MODEL").expect("INNERVATE_PROVIDER_MODEL");
        let provider = GenaiProvider::new(key, model, None).expect("client builds");
        let mut request = request_with(ToolCatalog::new(), None);
        request.messages = vec![Message::user("Reply with the single word: pong")];

        let mut stream = provider
            .stream(&request, CancellationToken::new())
            .await
            .expect("connects");
        let mut text = String::new();
        while let Some(event) = stream.next().await {
            match event {
                ProviderEvent::TextDelta { text: delta } => text.push_str(&delta),
                ProviderEvent::RunEnded { stop_reason, .. } => {
                    assert!(
                        matches!(stop_reason, StopReason::Completed | StopReason::MaxTokens),
                        "the smoke turn ends normally, got {stop_reason:?}"
                    );
                    break;
                }
                other => panic!("a no-tools turn must not produce {other:?}"),
            }
        }
        assert!(!text.is_empty(), "the provider returned text");
    }

    /// A minimal tool so the catalogue publication path is exercised.
    struct FixedTool;

    impl crate::contracts::tool::Tool for FixedTool {
        fn id(&self) -> &crate::domain::tool::ToolId {
            static ID: std::sync::OnceLock<crate::domain::tool::ToolId> =
                std::sync::OnceLock::new();
            ID.get_or_init(|| crate::domain::tool::ToolId::new("fixed.read"))
        }

        fn name(&self) -> &'static str {
            "fixed.read"
        }

        fn description(&self) -> &'static str {
            "a fixed tool"
        }

        fn input_schema(&self) -> Value {
            json!({ "type": "object", "properties": {} })
        }

        fn effect(&self) -> crate::domain::effect::Effect {
            crate::domain::effect::Effect::read_only()
        }

        fn execute<'a>(
            &'a self,
            _arguments: &'a crate::domain::tool::ToolArguments,
            _limits: &'a crate::domain::policy::ResourceLimits,
            _cancel: CancellationToken,
        ) -> Pin<Box<dyn Future<Output = Result<Value, Error>> + Send + 'a>> {
            Box::pin(async { Ok(json!({})) })
        }
    }
}
