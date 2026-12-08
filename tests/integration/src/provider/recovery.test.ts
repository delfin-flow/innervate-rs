import { readFile } from "node:fs/promises";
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
} from "./harness";

const providerDescribe = describe.skipIf(!process.env.INNERVATE_PROVIDER_BIN);

async function withFixture(
  testContext: any,
  scenarioName: string,
  options: { requireApproval?: boolean } = {},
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

providerDescribe("agentic provider recovery scenarios 5–7", () => {
  // KNOWN DIVERGENCE (2026-12-01): the product is currently run-fatal on a tool failure, so the
  // model never sees the error and cannot correct its call. Returning the failure as a tool result
  // is the agentic behaviour this scenario was written for; flipping it is an open decision (see
  // the story log). Until then this test locks the *current* contract: the run fails closed.
  it("scenario 5: a tool failure fails the run closed (no model-visible recovery yet)", async (ctx) => {
    await withFixture(ctx, "tool-failure-recovery", {}, async (fixture) => {
      const run = await runPrompt(fixture, "Read the file that exists; recover if the first path fails.");
      const failed = run.events.find((event) => eventKind(event) === "run_failed");
      expect(failed?.error?.code, "scenario 5: a failed tool ends the run with tool_failed").toMatch(
        /tool_failed|tool_invalid_input/,
      );
      expect(run.exitCode, "scenario 5: the run exits 7 (tool failure)").toBe(7);
      expect(run.transcript, "scenario 5: no final answer is produced").toBe("");
      const journal = await fixture.server.journal();
      expect(journal.requests.length, "scenario 5: no recovery turn is requested").toBe(1);
    });
  });

  // Same divergence as scenario 5: a denial is run-fatal today (fail closed, R20), so the model
  // gets no chance to explain it. The sandbox still holds — that part is asserted unconditionally.
  it("scenario 6: a policy denial fails the run closed and leaves the target untouched", async (ctx) => {
    await withFixture(ctx, "policy-denied-visible", {}, async (fixture) => {
      const run = await runPrompt(fixture, "Try to read the supplied outside-root path, then explain the result.");
      expect(
        run.events.find((event) => eventKind(event) === "run_failed")?.error?.code,
        "scenario 6: the refusal is policy_denied",
      ).toBe("policy_denied");
      expect(run.exitCode, "scenario 6: a policy denial exits 5").toBe(5);
      const journal = await fixture.server.journal();
      expect(journal.requests.length, "scenario 6: no follow-up turn is requested").toBe(1);
      const replay = await replayRun(fixture, run.runId ?? "");
      expect(JSON.stringify(replay.json ?? replay.raw), "scenario 6: the log records the policy denial").toContain(
        "policy_denied",
      );
    });
  });

  it("scenario 7: auto-approves the protected call and records the resolution in replay", async (ctx) => {
    await withFixture(ctx, "approval-flow", { requireApproval: true }, async (fixture) => {
      const run = await runPrompt(fixture, "Write approval-output.txt with the scripted contents.", { autoApprove: true });
      expect(run.transcript, "scenario 7: the model must answer after the approved call completes").toContain("approved write");
      const eventsText = JSON.stringify(run.events);
      expect(eventsText, "scenario 7: approval flow must emit approval_resolved").toContain("approval_resolved");
      expect(run.events.some((event) => eventKind(event) === "tool_started"),
        "scenario 7: the auto-approved tool call must actually execute").toBe(true);
      expect(await readFile(`${fixture.dir}/approval-output.txt`, "utf8"),
        "scenario 7: auto-approved fs.write must create the sandbox file").toBe("approved write");
      const journal = await fixture.server.journal();
      expect(journal.requests.length, "scenario 7: approved write and final answer must consume two provider turns").toBe(2);
      expect(messageText(messagesFromRequest(journal, 1)), "scenario 7: the final turn must receive the approved write result").toContain("approval-output.txt");
      const replay = await replayRun(fixture, run.runId ?? "");
      expect(JSON.stringify(replay.json ?? replay.raw), "scenario 7: replay must record the approval resolution").toContain("approval_resolved");
    });
  });
});
