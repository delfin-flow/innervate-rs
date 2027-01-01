//! S18a — context window guard, prune policy, per-run system prompt and per-turn usage
//! (D38, D39, D40).
//!
//! Contract:
//! - an over-window request fails typed `context_window_exceeded` (exit 11) BEFORE any provider
//!   request is issued, and the policy application is recorded in the session log;
//! - the engine prune policy replaces the oldest tool-result payloads first, reduces the
//!   estimate, and the session log records the policy entry so replay shows the reduction;
//! - a per-run system prompt is placed at the front of the provider request, never stored in the
//!   conversation transcript, and a continued session with a resent system message carries
//!   exactly one system message and a stable prefix;
//! - every provider turn records a `turn_usage` session entry (counters + price estimate), so
//!   replay reconstructs per-turn usage and the cache-hit ratio.

import { describe, expect, it } from "vitest";
import {
  eventKind,
  messageText,
  messagesFromRequest,
  replayRun,
  runPrompt,
  startProviderScenario,
  stopProviderScenario,
  withTestEnv,
  type ProviderFixture,
  type RunObservation,
  type ScenarioOptions,
} from "./harness";

const providerDescribe = describe.skipIf(!process.env.INNERVATE_PROVIDER_BIN);

const MODEL = "openai::test-model";

