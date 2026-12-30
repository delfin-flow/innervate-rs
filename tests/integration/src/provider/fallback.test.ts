//! D33 — model fallback chain (red-first integration tests).
//!
//! Contract:
//! - `--fallback-model <MODEL>` (per-run on `run`, forwarded as `runs.start.fallback_models`; a
//!   config mirror on `start`/`-p`/`config validate`) names an ordered chain after the primary
//!   model;
//! - a provider turn that fails before any neutral event (429/402 limit, 5xx, connect failure)
//!   switches to the next model and retries the same turn immediately — no wait is consumed;
//! - the switch emits a `provider_fallback { from, to, reason }` run event and session entry, the
//!   journal shows the next request used the fallback model, and pricing from then on uses the
//!   new model;
//! - when the chain is exhausted the existing D23 terminal applies (`provider_limited`).

import { describe, expect, it } from "vitest";
import {
  eventKind,
  replayRun,
  runPrompt,
  startProviderScenario,
  stopProviderScenario,
  withTestEnv,
  type PricingEntry,
  type ProviderFixture,
  type RunObservation,
  type ScenarioOptions,
} from "./harness";

const providerDescribe = describe.skipIf(!process.env.INNERVATE_PROVIDER_BIN);

const PRIMARY_MODEL = "openai::test-model";
const ALT_MODEL = "openai::alt-model";
const ALT_FLAG = ["--fallback-model", ALT_MODEL];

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

function fallbackEvents(run: RunObservation): Array<Record<string, any>> {
  return run.events.filter((event) => eventKind(event) === "provider_fallback");
}

function failedError(run: RunObservation): Record<string, any> | undefined {
  const failed = run.events.find((event) => eventKind(event) === "run_failed");
  return failed?.error as Record<string, any> | undefined;
}

function replayText(replay: { json?: unknown; raw: { stdout: string } }): string {
  return JSON.stringify(replay.json ?? replay.raw);
}

