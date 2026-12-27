import { createServer, type IncomingMessage, type ServerResponse } from "node:http";
import type { AddressInfo } from "node:net";
import { pathToFileURL } from "node:url";
import { splitArguments, type Scenario, type ScenarioTurn } from "./scenario";

export interface JournalRequest {
  index: number;
  path: string;
  body: Record<string, unknown>;
  at: number;
}

export interface Journal {
  requests: JournalRequest[];
  cursor: number;
}

export interface ScriptedServer {
  port: number;
  journal(): Promise<Journal>;
  close(): void;
  /** Extra deterministic synchronization hook used by the cancellation test. */
  waitForRequest(index: number): Promise<JournalRequest>;
}

function sendJson(res: ServerResponse, status: number, value: unknown): void {
  res.statusCode = status;
  res.setHeader("content-type", "application/json; charset=utf-8");
  res.end(JSON.stringify(value));
}

async function readBody(req: IncomingMessage): Promise<Record<string, unknown>> {
  const chunks: Buffer[] = [];
  for await (const chunk of req) chunks.push(Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk));
  if (chunks.length === 0) return {};
  const value = JSON.parse(Buffer.concat(chunks).toString("utf8")) as unknown;
  if (!value || typeof value !== "object" || Array.isArray(value)) {
    throw new Error("Expected a JSON object request body");
  }
  return value as Record<string, unknown>;
}

function sse(res: ServerResponse, value: unknown): void {
  res.write(`data: ${JSON.stringify(value)}\n\n`);
}

function completionChunk(finishReason: "tool_calls" | "stop"): unknown {
  return { choices: [{ index: 0, delta: {}, finish_reason: finishReason }] };
}

function usageChunk(turn: ScenarioTurn): unknown | undefined {
  if (!turn.usage) return undefined;
  // Only reported counters appear on the wire: an absent counter must reach the adapter as
  // `None` (not reported), never as a synthesized zero (R25).
  const usage: Record<string, unknown> = {};
  if (turn.usage.input_tokens !== undefined) usage.prompt_tokens = turn.usage.input_tokens;
  if (turn.usage.output_tokens !== undefined) usage.completion_tokens = turn.usage.output_tokens;
  if (turn.usage.reasoning_tokens !== undefined) {
    usage.completion_tokens_details = { reasoning_tokens: turn.usage.reasoning_tokens };
  }
  if (turn.usage.cache_read_tokens !== undefined || turn.usage.cache_write_tokens !== undefined) {
    const details: Record<string, unknown> = {};
    if (turn.usage.cache_read_tokens !== undefined) details.cached_tokens = turn.usage.cache_read_tokens;
    if (turn.usage.cache_write_tokens !== undefined) details.cache_creation_tokens = turn.usage.cache_write_tokens;
    usage.prompt_tokens_details = details;
  }
  return { choices: [], usage };
}

async function waitForDelay(req: IncomingMessage, res: ServerResponse, ms: number): Promise<boolean> {
  if (ms <= 0) return !res.destroyed;
  return new Promise((resolve) => {
    let settled = false;
    const finish = (alive: boolean) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      req.off("aborted", onClose);
      res.off("close", onClose);
      resolve(alive);
    };
    const onClose = () => finish(false);
    const timer = setTimeout(() => finish(!res.destroyed), ms);
    req.once("aborted", onClose);
    res.once("close", onClose);
  });
}

async function streamTurn(res: ServerResponse, turn: ScenarioTurn, req: IncomingMessage): Promise<void> {
  res.statusCode = 200;
  res.setHeader("content-type", "text/event-stream; charset=utf-8");
  res.setHeader("cache-control", "no-cache, no-transform");
  res.setHeader("connection", "keep-alive");
  res.flushHeaders();

  if (turn.delay_ms && !(await waitForDelay(req, res, turn.delay_ms))) return;

  if (turn.thinking) {
    // Reasoning is a distinct delta and is never combined with ordinary content.
    sse(res, { choices: [{ index: 0, delta: { reasoning_content: turn.thinking }, finish_reason: null }] });
  }
  if (turn.text) {
    sse(res, { choices: [{ index: 0, delta: { content: turn.text }, finish_reason: null }] });
  }

  const calls = turn.tool_calls ?? [];
  if (calls.length > 0) {
    const splitCalls = calls.map((call) => {
      const serialized = JSON.stringify(call.arguments);
      return { call, fragments: splitArguments(serialized, call.fragments ?? 1) };
    });
    const frameCount = Math.max(...splitCalls.map(({ fragments }) => fragments.length));

    for (let frame = 0; frame < frameCount; frame += 1) {
      const deltas = splitCalls.flatMap(({ call, fragments }, index) => {
        if (frame >= fragments.length) return [];
        const functionPart: Record<string, unknown> = { arguments: fragments[frame] };
        const fragment: Record<string, unknown> = { index };
        if (frame === 0) {
          fragment.id = call.id;
          fragment.type = "function";
          functionPart.name = call.name;
        }
        fragment.function = functionPart;
        return [fragment];
      });
      // Each fragment round is one SSE frame; id and function.name only occur in round zero.
      sse(res, { choices: [{ index: 0, delta: { tool_calls: deltas }, finish_reason: null }] });
    }
    sse(res, completionChunk("tool_calls"));
  } else {
    sse(res, completionChunk("stop"));
  }

  const usage = usageChunk(turn);
  if (usage) sse(res, usage);
  res.write("data: [DONE]\n\n");
  res.end();
}

