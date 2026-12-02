import { afterAll, describe, expect, it } from "vitest";
import { mkdir, readFile, readdir, stat, symlink } from "node:fs/promises";
import { join } from "node:path";
import {
  killAllDaemons,
  runCli,
  startDaemon,
  stopDaemon,
  withTestEnv,
  writeConfig,
  type TestEnv,
} from "./helpers.js";

afterAll(() => killAllDaemons());

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/** The sessions directory of the file store for a test env. */
function sessionsDir(env: TestEnv): string {
  return join(env.stateDir, "innervate", "sessions");
}

/** Parse the `{sessions: [...]}` result of `sessions --json`. */
function sessions(stdout: string): Array<Record<string, unknown>> {
  const envelope = JSON.parse(stdout.trim().split("\n").pop()!);
  return (envelope.result as { sessions: Array<Record<string, unknown>> }).sessions;
}

/** Parse NDJSON --json output into one object per line. */
function ndjson(stdout: string): Array<Record<string, any>> {
  return stdout
    .trim()
    .split("\n")
    .filter((line) => line.length > 0)
    .map((line) => JSON.parse(line));
}

async function onlyLogFile(env: TestEnv): Promise<{ runId: string; path: string }> {
  const dir = sessionsDir(env);
  const files = (await readdir(dir)).filter((name) => name.endsWith(".ndjson"));
  expect(files).toHaveLength(1);
  return { runId: files[0].replace(/\.ndjson$/, ""), path: join(dir, files[0]) };
}

// ---------------------------------------------------------------------------
// R26 — durable sessions
// ---------------------------------------------------------------------------

