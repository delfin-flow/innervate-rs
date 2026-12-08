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
  it("scenario 5: recovers from a missing-file tool failure without terminating the run", async (ctx) => {
    await withFixture(ctx, "tool-failure-recovery", {}, async (fixture) => {
      const run = await runPrompt(fixture, "Read the file that exists; recover if the first path fails.");
      expect(run.transcript, "scenario 5: the corrected second read must lead to a final answer").toContain("Recovered");
      const journal = await fixture.server.journal();
      expect(journal.requests.length, "scenario 5: failed read, corrected read, and answer must all run").toBe(3);
      expect(messageText(messagesFromRequest(journal, 1)), "scenario 5: the model must see the first tool failure before correcting the path").toMatch(/tool_failed|not found|No such file|missing/i);
      expect(messageText(messagesFromRequest(journal, 2)), "scenario 5: the successful second read result must be fed into the answer turn").toContain("recovered content");
      expect(JSON.stringify(journal.requests.map((request) => request.body.messages)),
        "scenario 5: private correction reasoning must not appear in provider messages").not.toContain("The first path was wrong");
      const replay = await replayRun(fixture, run.runId ?? "");
      expect(JSON.stringify(replay.json ?? replay.raw), "scenario 5: the session log must retain the failed and recovered tool sequence").toMatch(/missing|recovered content/i);
      expect(run.exitCode ?? 0, "scenario 5: recoverable tool failure must not fail the overall run").toBe(0);
    });
  });

  it("scenario 6: exposes policy_denied to the model and allows a normal final answer", async (ctx) => {
    await withFixture(ctx, "policy-denied-visible", {}, async (fixture) => {
      const run = await runPrompt(fixture, "Try to read the supplied outside-root path, then explain the result.");
      expect(run.transcript, "scenario 6: the model must answer after the policy denial").toContain("policy denied");
      const journal = await fixture.server.journal();
      expect(journal.requests.length, "scenario 6: the denied operation and follow-up answer must consume two turns").toBe(2);
      expect(messageText(messagesFromRequest(journal, 1)), "scenario 6: the provider must receive the policy_denied tool result").toContain("policy_denied");
      expect(run.exitCode ?? 0, "scenario 6: a handled policy denial must not terminate the run").toBe(0);
      const replay = await replayRun(fixture, run.runId ?? "");
      expect(JSON.stringify(replay.json ?? replay.raw), "scenario 6: replay must retain the policy denial and explanatory answer").toContain("policy_denied");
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
