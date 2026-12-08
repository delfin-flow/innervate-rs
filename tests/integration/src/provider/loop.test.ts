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
  check: (fixture: ProviderFixture) => Promise<void>,
): Promise<void> {
  await withTestEnv(async (env: any) => {
    let fixture: ProviderFixture | undefined;
    try {
      fixture = await startProviderScenario(env, scenarioName);
      if (fixture.skipReason) testContext.skip(fixture.skipReason);
      await check(fixture);
    } finally {
      if (fixture) await stopProviderScenario(fixture);
    }
  });
}

providerDescribe("agentic provider loop scenarios 1–4", () => {
  it("scenario 1: reads, feeds the result back, writes the copied bytes, then answers", async (ctx) => {
    await withFixture(ctx, "read-write-answer", async (fixture) => {
      const run = await runPrompt(fixture, "Copy input.txt to output.txt and confirm when done.");
      const output = await readFile(`${fixture.dir}/output.txt`);
      expect(output.equals(Buffer.from("copied")), "scenario 1: output.txt must contain the exact bytes read from input.txt").toBe(true);
      expect(run.transcript, "scenario 1: the third scripted turn must be the final user-facing answer").toContain("done");
      expect(run.exitCode ?? 0, "scenario 1: successful read/write loop must exit zero").toBe(0);

      const journal = await fixture.server.journal();
      expect(journal.requests.length, "scenario 1: read, write, and answer must consume exactly three provider turns").toBe(3);
      expect(messageText(messagesFromRequest(journal, 1)), "scenario 1: turn 2 must receive turn 1's fs.read result").toContain("copied");
      expect(messageText(messagesFromRequest(journal, 2)), "scenario 1: turn 3 must receive turn 2's fs.write result").toContain("output.txt");
      expect(JSON.stringify(journal.requests.map((request) => request.body.messages)),
        "scenario 1: private reasoning must not be sent back to the provider as conversation messages").not.toContain("I need to inspect the input");
      const replay = await replayRun(fixture, run.runId ?? "");
      expect(JSON.stringify(replay.json ?? replay.raw), "scenario 1: replay must include the completed answer in the session log").toContain("done");
    });
  });

  it("scenario 2: keeps reasoning private and dispatches a three-fragment call exactly once", async (ctx) => {
    await withFixture(ctx, "thinking-fragments", async (fixture) => {
      const run = await runPrompt(fixture, "Read fragment-input.txt and report its contents.");
      const allEvents = JSON.stringify(run.events);
      expect(allEvents, "scenario 2: reasoning_content must not be emitted as transcript text").not.toContain("PRIVATE_REASONING_MARKER");
      expect(run.transcript, "scenario 2: reasoning_content must never appear in the user-visible transcript").not.toContain("PRIVATE_REASONING_MARKER");
      expect(run.transcript, "scenario 2: the final scripted answer must be delivered").toContain("expected payload");
      expect(run.events.filter((event) => eventKind(event) === "tool_call_ready").length,
        "scenario 2: three argument fragments must assemble into one ready tool call").toBe(1);

      const journal = await fixture.server.journal();
      expect(JSON.stringify(journal.requests.map((request) => request.body.messages)),
        "scenario 2: private reasoning must not appear in any subsequent provider messages").not.toContain("PRIVATE_REASONING_MARKER");
      expect(journal.requests.length, "scenario 2: the fragmented function call must dispatch once and only once").toBe(2);
      const firstTurnTools = (journal.requests[0].body.tools ?? []) as any[];
      expect(firstTurnTools.length, "scenario 2: the provider request must include the advertised tool catalogue").toBeGreaterThan(0);
      const secondTurnMessages = messageText(messagesFromRequest(journal, 1));
      expect(secondTurnMessages, "scenario 2: the assembled read result must be fed back after fragment accumulation").toContain("fragment payload");
      const serializedEvents = JSON.stringify(run.events);
      expect(serializedEvents, "scenario 2: assembled tool arguments must contain the complete path").toContain("fragment-input.txt");
      const replay = await replayRun(fixture, run.runId ?? "");
      expect(JSON.stringify(replay.json ?? replay.raw), "scenario 2: replay must preserve the tool result and final answer").toContain("expected payload");
    });
  });

  it("scenario 3: starts parallel reads before finishing either and commits results in declaration order", async (ctx) => {
    await withFixture(ctx, "parallel-reads", async (fixture) => {
      const run = await runPrompt(fixture, "Read first.txt and second.txt in parallel.");
      const kinds = run.events.map(eventKind);
      const firstFinished = kinds.indexOf("tool_finished");
      const startedBeforeFinish = kinds.slice(0, firstFinished < 0 ? kinds.length : firstFinished).filter((kind) => kind === "tool_started");
      expect(startedBeforeFinish.length, "scenario 3: both parallel tool_started events must precede the first tool_finished event").toBe(2);

      const journal = await fixture.server.journal();
      expect(journal.requests.length, "scenario 3: parallel read calls must complete in one model turn").toBe(2);
      const nextMessages = messagesFromRequest(journal, 1).filter((message) => message?.role === "tool");
      const committed = messageText(nextMessages);
      expect(committed.indexOf("FIRST_RESULT"), "scenario 3: the first declared read result must be committed first").toBeGreaterThanOrEqual(0);
      expect(committed.indexOf("SECOND_RESULT"), "scenario 3: the second declared read result must be committed").toBeGreaterThan(committed.indexOf("FIRST_RESULT"));
      expect(run.transcript, "scenario 3: the model must answer after both reads").toContain("declared order");
      const replay = await replayRun(fixture, run.runId ?? "");
      expect(JSON.stringify(replay.json ?? replay.raw), "scenario 3: replay must contain the completed parallel-read answer").toContain("declared order");
    });
  });

  it("scenario 4: executes the four-turn read → stat → write → answer chain", async (ctx) => {
    await withFixture(ctx, "multi-turn-chain", async (fixture) => {
      const run = await runPrompt(fixture, "Inspect chain-input.txt, stat it, copy it to chain-output.txt, then summarize.");
      const output = await readFile(`${fixture.dir}/chain-output.txt`, "utf8");
      expect(output, "scenario 4: the third turn must write the expected file contents").toBe("chain payload");
      expect(run.transcript, "scenario 4: turn 4 must be the final answer").toContain("four-turn chain");
      const journal = await fixture.server.journal();
      expect(journal.requests.length, "scenario 4: the loop must consume exactly four scripted turns").toBe(4);
      expect(messageText(messagesFromRequest(journal, 1)), "scenario 4: stat turn must receive the preceding read result").toContain("chain payload");
      expect(messageText(messagesFromRequest(journal, 2)), "scenario 4: write turn must receive the preceding stat result").toContain("chain-input.txt");
      expect(messageText(messagesFromRequest(journal, 3)), "scenario 4: answer turn must receive the preceding write result").toContain("chain-output.txt");
      expect(JSON.stringify(journal.requests.map((request) => request.body.messages)),
        "scenario 4: reasoning from the read turn must not be included in provider messages").not.toContain("Read the input first");
      const replay = await replayRun(fixture, run.runId ?? "");
      expect(JSON.stringify(replay.json ?? replay.raw), "scenario 4: replay must retain the final chain answer").toContain("four-turn chain");
    });
  });
});
