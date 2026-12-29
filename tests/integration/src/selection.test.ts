//! Per-run model/provider/effort selection (D29) across the one-shot and daemon surfaces.
//!
//! Contract (D29):
//! - `-p` honours an explicit `--config <path>` (and `start --config` keeps working);
//! - `--model`/`--effort` record the effective selection in `ProviderSelected` during replay;
//! - a config `provider_effort` is the boot default, overridden per run by `--effort`;
//! - an unknown `--effort` word or `--provider` without `--model` is a usage error (exit 2);
//! - an unknown provider fails closed (`capability_missing`, exit 7);
//! - daemon `run` forwards the overrides to `runs.start`;
//! - an invalid config `provider_effort` is a config error (exit 3).

import { mkdir } from "node:fs/promises";
import path from "node:path";
import { afterAll, describe, expect, it } from "vitest";
import {
  killAllDaemons,
  runCli,
  startDaemon,
  stopDaemon,
  withTestEnv,
  writeConfig,
  writePolicy,
} from "./helpers.js";

afterAll(() => killAllDaemons());

type JsonRecord = Record<string, any>;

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

function terminal(stdout: string): JsonRecord | undefined {
  return events(stdout).find((event) =>
    ["run_finished", "run_failed", "run_cancelled"].includes(event.kind as string),
  );
}

function runIdOf(stdout: string): string | undefined {
  const found = records(stdout)
    .map((envelope) => envelope.run_id)
    .find((value) => typeof value === "string");
  return found as string | undefined;
}

function transcript(stdout: string): string {
  return events(stdout)
    .filter((event) => event.kind === "text_delta")
    .map((event) => String(event.text ?? ""))
    .join("");
}

function providerSelected(stdout: string): JsonRecord | undefined {
  return records(stdout)
    .map((envelope) => envelope.event as JsonRecord | undefined)
    .find((event) => event?.kind === "provider_selected");
}

function replaySelected(env: Record<string, string>, runId: string): JsonRecord | undefined {
  const replay = runCli(["replay", runId, "--json"], { env });
  expect(replay.status, "D29: replay of a file-backed run succeeds").toBe(0);
  return providerSelected(replay.stdout);
}

async function demoConfig(dir: string, extraLines: string[] = []): Promise<string> {
  return writeConfig(
    dir,
    ['provider = "demo"', 'session_store = "file"', ...extraLines].join("\n"),
  );
}