async function withFixture(
  testContext: any,
  scenarioName: string,
  options: ScenarioOptions,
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

function failedError(run: RunObservation): Record<string, any> | undefined {
  const failed = run.events.find((event) => eventKind(event) === "run_failed");
  return failed?.error as Record<string, any> | undefined;
}

function replayEntries(replay: { json?: unknown }): Array<Record<string, any>> {
  const json = replay.json;
  const rows = Array.isArray(json) ? json : json ? [json] : [];
  return rows.map((row: any) => row.event as Record<string, any>);
}

providerDescribe("context window, policy, system prompt and per-turn usage (S18a)", () => {
  it("an over-window request fails context_window_exceeded before any provider request", async (ctx) => {
    await withFixture(
      ctx,
      "context-window-over",
      { contextWindows: [{ provider: "genai", model: MODEL, tokens: 1 }] },
      async (fixture) => {
        const run = await runPrompt(fixture, "This prompt cannot fit a one-token window.");
        expect(run.exitCode, `D38: over-window is exit 11; stderr: ${run.stderr}`).toBe(11);
        const error = failedError(run);
        expect(error?.code, "D38: typed context_window_exceeded, never internal").toBe(
          "context_window_exceeded",
        );
        expect(error?.detail?.window, "D38: the detail carries the declared window").toBe(1);
        const journal = await fixture.server.journal();
        expect(
          journal.requests.length,
          "D38: no provider request may be dispatched when the request does not fit",
        ).toBe(0);

        const replay = await replayRun(fixture, run.runId ?? "");
        const text = JSON.stringify(replay.json ?? replay.raw);
        expect(text, "D38: replay records the policy application").toMatch(
          /"kind"\s*:\s*"context_policy"/,
        );
        expect(text, "D38: the policy entry names the policy").toContain("prune");
        expect(text, "D38: replay records the context_window_exceeded outcome").toContain(
          "context_window_exceeded",
        );
      },
    );
  });

  it("the prune policy reduces the request and replay shows the reduction", async (ctx) => {
    await withFixture(
      ctx,
      "context-prune",
      { contextWindows: [{ provider: "genai", model: MODEL, tokens: 1500 }] },
      async (fixture) => {
        const run = await runPrompt(fixture, "Read big.txt twice, then answer.");
        expect(
          run.exitCode,
          `D38: the pruned request must fit the declared window; stderr: ${run.stderr}`,
        ).toBe(0);
        expect(run.transcript, "D38: the final answer is delivered").toContain("pruning");
        const journal = await fixture.server.journal();
        expect(journal.requests.length, "D38: three provider turns ran").toBe(3);
        const prunedTurn = messageText(messagesFromRequest(journal, 2));
        expect(prunedTurn, "D38: the dispatched request carries the pruned placeholder").toContain(
          '"pruned":true',
        );
        expect(prunedTurn, "D38: the newest tool result is kept verbatim").toContain("xxxx");

        const replay = await replayRun(fixture, run.runId ?? "");
        const entries = replayEntries(replay);
        const reductions = entries.filter(
          (entry) =>
            entry.kind === "context_policy" &&
            Number(entry.removed_tool_results) >= 1 &&
            Number(entry.estimated_tokens_out) < Number(entry.estimated_tokens_in),
        );
        expect(
          reductions.length,
          `D38: replay must show a policy entry with a real reduction: ${JSON.stringify(entries)}`,
        ).toBeGreaterThanOrEqual(1);
        expect(reductions[0].window_tokens, "D38: the entry records the declared window").toBe(1500);
      },
    );
  });

  it("a resent system prompt stays single and the session prefix stays stable", async (ctx) => {
    await withFixture(ctx, "context-session-system", {}, async (fixture) => {
      const extraArgs = ["--session", "sys-session", "--system-prompt", "Be brief."];
      const first = await runPrompt(fixture, "first question", { extraArgs });
      expect(first.exitCode, `D40: first run succeeds; stderr: ${first.stderr}`).toBe(0);
      const second = await runPrompt(fixture, "second question", { extraArgs });
      expect(second.exitCode, `D40: second run succeeds; stderr: ${second.stderr}`).toBe(0);

      const journal = await fixture.server.journal();
      expect(journal.requests.length, "D40: two runs, two provider requests").toBe(2);
      const firstMessages = journal.requests[0].body.messages as Array<Record<string, any>>;
      const secondMessages = journal.requests[1].body.messages as Array<Record<string, any>>;
      const systems = (messages: Array<Record<string, any>>) =>
        messages.filter((message) => message.role === "system");
      expect(systems(firstMessages).length, "D40: first request has one system message").toBe(1);
      expect(systems(secondMessages).length, "D40: continued session has one system message").toBe(
        1,
      );
      expect(JSON.stringify(systems(secondMessages)[0]), "D40: the system prompt is resent").toContain(
        "Be brief.",
      );
      expect(
        JSON.stringify(secondMessages.slice(0, firstMessages.length)),
        "D40: the second request extends the first with a stable prefix",
      ).toBe(JSON.stringify(firstMessages));
      expect(secondMessages.length, "D40: the second request adds the new user turn").toBe(
        firstMessages.length + 2,
      );

      const replay = await replayRun(fixture, second.runId ?? "");
      const replayText = JSON.stringify(replay.json ?? replay.raw);
      expect(
        (replayText.match(/Be brief\./g) ?? []).length,
        "D40: the system prompt is not persisted into the per-run input log",
      ).toBe(0);
    });
  });

  it("replay reconstructs per-turn usage and cache-hit ratio with price estimates", async (ctx) => {
    await withFixture(
      ctx,
      "context-turn-usage",
      {
        pricing: [
          {
            provider: "genai",
            model: MODEL,
            input: 1_000_000,
            output: 2_000_000,
            cache_read: 0,
          },
        ],
      },
      async (fixture) => {
        const run = await runPrompt(fixture, "Read input.txt and answer.");
        expect(run.exitCode, `D39: the run succeeds; stderr: ${run.stderr}`).toBe(0);
        const replay = await replayRun(fixture, run.runId ?? "");
        const entries = replayEntries(replay).filter((entry) => entry.kind === "turn_usage");
        expect(entries.length, `D39: one turn_usage entry per provider turn: ${JSON.stringify(entries)}`).toBe(2);
        expect(entries[0].turn).toBe(1);
        expect(entries[1].turn).toBe(2);
        expect(entries[0].provider).toBe("genai");
        expect(entries[0].model).toBe(MODEL);
        expect(entries[0].usage.input_tokens).toBe(100);
        expect(entries[0].usage.output_tokens).toBe(10);
        expect(entries[0].usage.cache_read_tokens).toBe(40);
        expect(entries[1].usage.input_tokens).toBe(150);
        expect(entries[1].usage.cache_read_tokens).toBe(100);
        // 100 input x 1 micro + 10 output x 2 micros = 120; 150 + 40 = 190.
        expect(entries[0].cost_micros).toBe(120);
        expect(entries[1].cost_micros).toBe(190);
        const inputTotal = entries.reduce((sum, entry) => sum + Number(entry.usage.input_tokens), 0);
        const cacheTotal = entries.reduce(
          (sum, entry) => sum + Number(entry.usage.cache_read_tokens),
          0,
        );
        expect(cacheTotal / inputTotal, "D39: cache-hit ratio is reconstructable from replay").toBeCloseTo(
          0.56,
          5,
        );
      },
    );
  });
});
