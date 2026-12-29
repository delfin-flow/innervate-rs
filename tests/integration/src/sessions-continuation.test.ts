//! Long conversations (D30): an engine-owned session transcript that spans runs.
//!
//! Contract (D30):
//! - `--session <id>` on `-p` and `run` continues a named transcript; a continued run's
//!   audit log records the whole input message list (stored history + the new user message);
//! - durability follows `session_store`: a file store keeps the transcript under
//!   `$XDG_STATE_HOME/innervate/conversations/<id>.ndjson` (`0700` dir / `0600` file), while
//!   the memory store only lives for the daemon's lifetime;
//! - `-p --session` refuses a memory store as a config error (exit 3);
//! - model/effort overrides are per run, never sticky across a session (D29 × D30);
//! - a malformed session id is a usage error (exit 2) and writes nothing;
//! - the daemon allows one active run per session; a second start fails closed with the
//!   `session_busy` protocol error.

import { spawn, type ChildProcess } from "node:child_process";
import { readFile, readdir, stat, mkdir } from "node:fs/promises";
import { basename, join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { afterAll, describe, expect, it } from "vitest";
import {
  innervateBin,
  killAllDaemons,
  runCliBin,
  startDaemon,
  stopDaemon,
  withTestEnv,
  writeConfig,
  writePolicy,
  type TestEnv,
} from "./helpers.js";

afterAll(() => killAllDaemons());

type JsonRecord = Record<string, any>;

interface CliResult {
  status: number;
  signal: NodeJS.Signals | null;
  stdout: string;
  stderr: string;
}

function cli(
  args: string[],
  env: Record<string, string>,
  opts: { cwd?: string; timeoutMs?: number } = {},
): CliResult {
  return runCliBin(innervateBin(), args, { env, ...opts });
}

function records(stdout: string): JsonRecord[] {
  return stdout
    .split(/\r?\n/)
    .filter((line) => line.trim().length > 0)
    .flatMap((line) => {
      try {
        return [JSON.parse(line) as JsonRecord];
      } catch {
        return [];
      }
    });
}

function events(stdout: string): JsonRecord[] {
  return records(stdout)
    .filter((envelope) => envelope.type === "event")
    .map((envelope) => envelope.event as JsonRecord);
}

function runIdOf(stdout: string): string | undefined {
  const found = records(stdout)
    .map((envelope) => envelope.run_id)
    .find((value) => typeof value === "string");
  return found as string | undefined;
}

/** The input message list a run recorded, in order (an event per input message). */
function inputMessages(stdout: string): Array<{ role: string; text: string }> {
  return events(stdout)
    .filter((event) => event.kind === "input")
    .map((event) => ({
      role: String(event.role),
      text: String(event.content?.Text?.text ?? ""),
    }));
}

function providerSelected(stdout: string): JsonRecord | undefined {
  return events(stdout).find((event) => event.kind === "provider_selected");
}

async function filesUnder(root: string): Promise<string[]> {
  const entries = await readdir(root, { withFileTypes: true }).catch(() => []);
  const out: string[] = [];
  for (const entry of entries) {
    const candidate = join(root, entry.name);
    if (entry.isDirectory()) {
      out.push(...(await filesUnder(candidate)));
    } else if (entry.isFile()) {
      out.push(candidate);
    }
  }
  return out;
}

function conversationsDir(env: TestEnv): string {
  return join(env.stateDir, "innervate", "conversations");
}

/** A file-backed demo config with a sandboxed policy profile (D30 + R21). */
async function fileConfig(env: TestEnv, extraLines: string[] = []): Promise<string> {
  const policy = await writePolicy(
    env.dir,
    [
      `allowed_roots = [${JSON.stringify(env.dir)}]`,
      'allowed_tools = ["echo"]',
    ].join("\n"),
  );
  return writeConfig(
    env.dir,
    [
      'provider = "demo"',
      'session_store = "file"',
      `policy_profile_path = ${JSON.stringify(policy)}`,
      ...extraLines,
    ].join("\n"),
  );
}

interface SpawnedRun {
  child: ChildProcess;
  stdout: () => string;
  stderr: () => string;
  closed: Promise<{ code: number | null; signal: NodeJS.Signals | null }>;
}

function spawnRun(env: Record<string, string>, args: string[]): SpawnedRun {
  const child = spawn(innervateBin(), args, {
    env: { ...process.env, ...env },
    stdio: ["ignore", "pipe", "pipe"],
  });
  let stdout = "";
  let stderr = "";
  child.stdout?.on("data", (chunk: Buffer) => (stdout += chunk.toString()));
  child.stderr?.on("data", (chunk: Buffer) => (stderr += chunk.toString()));
  const closed = new Promise<{ code: number | null; signal: NodeJS.Signals | null }>((resolve) => {
    child.once("close", (code, signal) => resolve({ code, signal }));
  });
  return { child, stdout: () => stdout, stderr: () => stderr, closed };
}

function liveRuns(env: Record<string, string>): JsonRecord[] {
  const status = cli(["status", "--json"], env);
  if (status.status !== 0) return [];
  try {
    const envelope = JSON.parse(status.stdout.trim()) as JsonRecord;
    return (envelope.result?.runs ?? []) as JsonRecord[];
  } catch {
    return [];
  }
}

describe("long conversations: session transcripts (D30)", () => {
  it("one-shot --session continues a file-backed transcript across invocations", async () => {
    await withTestEnv(async (env) => {
      const config = await fileConfig(env);

      const run1 = cli(
        ["--json", "--config", config, "--session", "alpha", "-p", "TEXT first"],
        env.env,
      );
      expect(
        run1.status,
        `D30: the first one-shot session run exits 0 (stderr: ${run1.stderr})`,
      ).toBe(0);
      const runId = runIdOf(run1.stdout);
      expect(runId, "D30: the first run exposes its run_id").toBeDefined();

      const run2 = cli(
        ["--json", "--config", config, "--session", "alpha", "-p", "TEXT second"],
        env.env,
      );
      expect(
        run2.status,
        `D30: the second one-shot session run exits 0 (stderr: ${run2.stderr})`,
      ).toBe(0);
      const runId2 = runIdOf(run2.stdout);
      expect(runId2, "D30: the continued run exposes its own run_id").toBeDefined();
      expect(runId2, "D30: each run keeps its own identity").not.toBe(runId);

      const replay2 = cli(["replay", runId2!, "--json"], env.env);
      expect(replay2.status, "D30: replay of the continued run succeeds").toBe(0);
      expect(
        inputMessages(replay2.stdout),
        "D30: the continued run's log records the stored history plus the new user message",
      ).toEqual([
        { role: "User", text: "TEXT first" },
        { role: "Assistant", text: "first" },
        { role: "User", text: "TEXT second" },
      ]);

      const replay1 = cli(["replay", runId!, "--json"], env.env);
      expect(replay1.status, "D30: replay of the first run succeeds").toBe(0);
      expect(
        replay1.stdout,
        "D30: the first run's log does not contain later turns",
      ).not.toContain("second");
    });
  });

  it("refuses -p --session on a memory store as a config error (exit 3)", async () => {
    await withTestEnv(async (env) => {
      const cases: Array<{ label: string; lines: string[] }> = [
        {
          label: "explicit-memory",
          lines: ['provider = "demo"', 'session_store = "memory"'],
        },
        {
          label: "default-memory",
          lines: ['provider = "demo"'],
        },
      ];
      for (const testCase of cases) {
        const dir = join(env.dir, testCase.label);
        await mkdir(dir, { recursive: true });
        const config = await writeConfig(dir, `${testCase.lines.join("\n")}\n`);
        const result = cli(
          ["--config", config, "--session", "beta", "-p", "TEXT x"],
          env.env,
        );
        expect(
          result.status,
          `D30: -p --session refuses ${testCase.label} (exit 3, stderr: ${result.stderr})`,
        ).toBe(3);
        expect(
          result.stderr,
          `D30: the refusal names session_store for ${testCase.label}`,
        ).toContain("session_store");
        expect(
          result.stderr,
          `D30: the refusal names the file store for ${testCase.label}`,
        ).toContain("file");
      }
    });
  });

  it("keeps model/effort overrides per run across a session (D29 x D30)", async () => {
    await withTestEnv(async (env) => {
      const config = await fileConfig(env);
      const daemon = await startDaemon(env.env, { config });
      try {
        const run1 = cli(
          [
            "--json",
            "run",
            "--session",
            "gamma",
            "--model",
            "demo-alt",
            "--effort",
            "high",
            "TEXT one",
          ],
          env.env,
        );
        expect(
          run1.status,
          `D30: the overridden session run exits 0 (stderr: ${run1.stderr})`,
        ).toBe(0);
        const runId = runIdOf(run1.stdout);
        expect(runId, "D30: the overridden run exposes its run_id").toBeDefined();

        const replay1 = cli(["replay", runId!, "--json"], env.env);
        expect(replay1.status, "D30: replay of the overridden run succeeds").toBe(0);
        const selected1 = providerSelected(replay1.stdout);
        expect(selected1, "D30: replay records provider_selected").toBeDefined();
        expect(selected1?.model, "D29: the per-run model override is recorded").toBe("demo-alt");
        expect(selected1?.effort, "D29: the per-run effort override is recorded").toBe("high");

        const run2 = cli(["--json", "run", "--session", "gamma", "TEXT two"], env.env);
        expect(
          run2.status,
          `D30: the continued run without overrides exits 0 (stderr: ${run2.stderr})`,
        ).toBe(0);
        const runId2 = runIdOf(run2.stdout);
        expect(runId2, "D30: the continued run exposes its run_id").toBeDefined();

        const replay2 = cli(["replay", runId2!, "--json"], env.env);
        expect(replay2.status, "D30: replay of the continued run succeeds").toBe(0);
        const selected2 = providerSelected(replay2.stdout);
        expect(selected2, "D30: replay records provider_selected").toBeDefined();
        expect(
          selected2?.model,
          "D30: overrides are never sticky — the next run is back on the boot model",
        ).toBe("demo-model");
        expect(
          selected2,
          "D30: overrides are never sticky — the next run carries no effort override",
        ).not.toHaveProperty("effort");
        expect(
          inputMessages(replay2.stdout),
          "D30: the continued run still carries the transcript across the selection switch",
        ).toEqual([
          { role: "User", text: "TEXT one" },
          { role: "Assistant", text: "one" },
          { role: "User", text: "TEXT two" },
        ]);
      } finally {
        await stopDaemon(daemon);
      }
    });
  });

  it("continues a file-backed transcript over the daemon across runs", async () => {
    await withTestEnv(async (env) => {
      const config = await fileConfig(env);
      const daemon = await startDaemon(env.env, { config });
      let runId2: string | undefined;
      try {
        const run1 = cli(["--json", "run", "--session", "delta", "TEXT one"], env.env);
        expect(
          run1.status,
          `D30: the daemon's first session run exits 0 (stderr: ${run1.stderr})`,
        ).toBe(0);

        const run2 = cli(["--json", "run", "--session", "delta", "TEXT two"], env.env);
        expect(
          run2.status,
          `D30: the daemon's continued session run exits 0 (stderr: ${run2.stderr})`,
        ).toBe(0);
        runId2 = runIdOf(run2.stdout);
        expect(runId2, "D30: the daemon run exposes its run_id").toBeDefined();
      } finally {
        await stopDaemon(daemon);
      }

      const replay = cli(["replay", runId2!, "--json"], env.env);
      expect(replay.status, "D30: replay of the daemon's continued run succeeds").toBe(0);
      expect(
        inputMessages(replay.stdout),
        "D30: the daemon's second run carries the first run's input/answer and the new input",
      ).toEqual([
        { role: "User", text: "TEXT one" },
        { role: "Assistant", text: "one" },
        { role: "User", text: "TEXT two" },
      ]);
    });
  });

  it("accepts a session id on the daemon with the memory store (lifetime only)", async () => {
    await withTestEnv(async (env) => {
      const config = await writeConfig(env.dir, 'provider = "demo"\n');
      const daemon = await startDaemon(env.env, { config });
      try {
        const run1 = cli(["--json", "run", "--session", "eps", "TEXT a"], env.env);
        expect(
          run1.status,
          `D30: the daemon accepts a session on the memory store (first run, stderr: ${run1.stderr})`,
        ).toBe(0);
        const run2 = cli(["--json", "run", "--session", "eps", "TEXT b"], env.env);
        expect(
          run2.status,
          `D30: the daemon accepts the same session on the memory store (second run, stderr: ${run2.stderr})`,
        ).toBe(0);
      } finally {
        await stopDaemon(daemon);
      }
    });
  });

  it("rejects a malformed session id as a usage error (exit 2) and writes nothing", async () => {
    await withTestEnv(async (env) => {
      const config = await fileConfig(env);

      const oneShot = cli(
        ["--config", config, "--session", "../escape", "-p", "TEXT x"],
        env.env,
        { cwd: env.dir },
      );
      expect(
        oneShot.status,
        `D30: a malformed -p --session id is a usage error (exit 2, stderr: ${oneShot.stderr})`,
      ).toBe(2);
      expect(
        oneShot.stderr,
        "D30: the one-shot usage error names the session id rules",
      ).toMatch(/session/i);
      expect(
        oneShot.stderr,
        "D30: the one-shot usage error names the session id rules",
      ).toMatch(/(A-Za-z0-9|alphanumeric|letters|digits|characters|valid|allowed|must|may|only)/i);
      expect(
        await filesUnder(env.stateDir),
        "D30: a malformed -p --session id writes no transcript",
      ).toEqual([]);

      const daemon = await startDaemon(env.env, { config, cwd: env.dir });
      try {
        const daemonRun = cli(
          ["--json", "run", "--session", "../escape", "TEXT x"],
          env.env,
          { cwd: env.dir },
        );
        expect(
          daemonRun.status,
          `D30: a malformed run --session id is a usage error (exit 2, stderr: ${daemonRun.stderr})`,
        ).toBe(2);
        expect(
          daemonRun.stderr,
          "D30: the daemon client-side usage error names the session id rules",
        ).toMatch(/session/i);
        expect(
          daemonRun.stderr,
          "D30: the daemon client-side usage error names the session id rules",
        ).toMatch(/(A-Za-z0-9|alphanumeric|letters|digits|characters|valid|allowed|must|may|only)/i);
      } finally {
        await stopDaemon(daemon);
      }

      const stateFiles = await filesUnder(env.stateDir);
      expect(
        stateFiles,
        "D30: a malformed session id writes no transcript or run log",
      ).toEqual([]);
      expect(
        stateFiles.filter((file) => !file.startsWith(`${conversationsDir(env)}/`)),
        "D30: nothing is written outside the conversations directory",
      ).toEqual([]);
      const escaped = (await filesUnder(env.dir)).filter((file) =>
        basename(file).includes("escape"),
      );
      expect(escaped, "D30: a traversal session id never creates an escaped file").toEqual([]);
    });
  });

  it("allows one active run per session and fails closed with session_busy", async () => {
    await withTestEnv(async (env) => {
      const policy = await writePolicy(env.dir, 'allowed_tools = ["slow"]\n');
      const config = await writeConfig(
        env.dir,
        [
          'provider = "demo"',
          'session_store = "file"',
          `policy_profile_path = ${JSON.stringify(policy)}`,
        ].join("\n"),
      );
      const daemon = await startDaemon(env.env, { config });
      const running = spawnRun(env.env, [
        "--json",
        "run",
        "--session",
        "zeta",
        'TOOL slow {"ms":1500}',
      ]);
      let exitInfo: { code: number | null; signal: NodeJS.Signals | null } | null = null;
      void running.closed.then((result) => {
        exitInfo = result;
      });
      try {
        const deadline = Date.now() + 5_000;
        let live = false;
        while (Date.now() < deadline) {
          if (exitInfo) break;
          if (liveRuns(env.env).some((run) => run.state === "running")) {
            live = true;
            break;
          }
          await delay(25);
        }
        expect(
          live,
          `D30: the first run must be live on session zeta (child=${JSON.stringify(exitInfo)} stderr=${running.stderr()})`,
        ).toBe(true);

        const second = cli(["--json", "run", "--session", "zeta", "TEXT second"], env.env);
        expect(
          second.status,
          `D30: a second live run on one session fails closed (stderr: ${second.stderr})`,
        ).not.toBe(0);
        expect(
          `${second.stdout}\n${second.stderr}`,
          "D30: the refusal is the session_busy protocol error",
        ).toContain("session_busy");

        const outcome = await Promise.race([
          running.closed.then((result) => ({ ...result, timedOut: false as const })),
          delay(10_000).then(() => ({
            code: null,
            signal: null,
            timedOut: true as const,
          })),
        ]);
        expect(outcome.timedOut, "D30: the first run finishes without hanging").toBe(false);
        expect(outcome.code, "D30: the first run completes (exit 0)").toBe(0);

        const transcriptPath = join(conversationsDir(env), "zeta.ndjson");
        const transcript = await readFile(transcriptPath, "utf8").catch(() => "");
        expect(
          transcript.length,
          "D30: the first run saved the session transcript on a clean finish",
        ).toBeGreaterThan(0);
        expect(
          transcript,
          "D30: the rejected second run never wrote into the transcript",
        ).not.toContain("second");
      } finally {
        if (running.child.exitCode === null && running.child.signalCode === null) {
          running.child.kill("SIGTERM");
        }
        await stopDaemon(daemon);
      }
    });
  });

  it("writes the conversation transcript with private file and directory modes", async () => {
    await withTestEnv(async (env) => {
      const config = await fileConfig(env);

      const run = cli(
        ["--config", config, "--session", "alpha", "-p", "TEXT first"],
        env.env,
      );
      expect(
        run.status,
        `D30: the session run exits 0 (stderr: ${run.stderr})`,
      ).toBe(0);

      const dirMode = (await stat(conversationsDir(env))).mode & 0o777;
      expect(dirMode, "D30: the conversations directory is 0700").toBe(0o700);
      const fileMode = (await stat(join(conversationsDir(env), "alpha.ndjson"))).mode & 0o777;
      expect(fileMode, "D30: the conversation transcript is 0600").toBe(0o600);
    });
  });
});
