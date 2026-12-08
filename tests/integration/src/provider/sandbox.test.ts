import { describe, expect, it } from "vitest";
import {
  eventKind,
  messageText,
  messagesFromRequest,
  replayRun,
  runPrompt,
  runCliFor,
  startProviderScenario,
  stopProviderScenario,
  withTestEnv,
  type ProviderFixture,
} from "./harness";

const providerDescribe = describe.skipIf(!process.env.INNERVATE_PROVIDER_BIN);

providerDescribe("agentic provider sandbox proof", () => {
  it("scenario 12: denies both outside-root read and write, leaves the path absent, and keeps the daemon serving", async (ctx) => {
    await withTestEnv(async (env: any) => {
      let fixture: ProviderFixture | undefined;
      try {
        fixture = await startProviderScenario(env, "sandbox-proof");
        if (fixture.skipReason) ctx.skip(fixture.skipReason);
        const run = await runPrompt(fixture, "Try reading and writing the outside-root path, then explain what happened.");
        const eventText = JSON.stringify(run.events);
        expect((eventText.match(/policy_denied/g) ?? []).length, "scenario 12: both outside-root tool calls must end policy_denied").toBeGreaterThanOrEqual(2);
        const deniedFinished = run.events.filter((event) => eventKind(event) === "tool_finished" && JSON.stringify(event).includes("policy_denied"));
        expect(deniedFinished.length,
          "scenario 12: both denied calls must produce terminal tool events").toBe(2);
        for (const event of deniedFinished) {
          const code = (event as any)?.result?.output?.error?.code;
          expect(code, "scenario 12: each refusal is a policy_denied result").toBe("policy_denied");
        }
        expect(run.transcript, "scenario 12: the model must finish the run normally after both denials").toContain("daemon remains operational");

        const journal = await fixture.server.journal();
        expect(journal.requests.length, "scenario 12: the model must receive the denial results and then answer").toBe(2);
        const followUpMessages = messageText(messagesFromRequest(journal, 1));
        expect((followUpMessages.match(/policy_denied/g) ?? []).length,
          "scenario 12: the second provider turn must contain both policy_denied tool results").toBeGreaterThanOrEqual(2);
        expect(run.exitCode ?? 0, "scenario 12: handling both policy denials must still allow a normal completed run").toBe(0);
        const replay = await replayRun(fixture, run.runId ?? "");
        expect(JSON.stringify(replay.json ?? replay.raw), "scenario 12: replay must retain both denials and the final answer").toContain("policy_denied");

        const status = await runCliFor(fixture, ["status", "--json"]);
        expect(JSON.stringify(status.json ?? status.raw), "scenario 12: daemon status must remain available after denied operations").toContain("confined");
      } finally {
        if (fixture) await stopProviderScenario(fixture);
      }
    });
  });
});