providerDescribe("model fallback chain (D33)", () => {
  it("a 429 switches to the fallback model and retries the same turn without waiting", async (ctx) => {
    // Retry-After is 60 s: if the loop waited instead of switching the run would exceed the
    // harness's 30 s timeout. A fallback switch must be immediate.
    await withFixture(ctx, "provider-fallback-429", {}, async (fixture) => {
      const run = await runPrompt(fixture, "Call the provider and report the answer.", {
        extraArgs: ALT_FLAG,
      });
      expect(run.exitCode, `D33: the fallback model must let the run finish; stderr: ${run.stderr}`).toBe(0);
      expect(run.transcript, "D33: the fallback model's answer must be delivered").toContain(
        "Recovered on the fallback model.",
      );
      const switches = fallbackEvents(run);
      expect(switches.length, "D33: the switch must be an exposed provider_fallback event").toBe(1);
      expect(switches[0].from, "D33: the switch records the failing model").toBe(PRIMARY_MODEL);
      expect(switches[0].to, "D33: the switch records the fallback model").toBe(ALT_MODEL);
      expect(switches[0].reason, "D33: a 429 is classified as a rate limit").toBe("rate_limited");

      const journal = await fixture.server.journal();
      expect(journal.requests.length, "D33: one failed primary request and one fallback request").toBe(2);
      expect(journal.requests[0].body.model, "D33: the first request used the primary model").toBe("test-model");
      expect(journal.requests[1].body.model, "D33: the retried turn used the fallback model").toBe("alt-model");

      const replay = await replayRun(fixture, run.runId ?? "");
      const text = replayText(replay);
      expect(text, "D33: the session log must record the fallback switch").toMatch(/"kind"\s*:\s*"provider_fallback"/);
      expect(text, "D33: the session entry must name the fallback model").toContain(ALT_MODEL);
      expect(text, "D33: the session entry must record the reason").toContain("rate_limited");
    });
  });

  it("a 5xx provider failure switches to the fallback model (reason provider_error)", async (ctx) => {
    await withFixture(ctx, "provider-fallback-500", {}, async (fixture) => {
      const run = await runPrompt(fixture, "Call the provider and report the answer.", {
        extraArgs: ALT_FLAG,
      });
      expect(run.exitCode, `D33: a 5xx on the primary must fall back; stderr: ${run.stderr}`).toBe(0);
      expect(run.transcript, "D33: the fallback model's answer must be delivered").toContain(
        "Recovered after a provider failure.",
      );
      const switches = fallbackEvents(run);
      expect(switches.length, "D33: the switch must be exposed").toBe(1);
      expect(switches[0].reason, "D33: non-limit provider failures use reason provider_error").toBe("provider_error");
      const journal = await fixture.server.journal();
      expect(journal.requests.length).toBe(2);
      expect(journal.requests[0].body.model).toBe("test-model");
      expect(journal.requests[1].body.model).toBe("alt-model");
    });
  });

  it("a 402 quota refusal switches to the fallback model (reason insufficient_credits)", async (ctx) => {
    await withFixture(ctx, "provider-fallback-500", {}, async (fixture) => {
      const response = await fetch(`http://127.0.0.1:${fixture.server.port}/__scenario`, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({
          turns: [
            { fail: "http_402_insufficient" },
            { text: "Recovered after a quota refusal.", usage: { input_tokens: 10, output_tokens: 4 } },
          ],
        }),
      });
      expect(response.ok, "D33: control endpoint must install the 402 turns").toBe(true);

      const run = await runPrompt(fixture, "Call the provider and report the answer.", {
        extraArgs: ALT_FLAG,
      });
      expect(run.exitCode, `D33: an unrecoverable quota refusal on the primary must fall back; stderr: ${run.stderr}`).toBe(0);
      expect(run.transcript).toContain("Recovered after a quota refusal.");
      const switches = fallbackEvents(run);
      expect(switches.length).toBe(1);
      expect(switches[0].reason, "D33: the quota reason is carried through").toBe("insufficient_credits");
      const journal = await fixture.server.journal();
      expect(journal.requests.length).toBe(2);
      expect(journal.requests[1].body.model).toBe("alt-model");
    });
  });

  it("an exhausted chain ends as provider_limited after one switch", async (ctx) => {
    // Both the primary and the fallback answer 429; the retry budget is 0 (default), so after
    // the single switch no wait is possible and the run must terminate cleanly.
    await withFixture(ctx, "provider-fallback-exhausted", { limits: { provider_retry_budget_ms: 0 } }, async (fixture) => {
      const run = await runPrompt(fixture, "Call the provider and report the answer.", {
        extraArgs: ALT_FLAG,
      });
      expect(run.exitCode, "D33: an exhausted chain must end provider_limited (exit 10)").toBe(10);
      const error = failedError(run);
      expect(error?.code, "D33: the terminal error is provider_limited").toBe("provider_limited");
      expect(fallbackEvents(run).length, "D33: exactly one switch is recorded before the terminal").toBe(1);
      const journal = await fixture.server.journal();
      expect(journal.requests.length, "D33: the primary and the fallback are each tried once").toBe(2);
      expect(journal.requests[0].body.model).toBe("test-model");
      expect(journal.requests[1].body.model).toBe("alt-model");
      const replay = await replayRun(fixture, run.runId ?? "");
      expect(replayText(replay), "D33: replay records the switch and the terminal").toMatch(
        /"kind"\s*:\s*"provider_fallback"/,
      );
      expect(replayText(replay), "D33: replay records provider_limited").toContain("provider_limited");
    });
  });

  it("pricing after a switch uses the fallback model's rates", async (ctx) => {
    // The boot model is priced at 0; the fallback model at 1/2 micros per token. Turn 2 (on the
    // fallback) reports 30 input + 5 output = 40 micros = the cap. If pricing still used the
    // boot model the cost would be 0 and the run would continue.
    const pricing: PricingEntry[] = [
      { provider: "genai", model: PRIMARY_MODEL, input: 0, output: 0 },
      { provider: "genai", model: ALT_MODEL, input: 1_000_000, output: 2_000_000 },
    ];
    await withFixture(ctx, "provider-fallback-cost", { limits: { max_cost_micros: 40 }, pricing }, async (fixture) => {
      const run = await runPrompt(fixture, "Read input.txt and report its contents.", {
        extraArgs: ALT_FLAG,
      });
      expect(run.exitCode, `D33: the switched model's rates must trip the cost cap; stderr: ${run.stderr}`).toBe(9);
      const error = failedError(run);
      expect(error?.code, "D33: a spent cost cap is budget_exceeded").toBe("budget_exceeded");
      expect(error?.detail?.cap).toBe("max_cost_micros");
      expect(error?.detail?.limit).toBe(40);
      expect(error?.detail?.used, "D33: cost must use the fallback model's rates").toBe(40);
      const journal = await fixture.server.journal();
      expect(journal.requests.length, "D33: the failed primary, the fallback tool turn; no third request").toBe(2);
      expect(journal.requests[1].body.model).toBe("alt-model");
    });
  });
});