export async function startScriptedServer(initialScenario: Scenario): Promise<ScriptedServer> {
  let scenario = structuredClone(initialScenario);
  let cursor = 0;
  const requests: JournalRequest[] = [];
  const waiters = new Map<number, Array<(request: JournalRequest) => void>>();

  const server = createServer(async (req, res) => {
    const url = new URL(req.url ?? "/", "http://127.0.0.1");

    if (req.method === "GET" && url.pathname === "/__journal") {
      sendJson(res, 200, { requests: structuredClone(requests), cursor });
      return;
    }
    if (req.method === "POST" && url.pathname === "/__reset") {
      requests.splice(0, requests.length);
      cursor = 0;
      sendJson(res, 200, { ok: true });
      return;
    }
    if (req.method === "POST" && url.pathname === "/__scenario") {
      try {
        const body = await readBody(req);
        const turns = body.turns;
        if (!Array.isArray(turns)) {
          sendJson(res, 400, { error: "turns must be an array" });
          return;
        }
        scenario = { ...scenario, turns: turns as ScenarioTurn[] };
        cursor = 0;
        requests.splice(0, requests.length);
        sendJson(res, 200, { ok: true });
      } catch (error) {
        sendJson(res, 400, { error: String(error) });
      }
      return;
    }

    // Accept the OpenAI-conventional path and the bare one: the base URL's trailing slash decides
    // what the client joins, and both readings are the same operation.
    if (req.method !== "POST" || !["/v1/chat/completions", "/chat/completions"].includes(url.pathname)) {
      sendJson(res, 404, { error: "not_found" });
      return;
    }

    let body: Record<string, unknown>;
    try {
      body = await readBody(req);
    } catch (error) {
      sendJson(res, 400, { error: `invalid_json: ${String(error)}` });
      return;
    }

    const index = cursor;
    const request: JournalRequest = {
      index,
      path: url.pathname,
      body: structuredClone(body),
      at: Date.now(),
    };
    requests.push(request);
    cursor += 1;
    for (const resolve of waiters.get(index) ?? []) resolve(structuredClone(request));
    waiters.delete(index);

    const turn = scenario.turns[index];
    if (!turn) {
      sendJson(res, 500, { error: { code: "scenario_exhausted", message: "No scripted turn remains" } });
      return;
    }

    if (turn.fail === "http_500" || turn.fail === "http_429") {
      const status = turn.fail === "http_500" ? 500 : 429;
      if (turn.retry_after !== undefined) res.setHeader("retry-after", turn.retry_after);
      if (turn.retry_after_ms !== undefined) res.setHeader("retry-after-ms", String(turn.retry_after_ms));
      sendJson(res, status, {
        error: {
          message: turn.fail === "http_429" ? "scripted rate limit" : "scripted provider failure",
          type: turn.fail,
          code: turn.fail,
        },
      });
      return;
    }

    if (turn.fail === "http_402_in_flight") {
      // OpenRouter's in-flight budget refusal (the S8 observation): 402 with a recoverable
      // budget reason and an optional Retry-After header.
      if (turn.retry_after !== undefined) res.setHeader("retry-after", turn.retry_after);
      if (turn.retry_after_ms !== undefined) res.setHeader("retry-after-ms", String(turn.retry_after_ms));
      sendJson(res, 402, {
        message:
          "This request would exceed your available credits given your current in-flight requests. Retry after in-flight requests settle, or add credits.",
        code: 402,
        metadata: {
          reason: "in_flight_budget_exhausted",
          limit_source: "openrouter_in_flight_budget",
          remedy_hint: "Retry after your in-flight requests settle (see the Retry-After header).",
        },
      });
      return;
    }

    if (turn.fail === "http_402_insufficient") {
      // An unrecoverable 402 (OpenAI-shaped error envelope): no credits left, nothing to wait out.
      sendJson(res, 402, {
        error: {
          message: "Insufficient credits",
          type: "insufficient_quota",
          code: "insufficient_credits",
        },
      });
      return;
    }

    if (turn.fail === "malformed_chunk") {
      res.statusCode = 200;
      res.setHeader("content-type", "text/event-stream; charset=utf-8");
      res.flushHeaders();
      res.write("data: {not json}\n\n");
      res.end();
      return;
    }

    if (turn.fail === "close_mid_stream") {
      res.statusCode = 200;
      res.setHeader("content-type", "text/event-stream; charset=utf-8");
      res.flushHeaders();
      sse(res, { choices: [{ index: 0, delta: { content: turn.partial_text ?? "partial response" }, finish_reason: null }] });
      setImmediate(() => res.destroy());
      return;
    }

    try {
      await streamTurn(res, turn, req);
    } catch (error) {
      if (!res.destroyed) res.destroy(error instanceof Error ? error : undefined);
    }
  });

  await new Promise<void>((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", () => {
      server.off("error", reject);
      resolve();
    });
  });
  const port = (server.address() as AddressInfo).port;

  return {
    port,
    journal: async () => ({ requests: structuredClone(requests), cursor }),
    waitForRequest: async (index: number) => {
      const found = requests[index];
      if (found) return structuredClone(found);
      return new Promise<JournalRequest>((resolve) => {
        const bucket = waiters.get(index) ?? [];
        bucket.push(resolve);
        waiters.set(index, bucket);
      });
    },
    close: () => {
      server.close();
      server.closeAllConnections?.();
    },
  };
}

// Optional standalone entry point: `node server.js '<scenario-json>'`. Only this mode announces
// the port: an in-process server (the test harness) returns it, and printing would pollute the
// gate's output.
if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const raw = process.argv[2];
  if (!raw) throw new Error("Pass a scenario JSON string as the first argument");
  const scenario = JSON.parse(raw) as Scenario;
  const running = await startScriptedServer(scenario);
  process.stdout.write(`LISTENING ${running.port}\n`);
}