describe("file sessions (R26)", () => {
  it("a recorded run survives a restart and the log is private", async () => {
    await withTestEnv(async (env) => {
      const config = await writeConfig(env.dir, 'session_store = "file"\n');

      const first = await startDaemon(env.env, { config });
      const run = runCli(["run", "TEXT hello"], { env: env.env });
      expect(run.status).toBe(0);

      const before = sessions(runCli(["sessions", "--json"], { env: env.env }).stdout);
      expect(before).toHaveLength(1);
      const runId = before[0].run_id as string;
      expect(before[0].state).toBe("finished");

      // 0600 file inside a 0700 directory.
      const dirMode = (await stat(sessionsDir(env))).mode & 0o777;
      expect(dirMode).toBe(0o700);
      const log = await onlyLogFile(env);
      expect(log.runId).toBe(runId);
      expect((await stat(log.path)).mode & 0o777).toBe(0o600);

      await stopDaemon(first);

      // A fresh daemon still lists the run, from disk, with its entry count.
      const second = await startDaemon(env.env, { config });
      try {
        const after = sessions(runCli(["sessions", "--json"], { env: env.env }).stdout);
        expect(after).toHaveLength(1);
        expect(after[0].run_id).toBe(runId);
        expect(after[0].state).toBe("finished");
        expect(after[0].entries).toBeGreaterThanOrEqual(4);
      } finally {
        await stopDaemon(second);
      }
    });
  });

  it("replay re-emits the recorded entries in order, and does so deterministically", async () => {
    await withTestEnv(async (env) => {
      const config = await writeConfig(env.dir, 'session_store = "file"\n');
      const daemon = await startDaemon(env.env, { config });
      try {
        const run = runCli(["run", 'TOOL echo {"msg":"hi"}'], { env: env.env });
        expect(run.status).toBe(0);
        const { runId, path } = await onlyLogFile(env);

        const recorded = (await readFile(path, "utf8"))
          .trim()
          .split("\n")
          .map((line) => JSON.parse(line) as Record<string, any>)
          .map((entry) => entry.kind as string);
        expect(recorded[0]).toBe("input");
        expect(recorded).toContain("tool_result");
        expect(recorded).toContain("outcome");

        const replay = runCli(["replay", runId, "--json"], { env: env.env });
        expect(replay.status).toBe(0);
        const envelopes = ndjson(replay.stdout);
        expect(envelopes).toHaveLength(recorded.length);
        expect(envelopes.map((e) => e.event.kind)).toEqual(recorded);
        expect(envelopes.map((e) => e.seq)).toEqual(recorded.map((_, i) => i));
        for (const envelope of envelopes) {
          expect(envelope.schema_version).toBe(1);
          expect(envelope.type).toBe("event");
          expect(envelope.run_id).toBe(runId);
        }

        // A second replay is byte-identical: no clock, no provider, no tool runs.
        const again = runCli(["replay", runId, "--json"], { env: env.env });
        expect(again.stdout).toBe(replay.stdout);

        // Human mode renders one line per entry, and never prints raw tool output.
        const human = runCli(["replay", runId], { env: env.env });
        expect(human.status).toBe(0);
        expect(human.stdout).toContain(`replay ${runId}`);
        expect(human.stdout).toContain("#0 input");
      } finally {
        await stopDaemon(daemon);
      }
    });
  });

  it("an unknown run is a typed error (exit 1) and a traversal id is a usage error (exit 2)", async () => {
    await withTestEnv(async (env) => {
      const missing = runCli(["replay", "0a0b0c0d-9"], { env: env.env });
      expect(missing.status).toBe(1);
      expect(missing.stderr).toContain("no recorded session");

      const traversal = runCli(["replay", "../escape"], { env: env.env });
      expect(traversal.status).toBe(2);
      expect(traversal.stderr).toContain("not a valid run id");
      // A panic would be 101; neither path may leave one behind.
      expect(missing.stdout).toBe("");
    });
  });

  it("never records a provider credential (R21)", async () => {
    await withTestEnv(async (env) => {
      const secret = "sk-innervate-scrub-sentinel";
      const config = await writeConfig(env.dir, 'session_store = "file"\n');
      const daemon = await startDaemon(
        { ...env.env, INNERVATE_PROVIDER_KEY: secret },
        { config },
      );
      try {
        expect(runCli(["run", "TEXT audited"], { env: daemon.env }).status).toBe(0);
        const { path } = await onlyLogFile(env);
        const log = await readFile(path, "utf8");
        expect(log.length).toBeGreaterThan(0);
        expect(log).not.toContain(secret);
      } finally {
        await stopDaemon(daemon);
      }
    });
  });

  it("never writes through a state dir it cannot make private (R21)", async () => {
    await withTestEnv(async (env) => {
      const config = await writeConfig(env.dir, 'session_store = "file"\n');
      const elsewhere = join(env.dir, "elsewhere");
      await mkdir(join(env.stateDir, "innervate"), { recursive: true });
      await mkdir(elsewhere, { recursive: true });
      await symlink(elsewhere, sessionsDir(env));

      // Construction is side-effect free (boot does no I/O), so the store registers and the
      // `0700`/symlink check runs on the first append, before a record is opened. The daemon
      // serves; the refusal is reported instead of written through.
      const daemon = await startDaemon(env.env, { config });
      try {
        const status = runCli(["status", "--json"], { env: daemon.env });
        expect(status.status).toBe(0);
        const envelope = JSON.parse(status.stdout.trim());
        const modules = envelope.result.modules as Array<{ name: string; healthy: boolean }>;
        expect(modules.find((module) => module.name === "session_store")?.healthy).toBe(true);

        // A run is served end to end; its log is refused, so nothing is recorded: the listing
        // holds only the live run the daemon knows, with no `storage: "file"` row.
        expect(runCli(["run", "TEXT unrecorded"], { env: daemon.env }).status).toBe(0);
        expect(runCli(["tools"], { env: daemon.env }).status).toBe(0);
        const listed = sessions(runCli(["sessions", "--json"], { env: daemon.env }).stdout);
        expect(listed.filter((row) => row.storage === "file")).toHaveLength(0);

        // The operator is told, on stderr, without a panic (101). The child's stderr is a pipe,
        // so the line may arrive just after the run returns: poll briefly before asserting.
        const deadline = Date.now() + 2_000;
        while (!daemon.stderr().includes("cannot record session") && Date.now() < deadline) {
          await new Promise((resolve) => setTimeout(resolve, 25));
        }
        expect(daemon.stderr()).toContain("cannot record session");
        expect(daemon.stderr()).not.toContain("panicked");
      } finally {
        await stopDaemon(daemon);
      }
      // Nothing was written through the symlink.
      await expect(readdir(elsewhere)).resolves.toHaveLength(0);
    });
  });

  it("memory is still the default: a restart forgets the run", async () => {
    await withTestEnv(async (env) => {
      const first = await startDaemon(env.env);
      expect(runCli(["run", "TEXT gone"], { env: env.env }).status).toBe(0);
      expect(sessions(runCli(["sessions", "--json"], { env: env.env }).stdout)).toHaveLength(1);
      await stopDaemon(first);

      // No state directory was created for a memory store.
      await expect(stat(sessionsDir(env))).rejects.toThrow();

      const second = await startDaemon(env.env);
      try {
        expect(sessions(runCli(["sessions", "--json"], { env: env.env }).stdout)).toHaveLength(0);
      } finally {
        await stopDaemon(second);
      }
    });
  });
});
