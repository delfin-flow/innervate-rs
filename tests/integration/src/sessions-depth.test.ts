import { appendFile, readFile, readdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { describe, expect, it } from "vitest";
import { runCli, startDaemon, stopDaemon, withTestEnv, writeConfig, writePolicy } from "./helpers";

type JsonRecord = Record<string, any>;

function records(stdout: string): JsonRecord[] {
  return stdout
    .split(/\r?\n/)
    .filter(Boolean)
    .flatMap((line) => {
      try {
        return [JSON.parse(line) as JsonRecord];
      } catch {
        return [];
      }
    });
}


function getRunId(stdout: string): string | undefined {
  const event = records(stdout).find((record) => record.run_id || record.event?.run_id);
  const id = event?.run_id ?? event?.event?.run_id;
  return id === undefined ? undefined : String(id);
}

async function findSessionLog(root: string, runId: string): Promise<string | undefined> {
  const entries = await readdir(root, { withFileTypes: true }).catch(() => []);
  for (const entry of entries) {
    const candidate = path.join(root, entry.name);
    if (entry.isDirectory()) {
      const nested = await findSessionLog(candidate, runId);
      if (nested) return nested;
    } else if (entry.isFile() && entry.name.endsWith(".ndjson")) {
      if (entry.name.includes(runId)) return candidate;
      const content = await readFile(candidate, "utf8").catch(() => "");
      if (content.includes(runId)) return candidate;
    }
  }
  return undefined;
}

describe("integration: session log depth", () => {
  // R22: file-backed replay retains the tool call, allow policy decision and tool result in append order.
  it("replays tool execution records in append order after daemon shutdown", async () => {
    await withTestEnv(async (env) => {
      const policy = await writePolicy(env.dir, 'allowed_tools = ["echo"]\n');
      const config = await writeConfig(
        env.dir,
        ['provider = "demo"', 'session_store = "file"', 'confinement = "off"', `policy_profile_path = ${JSON.stringify(policy)}`].join("\n"),
      );
      const daemon = await startDaemon(env.env, { config });
      let id: string | undefined;
      try {
        const run = runCli(["--json", "run", 'TOOL echo {"msg":"hi"}'], { env: env.env });
        id = getRunId(run.stdout);
        expect(id, "R22: a file-backed tool run exposes its run_id for replay").toBeDefined();
      } finally {
        await stopDaemon(daemon);
      }
      const runId = id as string;
      const replay = runCli(["replay", runId, "--json"], { env: env.env });
      const lower = replay.stdout.toLowerCase();
      // The log records the assistant turn that carried the call, then the decision, then the
      // transformed result (R26) — those are the durable labels, not the wire event names.
      const toolCallAt = lower.indexOf('"kind":"assistant"');
      const allowAt = lower.indexOf('"decision":"allow"');
      const toolResultAt = lower.indexOf('"kind":"tool_result"');
      expect(replay.status, "R22: replay of a completed file-backed run succeeds").toBe(0);
      expect(toolCallAt, "R22: replay contains the original tool-call record").toBeGreaterThanOrEqual(0);
      expect(allowAt, "R22: replay records the allow decision").toBeGreaterThan(toolCallAt);
      expect(toolResultAt, "R22: replay contains the tool result after the allow decision").toBeGreaterThan(allowAt);
    });
  });

  // R23: a trailing partial line is recoverable, while corruption before later records is a typed failure.
  it("skips a trailing partial record but rejects corruption in the middle", async () => {
    await withTestEnv(async (env) => {
      const policy = await writePolicy(env.dir, 'allowed_tools = ["echo"]\n');
      const config = await writeConfig(
        env.dir,
        ['provider = "demo"', 'session_store = "file"', 'confinement = "off"', `policy_profile_path = ${JSON.stringify(policy)}`].join("\n"),
      );
      const daemon = await startDaemon(env.env, { config });
      let id: string | undefined;
      try {
        const run = runCli(["--json", "run", 'TOOL echo {"msg":"corruption-fixture"}'], { env: env.env });
        id = getRunId(run.stdout);
        expect(id, "R23: the corruption fixture produces a run_id").toBeDefined();
      } finally {
        await stopDaemon(daemon);
      }
      const runId = id as string;
      const logPath = await findSessionLog(env.stateDir, runId);
      expect(logPath, "R23: the file-backed session log can be located beneath the isolated state directory").toBeDefined();
      const pathToLog = logPath as string;
      const original = await readFile(pathToLog, "utf8");
      await appendFile(pathToLog, `${original.endsWith("\n") ? "" : "\n"}{"truncated":`);
      const trailing = runCli(["replay", runId, "--json"], { env: env.env });
      expect(trailing.status, "R23: replay ignores a trailing partial NDJSON line").toBe(0);

      const firstBreak = original.indexOf("\n");
      expect(firstBreak, "R23: the fixture has a first append boundary for a middle-record corruption").toBeGreaterThan(0);
      const withMiddleCorruption = `${original.slice(0, firstBreak + 1)}{not-valid-json}\n${original.slice(firstBreak + 1)}`;
      await writeFile(pathToLog, withMiddleCorruption, "utf8");
      const corrupted = runCli(["replay", runId, "--json"], { env: env.env });
      expect(corrupted.status, "R23: corruption before subsequent records fails replay").toBe(1);
      // Replay reports the storage failure on stderr with the offending line, never a panic.
      expect(corrupted.stderr, "R23: the failure names the corruption").toMatch(/corrupt/i);
      expect(corrupted.stderr, "R23: the failure names the line").toMatch(/line 1/);
      expect(corrupted.stdout, "R23: a corrupt log replays no partial record").toBe("");
    });
  });
});
