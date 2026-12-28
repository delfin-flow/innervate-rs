import { afterAll, describe, expect, it } from "vitest";
import { chmod, readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import {
  eventKind,
  killAllDaemons,
  ProtocolSocket,
  runCli,
  SCHEMA_VERSION,
  startDaemon,
  stopDaemon,
  withTestEnv,
  writeConfig,
  writePolicy,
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

function runEvents(stdout: string): Array<Record<string, any>> {
  return stdout
    .split(/\r?\n/)
    .filter((line) => line.trim().length > 0)
    .map((line) => JSON.parse(line) as Record<string, any>)
    .filter((envelope) => envelope.type === "event")
    .map((envelope) => envelope.event as Record<string, any>);
}

async function writeExecutable(dir: string, name: string, contents: string): Promise<string> {
  const script = join(dir, name);
  await writeFile(script, contents, "utf8");
  await chmod(script, 0o755);
  return script;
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

describe("subprocess rlimits (S11/R25)", () => {
  it("kills a child past max_subprocess_cpu_ms and reports subprocess_cpu_limit", async () => {
    await withTestEnv(async ({ env, dir }) => {
      const pidFile = join(dir, "cpu.pid");
      const grandchildPidFile = join(dir, "cpu-grandchild.pid");
      const script = await writeExecutable(
        dir,
        "cpu-burn.sh",
        [
          "#!/bin/sh",
          `echo $$ > ${JSON.stringify(pidFile)}`,
          "sleep 100 &",
          `echo $! > ${JSON.stringify(grandchildPidFile)}`,
          "while :; do :; done",
          "",
        ].join("\n"),
      );
      const policy = await writePolicy(
        dir,
        [
          `allowed_roots = [${JSON.stringify(dir)}]`,
          'allowed_tools = ["process.run"]',
          `allowed_executables = [${JSON.stringify(script)}]`,
          "process_timeout_ms = 4000",
        ].join("\n"),
      );
      const config = await writeConfig(
        dir,
        [
          'provider = "demo"',
          `policy_profile_path = ${JSON.stringify(policy)}`,
          "[limits]",
          "max_subprocess_cpu_ms = 100",
          "tool_deadline_ms = 8000",
        ].join("\n"),
      );
      const daemon = await startDaemon(env, { config });
      try {
        const result = runCli(
          ["--json", "run", `TOOL process.run ${JSON.stringify({ argv: [script], cwd: dir })}`],
          { env },
        );
        expect(result.status, "a tool-level rlimit failure does not fail the run").toBe(0);
        const eventsOut = runEvents(result.stdout);
        const finished = eventsOut.find((event) => event.kind === "tool_finished");
        expect(
          finished?.result?.output?.error?.code,
          "a child killed by RLIMIT_CPU is a tool_failed result (D18)",
        ).toBe("tool_failed");
        expect(
          finished?.result?.output?.error?.detail?.kind,
          "the tool failure names the subprocess CPU limit",
        ).toBe("subprocess_cpu_limit");
        const terminal = eventsOut.find((event) =>
          ["run_finished", "run_failed", "run_cancelled"].includes(event.kind as string),
        );
        expect(
          terminal?.error?.code,
          "a subprocess rlimit is never a run-level budget_exceeded terminal",
        ).not.toBe("budget_exceeded");

        const childPid = Number.parseInt((await readFile(pidFile, "utf8")).trim(), 10);
        const grandchildPid = Number.parseInt(
          (await readFile(grandchildPidFile, "utf8")).trim(),
          10,
        );
        expect(Number.isInteger(childPid) && childPid > 0, "the fixture published its child pid").toBe(true);
        await until(() => !pidExists(childPid), 3000);
        await until(() => !pidExists(grandchildPid), 3000);
      } finally {
        await stopDaemon(daemon);
      }
    });
  });

  it("kills a child past max_subprocess_memory_bytes and reports subprocess_memory_limit", async () => {
    await withTestEnv(async ({ env, dir }) => {
      const pidFile = join(dir, "memory.pid");
      const grandchildPidFile = join(dir, "memory-grandchild.pid");
      const script = await writeExecutable(
        dir,
        "memory-burst.sh",
        [
          "#!/bin/sh",
          `echo $$ > ${JSON.stringify(pidFile)}`,
          "sleep 100 &",
          `echo $! > ${JSON.stringify(grandchildPidFile)}`,
          'buf="0123456789abcdef"',
          "i=0",
          'while [ "$i" -lt 22 ]; do',
          '  buf="$buf$buf"',
          "  i=$((i+1))",
          "done",
          "",
        ].join("\n"),
      );
      const policy = await writePolicy(
        dir,
        [
          `allowed_roots = [${JSON.stringify(dir)}]`,
          'allowed_tools = ["process.run"]',
          `allowed_executables = [${JSON.stringify(script)}]`,
          "process_timeout_ms = 4000",
        ].join("\n"),
      );
      const config = await writeConfig(
        dir,
        [
          'provider = "demo"',
          `policy_profile_path = ${JSON.stringify(policy)}`,
          "[limits]",
          `max_subprocess_memory_bytes = ${16 * 1024 * 1024}`,
          "tool_deadline_ms = 8000",
        ].join("\n"),
      );
      const daemon = await startDaemon(env, { config });
      try {
        const result = runCli(
          ["--json", "run", `TOOL process.run ${JSON.stringify({ argv: [script], cwd: dir })}`],
          { env },
        );
        expect(result.status, "a tool-level rlimit failure does not fail the run").toBe(0);
        const eventsOut = runEvents(result.stdout);
        const finished = eventsOut.find((event) => event.kind === "tool_finished");
        expect(
          finished?.result?.output?.error?.code,
          "a child killed by RLIMIT_AS is a tool_failed result (D18)",
        ).toBe("tool_failed");
        expect(
          finished?.result?.output?.error?.detail?.kind,
          "the tool failure names the subprocess memory limit",
        ).toBe("subprocess_memory_limit");
        const terminal = eventsOut.find((event) =>
          ["run_finished", "run_failed", "run_cancelled"].includes(event.kind as string),
        );
        expect(
          terminal?.error?.code,
          "a subprocess rlimit is never a run-level budget_exceeded terminal",
        ).not.toBe("budget_exceeded");

        const childPid = Number.parseInt((await readFile(pidFile, "utf8")).trim(), 10);
        const grandchildPid = Number.parseInt(
          (await readFile(grandchildPidFile, "utf8")).trim(),
          10,
        );
        expect(Number.isInteger(childPid) && childPid > 0, "the fixture published its child pid").toBe(true);
        await until(() => !pidExists(childPid), 3000);
        await until(() => !pidExists(grandchildPid), 3000);
      } finally {
        await stopDaemon(daemon);
      }
    });
  });
});
