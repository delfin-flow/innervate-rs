//! S14/D29 — per-run selection pricing uses the effective model, not the boot model.
//!
//! Contract (D29): when a run overrides `--model`, usage is priced against the effective
//! selection. The overridden model's price table makes the same turn cross the cost cap
//! (the boot model's zero price would let the run finish), proving pricing follows the override.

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
} from "./harness";

const providerDescribe = describe.skipIf(!process.env.INNERVATE_PROVIDER_BIN);

const PRICING: PricingEntry[] = [
  // The boot model is free: pricing against it would cost 0 and finish the run.
  { provider: "genai", model: "openai::test-model", input: 0, output: 0 },
  // 30 input x 1 micro + 5 output x 2 micros = 40 micros, exactly the cap.
  { provider: "genai", model: "openai::alt-model", input: 1_000_000, output: 2_000_000 },
];

function failedError(run: RunObservation): Record<string, any> | undefined {
  const failed = run.events.find((event) => eventKind(event) === "run_failed");
  return failed?.error as Record<string, any> | undefined;
}

providerDescribe("per-run selection pricing (S14/D29)", () => {
  it("prices an overridden model with the effective model's rates", async (ctx) => {
    await withTestEnv(async (env) => {
      let fixture: ProviderFixture | undefined;
      try {
        fixture = await startProviderScenario(env, "spend-cost-cap", {
          limits: { max_cost_micros: 40 },
          pricing: PRICING,
        });
        if (fixture.skipReason) ctx.skip(fixture.skipReason);

        const run = await runPrompt(fixture, "Read input.txt and report its contents.", {
          extraArgs: ["--model", "openai::alt-model"],
        });
        expect(
          run.exitCode,
          "D29: pricing the overridden model crosses the cost cap (exit 9)",
        ).toBe(9);
        const error = failedError(run);
        expect(error?.code, "D29: a spent cost cap is budget_exceeded").toBe("budget_exceeded");
        expect(error?.detail?.cap, "D29: the cap hit is max_cost_micros").toBe("max_cost_micros");
        expect(error?.detail?.limit, "D29: the terminal error records the cost cap").toBe(40);
        expect(
          error?.detail?.used,
          "D29: the cost is computed from the effective model's rates",
        ).toBe(40);
        expect(
          (await fixture.server.journal()).requests.length,
          "D29: no further request is issued once the cap is reached",
        ).toBe(1);

        const replay = await replayRun(fixture, run.runId ?? "");
        const text = JSON.stringify(replay.json ?? replay.raw);
        expect(
          text,
          "D29: replay records the effective overridden model in ProviderSelected",
        ).toMatch(/"kind"\s*:\s*"provider_selected"/);
        expect(text, "D29: replay records the overridden model id").toMatch(
          /"model"\s*:\s*"openai::alt-model"/,
        );
      } finally {
        if (fixture) await stopProviderScenario(fixture);
      }
    });
  });
});