describe("per-run model/provider/effort selection (D29)", () => {
  it("one-shot --config loads an explicit config outside the XDG config dir", async () => {
    await withTestEnv(async (env) => {
      const config = await writeConfig(
        env.dir,
        [
          'provider = "demo"',
          'session_store = "file"',
          "[limits]",
          "max_turns = 1",
        ].join("\n"),
      );
      const emptyConfigHome = path.join(env.dir, "empty-config-home");
      await mkdir(emptyConfigHome, { recursive: true });
      const isolatedEnv = { ...env.env, XDG_CONFIG_HOME: emptyConfigHome };

      const oneShot = runCli(
        ["--json", "--config", config, "-p", 'TOOL echo {"msg":"x"}'],
        { env: isolatedEnv },
      );
      expect(oneShot.status, "D29: -p honours the explicit --config path").toBe(9);
      const end = terminal(oneShot.stdout);
      expect(end?.kind, "D29: the configured turn budget fails the run").toBe("run_failed");
      expect(end?.error?.code, "D29: the configured turn budget is budget_exceeded").toBe(
        "budget_exceeded",
      );

      // Regression: --config became a global flag but `start --config` still works.
      const daemon = await startDaemon(isolatedEnv, { config });
      try {
        const status = runCli(["status"], { env: isolatedEnv });
        expect(status.status, "D29: start --config still starts the daemon").toBe(0);
      } finally {
        await stopDaemon(daemon);
      }
    });
  });

  it("one-shot --model records the effective model in ProviderSelected", async () => {
    await withTestEnv(async (env) => {
      const config = await demoConfig(env.dir);
      const result = runCli(
        ["--json", "--config", config, "-p", "TEXT hello", "--model", "demo-alt"],
        { env: env.env },
      );
      expect(result.status, "D29: a per-run model override completes the run").toBe(0);
      expect(transcript(result.stdout), "D29: the answer is delivered unchanged").toBe("hello");

      const runId = runIdOf(result.stdout);
      expect(runId, "D29: the run exposes its run_id for replay").toBeDefined();
      const selected = replaySelected(env.env, runId!);
      expect(selected, "D29: replay records provider_selected").toBeDefined();
      expect(selected?.provider, "D29: the effective provider is the boot identity").toBe("demo");
      expect(selected?.model, "D29: replay records the effective overridden model").toBe(
        "demo-alt",
      );
    });
  });

  it("one-shot --effort records the effort in ProviderSelected", async () => {
    await withTestEnv(async (env) => {
      const config = await demoConfig(env.dir);
      const result = runCli(
        ["--json", "--config", config, "-p", "TEXT hello", "--effort", "high"],
        { env: env.env },
      );
      expect(result.status, "D29: a per-run effort override completes the run").toBe(0);

      const runId = runIdOf(result.stdout);
      expect(runId, "D29: the run exposes its run_id for replay").toBeDefined();
      const selected = replaySelected(env.env, runId!);
      expect(selected, "D29: replay records provider_selected").toBeDefined();
      expect(selected?.effort, "D29: replay records the effective effort").toBe("high");
    });
  });

  it("uses the config provider_effort default and lets --effort override it", async () => {
    await withTestEnv(async (env) => {
      const config = await demoConfig(env.dir, ['provider_effort = "low"']);

      const plain = runCli(["--json", "--config", config, "-p", "TEXT hello"], {
        env: env.env,
      });
      expect(plain.status, "D29: the config default effort run completes").toBe(0);
      const plainId = runIdOf(plain.stdout);
      expect(plainId, "D29: the plain run exposes its run_id").toBeDefined();
      const plainSelected = replaySelected(env.env, plainId!);
      expect(plainSelected?.effort, "D29: the config provider_effort is the boot default").toBe(
        "low",
      );

      const overridden = runCli(
        ["--json", "--config", config, "-p", "TEXT hello", "--effort", "high"],
        { env: env.env },
      );
      expect(overridden.status, "D29: the overridden effort run completes").toBe(0);
      const overriddenId = runIdOf(overridden.stdout);
      expect(overriddenId, "D29: the overridden run exposes its run_id").toBeDefined();
      const overriddenSelected = replaySelected(env.env, overriddenId!);
      expect(overriddenSelected?.effort, "D29: the per-run --effort flag wins over the config").toBe(
        "high",
      );
    });
  });

  it("rejects an unknown --effort word as a usage error naming the valid words", async () => {
    await withTestEnv(async (env) => {
      const result = runCli(["-p", "TEXT hi", "--effort", "bogus"], { env: env.env });
      expect(result.status, "D29: an invalid effort word is a usage error (exit 2)").toBe(2);
      expect(result.stderr, "D29: the usage error names the valid effort words (off)").toContain(
        "off",
      );
      expect(result.stderr, "D29: the usage error names the valid effort words (max)").toContain(
        "max",
      );
    });
  });

  it("rejects --provider without --model as a usage error", async () => {
    await withTestEnv(async (env) => {
      const result = runCli(["-p", "TEXT hi", "--provider", "demo"], { env: env.env });
      expect(result.status, "D29: --provider without --model is a usage error (exit 2)").toBe(2);
      expect(
        result.stderr,
        "D29: the usage error explains that --provider requires --model",
      ).toMatch(/model/i);
    });
  });

  it("fails closed for an unknown provider override", async () => {
    await withTestEnv(async (env) => {
      const config = await demoConfig(env.dir);
      const result = runCli(
        [
          "--json",
          "--config",
          config,
          "-p",
          "TEXT hi",
          "--provider",
          "nope",
          "--model",
          "m",
        ],
        { env: env.env },
      );
      expect(result.status, "D29: an unknown provider fails closed (exit 7)").toBe(7);
      const end = terminal(result.stdout);
      expect(end?.kind, "D29: the unknown provider fails the run").toBe("run_failed");
      expect(end?.error?.code, "D29: an unknown provider is capability_missing").toBe(
        "capability_missing",
      );
    });
  });

  it("daemon run forwards --model and --effort to runs.start", async () => {
    await withTestEnv(async (env) => {
      const policy = await writePolicy(
        env.dir,
        [
          `allowed_roots = [${JSON.stringify(env.dir)}]`,
          'allowed_tools = ["echo"]',
        ].join("\n"),
      );
      const config = await writeConfig(
        env.dir,
        [
          'provider = "demo"',
          'session_store = "file"',
          'confinement = "off"',
          `policy_profile_path = ${JSON.stringify(policy)}`,
        ].join("\n"),
      );
      const daemon = await startDaemon(env.env, { config });
      let runId = "";
      try {
        const result = runCli(
          ["run", "--json", "--model", "demo-alt", "--effort", "high", "TEXT hi"],
          { env: env.env },
        );
        expect(result.status, "D29: daemon run forwards the selection overrides").toBe(0);
        const found = runIdOf(result.stdout);
        expect(found, "D29: the daemon run exposes its run_id").toBeDefined();
        runId = found!;
      } finally {
        await stopDaemon(daemon);
      }

      const selected = replaySelected(env.env, runId);
      expect(selected, "D29: replay records provider_selected").toBeDefined();
      expect(selected?.provider, "D29: the daemon records the boot provider").toBe("demo");
      expect(selected?.model, "D29: the daemon records the overridden model").toBe("demo-alt");
      expect(selected?.effort, "D29: the daemon records the overridden effort").toBe("high");
    });
  });

  it("refuses an invalid config provider_effort with a config error (exit 3)", async () => {
    await withTestEnv(async (env) => {
      const config = await demoConfig(env.dir, ['provider_effort = "bogus"']);
      const result = runCli(["start", "--config", config], {
        env: env.env,
        timeoutMs: 5_000,
      });
      expect(result.status, "D29: an invalid config effort is a config error (exit 3)").toBe(3);
      expect(
        result.stderr,
        "D29: provider_effort is a recognised key, not rejected as an unknown field",
      ).not.toMatch(/unknown field.*provider_effort/);
      expect(result.stderr, "D29: the diagnostic names the offending effort").toContain("bogus");
    });
  });
});
