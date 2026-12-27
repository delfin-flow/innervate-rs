import { describe, expect, it } from "vitest";
import {
  eventKind,
  replayRun,
  runPrompt,
  runCliFor,
  startProviderScenario,
  stopProviderScenario,
  waitForRunId,
  withTestEnv,
  type ProviderFixture,
} from "./harness";

const providerDescribe = describe.skipIf(!process.env.INNERVATE_PROVIDER_BIN);

async function withFixture(
  testContext: any,
  scenarioName: string,
  options: { limits?: Record<string, number> } = {},
  check: (fixture: ProviderFixture) => Promise<void>,
): Promise<void> {
  await withTestEnv(async (env: any) => {
    let fixture: ProviderFixture | undefined;
    try {
      fixture = await startProviderScenario(env, scenarioName, options);
      if (fixture.skipReason) testContext.skip(fixture.skipReason);
      await check(fixture);
    } finally {
      if (fixture) await stopProviderScenario(fixture);
    }
  });
}

function walk(value: any, visit: (node: any) => void): void {
  if (!value || typeof value !== "object") return;
  visit(value);
  if (Array.isArray(value)) value.forEach((item) => walk(item, visit));
  else Object.values(value).forEach((item) => walk(item, visit));
}

providerDescribe("agentic provider runtime scenarios 8–11", () => {
  it("scenario 8: stops dispatch at max_tool_calls and reports budget_exceeded with exit 9", async (ctx) => {
    await withFixture(ctx, "budget-exhausted", { limits: { max_tool_calls: 2 } }, async (fixture) => {
      const run = await runPrompt(fixture, "Keep using echo until the runtime stops you.");
      const started = run.events.filter((event) => eventKind(event) === "tool_started");
      expect(started.length, "scenario 8: no third tool may dispatch after max_tool_calls=2").toBe(2);
      expect(JSON.stringify(run.raw), "scenario 8: run failure must identify budget_exceeded").toContain("budget_exceeded");
      expect(run.exitCode ?? run.raw?.exitCode ?? run.raw?.code, "scenario 8: exhausted tool-call budget must return exit code 9").toBe(9);
      const journal = await fixture.server.journal();
      expect(journal.requests.length, "scenario 8: the model may request the over-budget call, but no later answer turn may run").toBe(3);
      expect(JSON.stringify(journal.requests[2].body.messages), "scenario 8: the over-budget request must still receive the second echo result").toContain("two");
      const replay = await replayRun(fixture, run.runId ?? "");
      expect(JSON.stringify(replay.json ?? replay.raw), "scenario 8: replay must retain the budget_exceeded failure").toContain("budget_exceeded");
    });
  });

  it("scenario 9: cancels an in-flight delayed provider turn with exit 8", async (ctx) => {
    await withFixture(ctx, "cancel-mid-stream", {}, async (fixture) => {
      let observedRunId: string | undefined;
      const running = runPrompt(fixture, "Wait for the provider response and then summarize.", {
        onRunId: (runId) => { observedRunId = runId; },
      });
      await fixture.server.waitForRequest(0);
      const runId = observedRunId ?? await waitForRunId(fixture);
      const cancel = await runCliFor(fixture, ["cancel", runId]);
      expect(cancel.exitCode ?? 0, "scenario 9: cancel command must be accepted for the active run").toBe(0);
      const run = await running;
      expect(run.events.some((event) => eventKind(event) === "run_cancelled"), "scenario 9: the run must emit run_cancelled").toBe(true);
      expect(run.exitCode ?? run.raw?.exitCode ?? run.raw?.code, "scenario 9: cancellation must return exit code 8").toBe(8);
      const journal = await fixture.server.journal();
      expect(journal.requests.length, "scenario 9: cancellation must happen while the first delayed provider request is in flight").toBe(1);
    });
  });

  it("scenario 10a: classifies an HTTP 429 as provider_limited, never internal (S8/D23)", async (ctx) => {
    await withFixture(ctx, "provider-failure", {}, async (fixture) => {
      const run = await runPrompt(fixture, "Call the provider and report the answer.");
      expect(run.exitCode ?? run.raw?.exitCode ?? run.raw?.code,
        "scenario 10a: a provider limit with no retry budget must exit 10 (provider_limited), not 1 (internal)").toBe(10);
      expect(JSON.stringify(run.raw), "scenario 10a: HTTP 429 must be surfaced as provider_limited").toContain("provider_limited");
      expect(JSON.stringify(run.raw), "scenario 10a: a provider limit must never be classified internal").not.toContain('"code":"internal"');
      expect(run.events.filter((event) => eventKind(event) === "tool_call_ready").length,
        "scenario 10a: provider failure before a model turn must not emit tool_call_ready").toBe(0);
      expect((await fixture.server.journal()).requests.length,
        "scenario 10a: with the default retry budget (0) the provider is not called again").toBe(1);
    });
  });

  it("scenario 10b: classifies a mid-stream socket close as a provider failure", async (ctx) => {
    await withFixture(ctx, "provider-failure", {}, async (fixture) => {
      const response = await fetch(`http://127.0.0.1:${fixture.server.port}/__scenario`, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ turns: [{ fail: "close_mid_stream", partial_text: "incomplete" }] }),
      });
      expect(response.ok, "scenario 10b: control endpoint must install the close_mid_stream turn").toBe(true);
      const run = await runPrompt(fixture, "Call the provider and report the answer.");
      expect(JSON.stringify(run.raw), "scenario 10b: a truncated SSE stream must surface as a typed provider failure").toMatch(/provider|stream|closed|incomplete|internal/i);
      expect(run.exitCode ?? run.raw?.exitCode ?? run.raw?.code, "scenario 10b: mid-stream provider failure must exit 1").toBe(1);
      expect(run.events.filter((event) => eventKind(event) === "tool_call_ready").length,
        "scenario 10b: a truncated provider stream must not emit tool_call_ready").toBe(0);
    });
  });

  it("scenario 11: records prompt, completion, and reasoning usage without null-to-zero coercion", async (ctx) => {
    await withFixture(ctx, "usage-recorded", {}, async (fixture) => {
      const run = await runPrompt(fixture, "Return the scripted answer and preserve token usage.");
      expect(run.transcript, "scenario 11: the provider's final text must be delivered").toContain("Usage was received");
      const finished = run.events.find((event) => eventKind(event) === "run_finished");
      expect(finished, "scenario 11: run_finished must be emitted").toBeTruthy();
      let usage: any;
      walk(finished, (node) => { if (node?.usage && typeof node.usage === "object") usage = node.usage; });
      expect(usage, "scenario 11: run_finished.outcome must contain usage").toBeTruthy();
      expect(usage.prompt_tokens ?? usage.input_tokens, "scenario 11: prompt token usage must be 21").toBe(21);
      expect(usage.completion_tokens ?? usage.output_tokens, "scenario 11: completion token usage must be 8").toBe(8);
      expect(usage.completion_tokens_details?.reasoning_tokens ?? usage.reasoning_tokens,
        "scenario 11: reasoning token usage must be 5").toBe(5);
      expect(usage.total_tokens === 0, "scenario 11: an unreported total_tokens field must not be synthesized as zero").toBe(false);
      const journal = await fixture.server.journal();
      expect(journal.requests.length, "scenario 11: final answer and usage must come from one journalled provider turn").toBe(1);
      expect(JSON.stringify(journal.requests[0].body.messages), "scenario 11: the server journal must retain the user's initial prompt").toContain("preserve token usage");
      const replay = await replayRun(fixture, run.runId ?? "");
      const replayText = JSON.stringify(replay.json ?? replay.raw);
      expect(replayText, "scenario 11: session replay must preserve reasoning token usage").toContain("reasoning_tokens");
      expect(replayText, "scenario 11: session replay must preserve the prompt token count").toContain("21");
    });
  });
});
