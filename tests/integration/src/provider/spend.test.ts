//! S9 — host-side spend limits (token and price budgets).
//!
//! Contract (D24):
//! - `[limits] max_total_tokens` caps cumulative input + output + reasoning tokens per run;
//! - `[limits] max_cost_micros` caps cumulative cost priced by a host-owned table
//!   `[pricing.<provider>."<model>"]` (integer micro-units per million tokens: input, output,
//!   cache_read, cache_write);
//! - both caps are enforced at the turn boundary against provider-reported usage, before the
//!   next request — a turn in flight may overshoot and the run stops before the request that
//!   would exceed the cap, never mid-stream;
//! - a spent cap ends the run as `budget_exceeded` (exit 9) with detail
//!   `{ cap, limit, used, usage }` and a `spend_limit` session entry carrying the same numbers;
//!   the token cap is reported first when both are exceeded;
//! - a set cap with unreported (or incomplete) usage fails closed as `budget_unenforceable`
//!   (exit 9, detail `{ reason: "usage_unreported", cap }`), never silently passing;
//! - a cost cap with a model (boot or `[[expert]]`) that has no price entry refuses startup
//!   (config error, exit 3).

import path from "node:path";
import { describe, expect, it } from "vitest";
import { runCli, writeConfig, writePolicy } from "../helpers";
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

/** 1 micro per input token, 2 micros per output token — exact in micro-units, no rounding. */
const PRICING: PricingEntry[] = [
  { provider: "genai", model: "openai::test-model", input: 1_000_000, output: 2_000_000 },
];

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

function replayText(replay: { json?: unknown; raw: { stdout: string } }): string {
  return JSON.stringify(replay.json ?? replay.raw);
}

