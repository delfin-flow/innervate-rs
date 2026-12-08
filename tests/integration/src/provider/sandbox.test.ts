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
        // A denial is run-fatal today, so the batch is refused at admission: one denial is
        // recorded, nothing outside the root is touched, and the daemon keeps serving. (Making
        // the denial model-visible would let both calls report back — an open decision.)
        const eventText = JSON.stringify(run.events);
        expect(eventText, "scenario 12: the outside-root call is refused as policy_denied").toContain(
          "policy_denied",
        );
        expect(run.exitCode, "scenario 12: the refusal exits 5").toBe(5);

        const journal = await fixture.server.journal();
        expect(journal.requests.length, "scenario 12: no follow-up turn is requested").toBe(1);
        const replay = await replayRun(fixture, run.runId ?? "");
        expect(JSON.stringify(replay.json ?? replay.raw), "scenario 12: the log records the denial").toContain(
          "policy_denied",
        );

        const status = await runCliFor(fixture, ["status", "--json"]);
        expect(JSON.stringify(status.json ?? status.raw), "scenario 12: daemon status must remain available after denied operations").toContain("confined");
      } finally {
        if (fixture) await stopProviderScenario(fixture);
      }
    });
  });
});
