//! S11 — R25 run-level byte budgets (`max_bytes_in` / `max_bytes_out`).
//!
//! Contract:
//! - `max_bytes_out` caps the cumulative UTF-8 byte length of the model's emitted text deltas
//!   plus tool-argument JSON;
//! - `max_bytes_in` caps the cumulative byte length of the serialised request messages sent to
//!   the provider (the accumulated messages grow every turn);
//! - both caps are enforced at the turn boundary, before the next provider request: a spent cap
//!   ends the run as `budget_exceeded` (exit 9) with detail
//!   `{ cap: "max_bytes_in" | "max_bytes_out", limit, used }`, records a `spend_limit` session
//!   entry, and issues no further provider request.

import { describe, expect, it } from "vitest";
import {
  eventKind,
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

providerDescribe("run-level byte budgets (S11/R25)", () => {
  it("max_bytes_out counts the single turn's text deltas and tool-argument JSON exactly", async (ctx) => {
    const text = "Read it.";
    const argumentsJson = JSON.stringify({ path: "input.txt" });
    const expectedUsed =
      Buffer.byteLength(text, "utf8") + Buffer.byteLength(argumentsJson, "utf8");

    await withFixture(ctx, "bytes-out-single", { limits: { max_bytes_out: 20 } }, async (fixture) => {
      const run = await runPrompt(fixture, "Read input.txt and report its contents.");
      expect(run.exitCode, "a spent max_bytes_out cap must exit 9 (budget_exceeded)").toBe(9);
      const error = failedError(run);
      expect(error?.code, "a spent byte cap is budget_exceeded").toBe("budget_exceeded");
      expect(error?.detail?.cap, "the terminal error must name max_bytes_out").toBe("max_bytes_out");
      expect(error?.detail?.limit, "the terminal error must record the configured cap").toBe(20);
      expect(
        error?.detail?.used,
        "a single deterministic turn's used count must equal its text-plus-tool-argument byte length",
      ).toBe(expectedUsed);
      expect(
        (await fixture.server.journal()).requests.length,
        "no provider request may be issued once the byte-out cap is reached",
      ).toBe(1);

      const replay = await replayRun(fixture, run.runId ?? "");
      const textOut = replayText(replay);
      expect(textOut, "the session log must record the spent byte cap").toMatch(
        /"kind"\s*:\s*"spend_limit"/,
      );
      expect(textOut, "the session entry must name max_bytes_out").toContain("max_bytes_out");
      expect(textOut, "the session entry must record the cap value").toMatch(/"limit"\s*:\s*20/);
      expect(textOut, "the session entry must record the byte count against the cap").toMatch(
        new RegExp(`"used"\\s*:\\s*${expectedUsed}`),
      );
      expect(textOut, "the session log must record the budget_exceeded outcome").toContain(
        "budget_exceeded",
      );
    });
  });

  it("max_bytes_out accumulates across turns and stops before the next request", async (ctx) => {
    await withFixture(ctx, "bytes-out-multi", { limits: { max_bytes_out: 40 } }, async (fixture) => {
      const run = await runPrompt(fixture, "Read input.txt twice and then answer.");
      expect(run.exitCode, "the cumulative byte-out cap must exit 9 once two turns cross it").toBe(9);
      const error = failedError(run);
      expect(error?.code, "the terminal error is budget_exceeded").toBe("budget_exceeded");
      expect(error?.detail?.cap, "the cap hit is max_bytes_out").toBe("max_bytes_out");
      expect(error?.detail?.limit, "the terminal error must record the configured cap").toBe(40);
      expect(error?.detail?.used, "the terminal error must record at least the cap in bytes").toBeGreaterThanOrEqual(40);
      expect(
        (await fixture.server.journal()).requests.length,
        "two turns were under the cap; the third request must not be issued",
      ).toBe(2);

      const replay = await replayRun(fixture, run.runId ?? "");
      const textOut = replayText(replay);
      expect(textOut, "the session log must record the spent byte-out cap").toMatch(
        /"kind"\s*:\s*"spend_limit"/,
      );
      expect(textOut, "the session entry must name max_bytes_out").toContain("max_bytes_out");
      expect(textOut, "the session log must record the budget_exceeded outcome").toContain(
        "budget_exceeded",
      );
    });
  });

  it("max_bytes_in accumulates serialised request messages and stops before the next request", async (ctx) => {
    await withFixture(ctx, "bytes-in-cap", { limits: { max_bytes_in: 400 } }, async (fixture) => {
      const run = await runPrompt(fixture, "Write the file.");
      expect(run.exitCode, "the cumulative byte-in cap must exit 9").toBe(9);
      const error = failedError(run);
      expect(error?.code, "the terminal error is budget_exceeded").toBe("budget_exceeded");
      expect(error?.detail?.cap, "the cap hit is max_bytes_in").toBe("max_bytes_in");
      expect(error?.detail?.limit, "the terminal error must record the configured cap").toBe(400);
      expect(error?.detail?.used, "the terminal error must record at least the cap in bytes").toBeGreaterThanOrEqual(400);

      const journal = await fixture.server.journal();
      expect(
        journal.requests.length,
        "the accumulated request bytes cross the cap after turn two, before the third request",
      ).toBe(2);
      const messageBytes = journal.requests.map((request) =>
        Buffer.byteLength(JSON.stringify(request.body.messages ?? []), "utf8"),
      );
      expect(
        messageBytes[1],
        "the serialised request messages must grow on the second turn",
      ).toBeGreaterThan(messageBytes[0]);

      const replay = await replayRun(fixture, run.runId ?? "");
      const textOut = replayText(replay);
      expect(textOut, "the session log must record the spent byte-in cap").toMatch(
        /"kind"\s*:\s*"spend_limit"/,
      );
      expect(textOut, "the session entry must name max_bytes_in").toContain("max_bytes_in");
      expect(textOut, "the session log must record the budget_exceeded outcome").toContain(
        "budget_exceeded",
      );
    });
  });
});