providerDescribe("host-side spend limits (S9)", () => {
  it("scenario 20: the token cap stops the run before the next request, counting reasoning tokens", async (ctx) => {
    // 60 input + 10 output + 5 reasoning = 75; a cap of 72 only trips if reasoning is counted.
    await withFixture(ctx, "spend-token-cap", { limits: { max_total_tokens: 72 } }, async (fixture) => {
      const run = await runPrompt(fixture, "Read input.txt and report its contents.");
      expect(run.exitCode, "scenario 20: a spent token cap must exit 9 (budget_exceeded)").toBe(9);
      const error = failedError(run);
      expect(error?.code, "scenario 20: a spent cap is budget_exceeded").toBe("budget_exceeded");
      expect(error?.detail?.cap, "scenario 20: the terminal error must name the cap that was hit").toBe("max_total_tokens");
      expect(error?.detail?.limit, "scenario 20: the terminal error must record the configured cap").toBe(72);
      expect(error?.detail?.used, "scenario 20: the terminal error must record the usage against the cap").toBe(75);
      expect(error?.detail?.usage?.input_tokens, "scenario 20: the run's input usage totals must be recorded").toBe(60);
      expect(error?.detail?.usage?.output_tokens, "scenario 20: the run's output usage totals must be recorded").toBe(10);
      expect(error?.detail?.usage?.reasoning_tokens, "scenario 20: the run's reasoning usage totals must be recorded").toBe(5);
      expect((await fixture.server.journal()).requests.length,
        "scenario 20: no provider request may be issued once the cap is reached").toBe(1);

      const replay = await replayRun(fixture, run.runId ?? "");
      const text = replayText(replay);
      expect(text, "scenario 20: the session log must record the spent cap").toMatch(/"kind"\s*:\s*"spend_limit"/);
      expect(text, "scenario 20: the session entry must name the cap").toContain("max_total_tokens");
      expect(text, "scenario 20: the session entry must record the cap value").toMatch(/"limit"\s*:\s*72/);
      expect(text, "scenario 20: the session entry must record the usage against the cap").toMatch(/"used"\s*:\s*75/);
      expect(text, "scenario 20: the session log must record the budget_exceeded outcome").toContain("budget_exceeded");
    });
  });

  it("scenario 21: the token cap accumulates across turns", async (ctx) => {
    // turn 1: 20 + 10 = 30 (under the cap of 60); turn 2: +20 +10 +5 = 65 (over).
    await withFixture(ctx, "spend-token-cap-multi", { limits: { max_total_tokens: 60 } }, async (fixture) => {
      const run = await runPrompt(fixture, "Read input.txt twice and then answer.");
      expect(run.exitCode, "scenario 21: the cumulative token cap must exit 9 once two turns cross it").toBe(9);
      const error = failedError(run);
      expect(error?.code, "scenario 21: the terminal error is budget_exceeded").toBe("budget_exceeded");
      expect(error?.detail?.cap, "scenario 21: the cap hit is max_total_tokens").toBe("max_total_tokens");
      expect(error?.detail?.used, "scenario 21: the used count must sum both turns").toBe(65);
      expect(error?.detail?.usage?.input_tokens, "scenario 21: the usage totals must sum both turns' input").toBe(40);
      expect(error?.detail?.usage?.output_tokens, "scenario 21: the usage totals must sum both turns' output").toBe(20);
      expect(error?.detail?.usage?.reasoning_tokens, "scenario 21: the usage totals must sum reported reasoning").toBe(5);
      expect((await fixture.server.journal()).requests.length,
        "scenario 21: two turns were under the cap; the third request must not be issued").toBe(2);
    });
  });

  it("scenario 22: the cost cap stops the run using the host-owned price table", async (ctx) => {
    // 30 input x 1 micro + 5 output x 2 micros = 40 micros, exactly the cap.
    await withFixture(ctx, "spend-cost-cap", { limits: { max_cost_micros: 40 }, pricing: PRICING }, async (fixture) => {
      const run = await runPrompt(fixture, "Read input.txt and report its contents.");
      expect(run.exitCode, "scenario 22: a spent cost cap must exit 9").toBe(9);
      const error = failedError(run);
      expect(error?.code, "scenario 22: a spent cost cap is budget_exceeded").toBe("budget_exceeded");
      expect(error?.detail?.cap, "scenario 22: the cap hit is max_cost_micros").toBe("max_cost_micros");
      expect(error?.detail?.limit, "scenario 22: the terminal error must record the configured cost cap").toBe(40);
      expect(error?.detail?.used, "scenario 22: the cost must be computed from the host price table").toBe(40);
      expect(error?.detail?.usage?.input_tokens, "scenario 22: the run's input usage totals must be recorded").toBe(30);
      expect(error?.detail?.usage?.output_tokens, "scenario 22: the run's output usage totals must be recorded").toBe(5);
      expect((await fixture.server.journal()).requests.length,
        "scenario 22: no further request may be issued once the cost cap is reached").toBe(1);

      const replay = await replayRun(fixture, run.runId ?? "");
      const text = replayText(replay);
      expect(text, "scenario 22: the session log must record the spent cost cap").toMatch(/"kind"\s*:\s*"spend_limit"/);
      expect(text, "scenario 22: the session entry must name the cost cap").toContain("max_cost_micros");
      expect(text, "scenario 22: the session entry must record the cap value").toMatch(/"limit"\s*:\s*40/);
      expect(text, "scenario 22: the session entry must record the computed cost").toMatch(/"used"\s*:\s*40/);
    });
  });

  it("scenario 23: a run whose cost stays inside the cap finishes normally", async (ctx) => {
    // turn 1 = 40 micros; turn 2 = 5 x 1 + 2 x 2 = 9 micros; total 49 < 100.
    await withFixture(ctx, "spend-cost-cap", { limits: { max_cost_micros: 100 }, pricing: PRICING }, async (fixture) => {
      const run = await runPrompt(fixture, "Read input.txt and report its contents.");
      expect(run.exitCode, "scenario 23: staying inside the cost cap must exit 0").toBe(0);
      expect(run.transcript, "scenario 23: the final answer turn must be delivered").toContain("Finished inside the cost cap.");
      expect((await fixture.server.journal()).requests.length, "scenario 23: both scripted turns must run").toBe(2);
      const finished = run.events.find((event) => eventKind(event) === "run_finished");
      let usage: any;
      const walk = (node: any): void => {
        if (!node || typeof node !== "object") return;
        if (node.usage && typeof node.usage === "object" && !Array.isArray(node.usage)) usage = node.usage;
        for (const child of Object.values(node)) walk(child);
      };
      walk(finished);
      expect(usage?.input_tokens, "scenario 23: the finished run must carry the summed input totals").toBe(35);
      expect(usage?.output_tokens, "scenario 23: the finished run must carry the summed output totals").toBe(7);
      const replay = await replayRun(fixture, run.runId ?? "");
      expect(replayText(replay), "scenario 23: no spend_limit entry is recorded when the cap is not reached").not.toContain("spend_limit");
    });
  });

  it("scenario 24: cache-read tokens are priced by their own rate", async (ctx) => {
    // 20 x 1 + 4 x 2 + ceil(10 x 0.5) = 20 + 8 + 5 = 33 micros, exactly the cap.
    const pricing: PricingEntry[] = [
      { provider: "genai", model: "openai::test-model", input: 1_000_000, output: 2_000_000, cache_read: 500_000 },
    ];
    await withFixture(ctx, "spend-cache-cost", { limits: { max_cost_micros: 33 }, pricing }, async (fixture) => {
      const run = await runPrompt(fixture, "Read input.txt and report its contents.");
      expect(run.exitCode, "scenario 24: the cache-priced cost cap must exit 9").toBe(9);
      const error = failedError(run);
      expect(error?.detail?.cap, "scenario 24: the cap hit is max_cost_micros").toBe("max_cost_micros");
      expect(error?.detail?.used, "scenario 24: cache-read tokens must be priced at the cache_read rate").toBe(33);
      expect((await fixture.server.journal()).requests.length,
        "scenario 24: no further request may be issued once the cost cap is reached").toBe(1);
    });
  });

  it("scenario 25: missing usage under a set cap fails closed as budget_unenforceable", async (ctx) => {
    await withFixture(ctx, "spend-usage-missing", { limits: { max_total_tokens: 1000 } }, async (fixture) => {
      const run = await runPrompt(fixture, "Read input.txt and report its contents.");
      expect(run.exitCode, "scenario 25: an unenforceable cap must exit 9, not pass silently").toBe(9);
      const error = failedError(run);
      expect(error?.code, "scenario 25: missing usage must be budget_unenforceable, never internal").toBe("budget_unenforceable");
      expect(error?.detail?.reason, "scenario 25: the detail must say the usage was unreported").toBe("usage_unreported");
      expect(error?.detail?.cap, "scenario 25: the detail must name the unenforceable cap").toBe("max_total_tokens");
      expect(error?.detail?.limit, "scenario 25: the detail must record the configured cap").toBe(1000);
      expect((await fixture.server.journal()).requests.length,
        "scenario 25: no further request may be issued after unreported usage").toBe(1);
      const replay = await replayRun(fixture, run.runId ?? "");
      expect(replayText(replay), "scenario 25: the session log must record the budget_unenforceable outcome").toContain("budget_unenforceable");
    });
  });

  it("scenario 26: incomplete usage under a set cap fails closed as budget_unenforceable", async (ctx) => {
    // Only input_tokens is reported; the output counter is missing (None, not zero).
    await withFixture(ctx, "spend-usage-partial", { limits: { max_total_tokens: 1000 } }, async (fixture) => {
      const run = await runPrompt(fixture, "Read input.txt and report its contents.");
      expect(run.exitCode, "scenario 26: incomplete usage cannot enforce a token cap and must exit 9").toBe(9);
      const error = failedError(run);
      expect(error?.code, "scenario 26: incomplete usage must be budget_unenforceable").toBe("budget_unenforceable");
      expect(error?.detail?.reason, "scenario 26: the detail must say the usage was unreported").toBe("usage_unreported");
      expect(error?.detail?.cap, "scenario 26: the detail must name the cap").toBe("max_total_tokens");
      expect((await fixture.server.journal()).requests.length,
        "scenario 26: no further request may be issued after incomplete usage").toBe(1);
    });
  });

  it("scenario 27: a priced cache rate with an unreported cache counter fails closed", async (ctx) => {
    // The scenario reports input/output only; cache_read has a non-zero rate, so its counter is required.
    const pricing: PricingEntry[] = [
      { provider: "genai", model: "openai::test-model", input: 1_000_000, output: 2_000_000, cache_read: 500_000 },
    ];
    await withFixture(ctx, "spend-cost-cap", { limits: { max_cost_micros: 10000 }, pricing }, async (fixture) => {
      const run = await runPrompt(fixture, "Read input.txt and report its contents.");
      expect(run.exitCode, "scenario 27: an unpriced counter under a cost cap must exit 9").toBe(9);
      const error = failedError(run);
      expect(error?.code, "scenario 27: the error is budget_unenforceable").toBe("budget_unenforceable");
      expect(error?.detail?.reason, "scenario 27: the detail must say the usage was unreported").toBe("usage_unreported");
      expect(error?.detail?.cap, "scenario 27: the detail must name the cost cap").toBe("max_cost_micros");
      expect((await fixture.server.journal()).requests.length,
        "scenario 27: no further request may be issued without the priced counter").toBe(1);
    });
  });

  it("scenario 28: the token cap is reported first when both caps are exceeded", async (ctx) => {
    await withFixture(ctx, "spend-cost-cap", {
      limits: { max_total_tokens: 10, max_cost_micros: 1 },
      pricing: PRICING,
    }, async (fixture) => {
      const run = await runPrompt(fixture, "Read input.txt and report its contents.");
      expect(run.exitCode, "scenario 28: both caps exceeded still exits 9").toBe(9);
      const error = failedError(run);
      expect(error?.code, "scenario 28: the terminal error is budget_exceeded").toBe("budget_exceeded");
      expect(error?.detail?.cap, "scenario 28: the token cap is named when both are exceeded").toBe("max_total_tokens");
    });
  });

  it("scenario 29a: a cost cap with no price for the boot model refuses startup (exit 3)", async () => {
    await withTestEnv(async (env) => {
      const refusal = await startRefusal(env, [
        "[limits]",
        "max_cost_micros = 100",
      ]);
      expect(refusal.status, "scenario 29a: a cost cap without a price table is a configuration error").toBe(3);
      expect(refusal.stderr, "scenario 29a: the diagnostic must name the pricing gap").toMatch(/pricing|price/i);
      expect(refusal.stderr, "scenario 29a: the diagnostic must name the unpriced model").toContain("openai::test-model");
    });
  });

  it("scenario 29b: a cost cap with an unpriced expert model refuses startup (exit 3)", async () => {
    await withTestEnv(async (env) => {
      const refusal = await startRefusal(env, [
        "[limits]",
        "max_cost_micros = 100",
        "",
        "[pricing.\"genai\".\"openai::test-model\"]",
        "input = 1000000",
        "output = 2000000",
        "",
        "[[expert]]",
        'name = "review"',
        'charter = "Review a patch"',
        'not_for = "anything else"',
        'system_prompt = "You review code."',
        'provider = "genai"',
        'model = "openai::cheap-model"',
      ]);
      expect(refusal.status, "scenario 29b: an unpriced expert model under a cost cap is a configuration error").toBe(3);
      expect(refusal.stderr, "scenario 29b: the diagnostic must name the pricing gap").toMatch(/pricing|price/i);
      expect(refusal.stderr, "scenario 29b: the diagnostic must name the unpriced expert model").toContain("openai::cheap-model");
    });
  });
});

/** Write a sandboxed genai config from explicit lines and run `start` once (expects a refusal). */
async function startRefusal(
  env: { dir: string; env: Record<string, string> },
  lines: string[],
): Promise<{ status: number | null; stdout: string; stderr: string }> {
  const policy = await writePolicy(
    env.dir,
    [`allowed_roots = [${JSON.stringify(env.dir)}]`, "allowed_tools = []"].join("\n"),
  );
  const config = await writeConfig(
    env.dir,
    [
      'provider = "genai"',
      'provider_model_id = "openai::test-model"',
      'provider_base_url = "http://127.0.0.1:9/v1/"',
      `policy_profile_path = ${JSON.stringify(policy)}`,
      'confinement = "off"',
      "",
      ...lines,
    ].join("\n"),
  );
  return runCli(["start", "--config", config], {
    env: {
      ...env.env,
      INNERVATE_PROVIDER_KEY: "integration-test-dummy-key",
      HOME: path.join(env.dir, ".home"),
      XDG_CONFIG_HOME: path.join(env.dir, ".config"),
      TMPDIR: path.join(env.dir, ".tmp"),
    },
    timeoutMs: 5_000,
  });
}
