//! S8 — provider operational constraints (rate limits, quotas, retry-after).
//!
//! Contract (D23):
//! - a recoverable provider limit (HTTP 429; 402 with a budget reason such as
//!   `in_flight_budget_exhausted`) is a provider state, never `internal`;
//! - with a `provider_retry_budget_ms` host budget the loop waits the provider's `Retry-After`
//!   (delta-seconds) — recording the limit and the wait as a `provider_limited` event and a
//!   session entry — and retries the turn;
//! - an unrecoverable refusal (402 insufficient credits) is not retried and terminates as
//!   `provider_limited` (exit 10);
//! - a required wait larger than the remaining retry budget terminates as `provider_limited`
//!   (exit 10) without sleeping; the budget is shared across the whole run;
//! - the wait is cancellable: `cancel` ends the run at once.

import { describe, expect, it } from "vitest";
import {
  eventKind,
  replayRun,
  runCliFor,
  runPrompt,
  startProviderScenario,
  stopProviderScenario,
  waitForRunId,
  withTestEnv,
  type ProviderFixture,
  type RunObservation,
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

function failedError(run: RunObservation): Record<string, any> | undefined {
  const failed = run.events.find((event) => eventKind(event) === "run_failed");
  return failed?.error as Record<string, any> | undefined;
}

function pauseEvents(run: RunObservation): Array<Record<string, any>> {
  return run.events.filter((event) => eventKind(event) === "provider_limited");
}

providerDescribe("provider operational limits (S8)", () => {
  it("scenario 13: waits out an HTTP 429 using Retry-After and recovers", async (ctx) => {
    await withFixture(ctx, "provider-limit-429", { limits: { provider_retry_budget_ms: 5000 } }, async (fixture) => {
      const run = await runPrompt(fixture, "Call the provider and report the answer.");
      expect(run.exitCode, "scenario 13: a limit inside the retry budget must recover and exit 0").toBe(0);
      expect(run.transcript, "scenario 13: the retried turn's answer must be delivered").toContain("Recovered after the provider limit.");
      expect(run.events.some((event) => eventKind(event) === "run_failed"),
        "scenario 13: a recovered limit must not emit run_failed").toBe(false);

      const pauses = pauseEvents(run);
      expect(pauses.length, "scenario 13: the run must expose the pause as a provider_limited event").toBe(1);
      expect(pauses[0].reason, "scenario 13: the pause must say why (rate limited)").toBe("rate_limited");
      expect(pauses[0].wait_ms, "scenario 13: the pause must record the provider's Retry-After in ms").toBe(1000);

      const journal = await fixture.server.journal();
      expect(journal.requests.length, "scenario 13: the 429 and the retried turn are two provider requests").toBe(2);
      expect(journal.requests[1].at - journal.requests[0].at,
        "scenario 13: the retry must not arrive before the provider's Retry-After has elapsed").toBeGreaterThanOrEqual(900);

      const replay = await replayRun(fixture, run.runId ?? "");
      const replayText = JSON.stringify(replay.json ?? replay.raw);
      expect(replayText, "scenario 13: the session log must record the provider limit").toContain('"kind":"provider_limited"');
      expect(replayText, "scenario 13: the session log must record the wait").toMatch(/"wait_ms"\s*:\s*1000/);
      expect(replayText, "scenario 13: the session log must record the limit's reason").toContain("rate_limited");
    });
  });

  it("scenario 14: waits out an OpenRouter 402 in-flight budget refusal and recovers", async (ctx) => {
    await withFixture(ctx, "provider-limit-402-in-flight", { limits: { provider_retry_budget_ms: 5000 } }, async (fixture) => {
      const run = await runPrompt(fixture, "Call the provider and report the answer.");
      expect(run.exitCode, "scenario 14: a recoverable 402 inside the budget must recover and exit 0").toBe(0);
      expect(run.transcript, "scenario 14: the retried turn's answer must be delivered").toContain("Recovered after the in-flight budget.");
      const pauses = pauseEvents(run);
      expect(pauses.length, "scenario 14: the run must expose the pause as a provider_limited event").toBe(1);
      expect(pauses[0].reason, "scenario 14: the provider's budget reason must be carried, not flattened").toBe("in_flight_budget_exhausted");
      expect(pauses[0].wait_ms, "scenario 14: the wait must honour Retry-After").toBe(1000);
      const journal = await fixture.server.journal();
      expect(journal.requests.length, "scenario 14: the 402 and the retried turn are two provider requests").toBe(2);
      const replay = await replayRun(fixture, run.runId ?? "");
      const replayText = JSON.stringify(replay.json ?? replay.raw);
      expect(replayText, "scenario 14: the session log must record the provider limit").toContain('"kind":"provider_limited"');
      expect(replayText, "scenario 14: the session log must record the provider's reason").toContain("in_flight_budget_exhausted");
    });
  });

  it("scenario 15: a 402 for insufficient credits is not retried and fails as provider_limited (exit 10)", async (ctx) => {
    await withFixture(ctx, "provider-limit-terminal", { limits: { provider_retry_budget_ms: 60000 } }, async (fixture) => {
      const run = await runPrompt(fixture, "Call the provider and report the answer.");
      expect(run.exitCode, "scenario 15: an unrecoverable provider refusal must exit 10, not 1").toBe(10);
      expect(pauseEvents(run).length, "scenario 15: an unrecoverable refusal must not emit a pause").toBe(0);
      const error = failedError(run);
      expect(error?.code, "scenario 15: the terminal error must be provider_limited, never internal").toBe("provider_limited");
      expect(error?.detail?.reason, "scenario 15: the terminal error must say why").toBe("insufficient_credits");
      expect(JSON.stringify(run.raw), "scenario 15: provider_limited must never be reported as internal").not.toContain('"code":"internal"');
      expect((await fixture.server.journal()).requests.length,
        "scenario 15: an unrecoverable refusal must not be retried").toBe(1);
      const replay = await replayRun(fixture, run.runId ?? "");
      expect(JSON.stringify(replay.json ?? replay.raw), "scenario 15: the session log must record the provider_limited outcome").toContain("provider_limited");
    });
  });

  it("scenario 16: a wait larger than the retry budget terminates without retrying", async (ctx) => {
    await withFixture(ctx, "provider-limit-budget", { limits: { provider_retry_budget_ms: 1000 } }, async (fixture) => {
      const run = await runPrompt(fixture, "Call the provider and report the answer.");
      expect(run.exitCode, "scenario 16: an exhausted retry budget must terminate as provider_limited (exit 10)").toBe(10);
      expect(pauseEvents(run).length, "scenario 16: a wait that cannot be honoured must not emit a pause").toBe(0);
      const error = failedError(run);
      expect(error?.code, "scenario 16: the terminal error must be provider_limited").toBe("provider_limited");
      expect(error?.detail?.reason, "scenario 16: the terminal error must carry the limit's reason").toBe("rate_limited");
      expect(error?.detail?.required_wait_ms, "scenario 16: the terminal error must record the wait the provider required").toBe(5000);
      expect(error?.detail?.retry_budget_ms, "scenario 16: the terminal error must record the configured budget").toBe(1000);
      expect((await fixture.server.journal()).requests.length,
        "scenario 16: the provider must not be called again once the wait exceeds the budget").toBe(1);
    });
  });

  it("scenario 17: repeated limits share one retry budget and stop when it is exhausted", async (ctx) => {
    await withFixture(ctx, "provider-limit-budget", { limits: { provider_retry_budget_ms: 1500 } }, async (fixture) => {
      const response = await fetch(`http://127.0.0.1:${fixture.server.port}/__scenario`, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({
          turns: [
            { fail: "http_429", retry_after: "1" },
            { fail: "http_429", retry_after: "1" },
            { text: "This answer must not be requested after the retry budget is spent." },
          ],
        }),
      });
      expect(response.ok, "scenario 17: control endpoint must install the two-limit turns").toBe(true);

      const run = await runPrompt(fixture, "Call the provider and report the answer.");
      expect(run.exitCode, "scenario 17: the second wait exceeds the remaining budget and must exit 10").toBe(10);
      expect(pauseEvents(run).length, "scenario 17: only the first wait fit the budget and must be recorded").toBe(1);
      const error = failedError(run);
      expect(error?.code, "scenario 17: the terminal error must be provider_limited").toBe("provider_limited");
      expect(error?.detail?.required_wait_ms, "scenario 17: the terminal error must name the wait the second limit required").toBe(1000);
      expect(error?.detail?.waited_ms, "scenario 17: the terminal error must record what has already been waited").toBe(1000);
      expect(error?.detail?.retry_budget_ms, "scenario 17: the terminal error must record the run's retry budget").toBe(1500);
      expect((await fixture.server.journal()).requests.length,
        "scenario 17: the second limit was inside the turn loop and must not be retried after the budget is gone").toBe(2);
    });
  });

  it("scenario 18: cancelling during a provider wait ends the run at once", async (ctx) => {
    await withFixture(ctx, "provider-limit-budget", { limits: { provider_retry_budget_ms: 60000 } }, async (fixture) => {
      const response = await fetch(`http://127.0.0.1:${fixture.server.port}/__scenario`, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ turns: [{ fail: "http_429", retry_after: "30" }] }),
      });
      expect(response.ok, "scenario 18: control endpoint must install the long Retry-After turn").toBe(true);

      const running = runPrompt(fixture, "Wait out the provider limit and answer.");
      await fixture.server.waitForRequest(0);
      const runId = await waitForRunId(fixture);
      const cancel = await runCliFor(fixture, ["cancel", runId]);
      expect(cancel.exitCode ?? 0, "scenario 18: cancel must be accepted for a run waiting on the provider").toBe(0);
      const run = await running;
      expect(run.events.some((event) => eventKind(event) === "run_cancelled"),
        "scenario 18: a cancelled wait ends as run_cancelled, not as a provider failure").toBe(true);
      expect(run.exitCode, "scenario 18: cancellation during the wait must return exit code 8").toBe(8);
      expect((await fixture.server.journal()).requests.length,
        "scenario 18: the cancelled wait must not send the retried provider request").toBe(1);
    });
  });

  it("scenario 19: a non-limit HTTP failure stays internal (exit 1)", async (ctx) => {
    await withFixture(ctx, "provider-limit-budget", { limits: { provider_retry_budget_ms: 60000 } }, async (fixture) => {
      const response = await fetch(`http://127.0.0.1:${fixture.server.port}/__scenario`, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ turns: [{ fail: "http_500" }] }),
      });
      expect(response.ok, "scenario 19: control endpoint must install the http_500 turn").toBe(true);

      const run = await runPrompt(fixture, "Call the provider and report the answer.");
      expect(run.exitCode, "scenario 19: a provider outage is still internal (exit 1)").toBe(1);
      const error = failedError(run);
      expect(error?.code, "scenario 19: a 500 is not a recoverable limit").toBe("internal");
      expect(pauseEvents(run).length, "scenario 19: a 500 must not be classified as a provider limit pause").toBe(0);
    });
  });
});
