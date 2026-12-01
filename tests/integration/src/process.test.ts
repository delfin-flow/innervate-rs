import { afterAll, describe, expect, it } from "vitest";
import { readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import {
  eventKind,
  killAllDaemons,
  ProtocolSocket,
  runCli,
  SCHEMA_VERSION,
  startDaemon,
  withTestEnv,
  type Envelope,
} from "./helpers.js";

afterAll(() => killAllDaemons());

function pidExists(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}

/** Poll until `condition` is true or the timeout elapses. */
async function until(condition: () => boolean | Promise<boolean>, timeoutMs = 3000): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  for (;;) {
    if (await condition()) return;
    if (Date.now() > deadline) throw new Error("condition not met in time");
    await delay(25);
  }
}

async function startSpawnRun(
  daemon: { socketPath: string },
  pidFile: string,
): Promise<{ runId: string; grandchildPid: number }> {
  const sock = await ProtocolSocket.connect(daemon.socketPath);
  await sock.handshake();
  await sock.send({
    schema_version: SCHEMA_VERSION,
    type: "request",
    id: 0,
    method: "runs.start",
    params: { prompt: `TOOL spawn {"pid_file":"${pidFile}"}` },
  });
  let runId = "";
  for (;;) {
    const envelope = await sock.read();
    if (envelope.type === "result") runId = (envelope.result as { run_id: string }).run_id;
    if (envelope.type === "event" && eventKind(envelope) === "tool_started") break;
  }
  await until(async () => {
    try {
      return (await readFile(pidFile, "utf8")).trim().length > 0;
    } catch {
      return false;
    }
  });
  const grandchildPid = Number.parseInt((await readFile(pidFile, "utf8")).trim(), 10);
  expect(pidExists(grandchildPid)).toBe(true);
  return { runId, grandchildPid };
}

describe("process group / reaping (R16)", () => {
  it("cancelling a run kills the whole process group (grandchild dies)", async () => {
    await withTestEnv(async ({ env, dir }) => {
      const daemon = await startDaemon(env);
      const pidFile = join(dir, "grandchild.pid");
      await writeFile(pidFile, "");
      try {
        const { runId, grandchildPid } = await startSpawnRun(daemon, pidFile);

        const cancel = runCli(["cancel", runId], { env });
        expect(cancel.status).toBe(0);

        // The grandchild must die — not become an orphan.
        await until(() => !pidExists(grandchildPid), 3000);
      } finally {
        daemon.kill();
      }
    });
  });

  it("stop cancels in-flight runs and reaps their process groups", async () => {
    await withTestEnv(async ({ env, dir }) => {
      const daemon = await startDaemon(env);
      const pidFile = join(dir, "grandchild.pid");
      await writeFile(pidFile, "");
      try {
        const { grandchildPid } = await startSpawnRun(daemon, pidFile);
        expect(pidExists(grandchildPid)).toBe(true);

        const stop = runCli(["stop"], { env });
        expect(stop.status).toBe(0);

        await until(() => !pidExists(grandchildPid), 3000);
      } finally {
        daemon.kill();
      }
    });
  });
});
