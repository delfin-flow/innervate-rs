//! CLI config mirrors (D31): every config option has a CLI flag that joins the highest config
//! layer (`CLI > env > file > default`) on the commands that load config (`start`, `-p`/bare
//! prompt, `config validate`), while client commands refuse them.
//!
//! Contract (D31 × D29 × D30):
//! - zero-config `-p --provider genai --model …` reaches the config/credential layer (exit 3)
//!   instead of silently running on the demo provider (exit 7 `capability_missing`);
//! - limits flags work with no config file, and CLI flags beat the file on `-p` and `start`;
//! - `provider = "demo"` with `--model` is refused as inconsistent (exit 3);
//! - config-mirror flags given to client commands are usage errors (exit 2);
//! - structured flags (`--price`) are parsed and validated (malformed → exit 2 naming the flag);
//! - `--session-store file` from the CLI satisfies `-p --session` (D30 × D31).

import { mkdir } from "node:fs/promises";
import { join } from "node:path";
import { afterAll, describe, expect, it } from "vitest";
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

function inputMessages(stdout: string): Array<{ role: string; text: string }> {
  return events(stdout)
    .filter((event) => event.kind === "input")
    .map((event) => ({
      role: String(event.role),
      text: String(event.content?.Text?.text ?? ""),
    }));
}

/** A per-test environment with a clean, empty XDG config home (no config file at all). */
async function cleanConfigEnv(env: TestEnv): Promise<Record<string, string>> {
  const configHome = join(env.dir, "empty-config-home");
  await mkdir(configHome, { recursive: true });
  return { ...env.env, XDG_CONFIG_HOME: configHome };
}

/** Run synchronously with `INNERVATE_PROVIDER_KEY` absent from the spawned environment. */
function withoutProviderKey<T>(run: () => T): T {
  const previous = process.env.INNERVATE_PROVIDER_KEY;
  delete process.env.INNERVATE_PROVIDER_KEY;
  try {
    return run();
  } finally {
    if (previous === undefined) delete process.env.INNERVATE_PROVIDER_KEY;
    else process.env.INNERVATE_PROVIDER_KEY = previous;
  }
}

describe("CLI config mirrors (D31)", () => {
  it("zero-config -p --provider genai --model reaches the credential check (exit 3)", async () => {
    await withTestEnv(async (env) => {
      const cleanEnv = await cleanConfigEnv(env);
      const result = withoutProviderKey(() =>
        runCli(
          [
            "--provider",
            "genai",
            "--model",
            "open_router::perplexity/x:free",
            "--provider-base-url",
            "https://openrouter.ai/api/v1/",
            "--json",
            "-p",
            "TEXT hi",
          ],
          { env: cleanEnv },
        ),
      );
      expect(
        result.status,
        `D31: a zero-config genai invocation reaches the config layer (exit 3, stderr: ${result.stderr})`,
      ).toBe(3);
      expect(result.stderr, "D31: the refusal names INNERVATE_PROVIDER_KEY").toContain(
        "INNERVATE_PROVIDER_KEY",
      );
    });
  });

  it("a limits flag works with no config file", async () => {
    await withTestEnv(async (env) => {
      const cleanEnv = await cleanConfigEnv(env);
      const result = runCli(
        ["--max-turns", "1", "--json", "-p", 'TOOL echo {"msg":"x"}'],
        { env: cleanEnv },
      );
      expect(
        result.status,
        `D31: --max-turns 1 stops the run with budget_exceeded (stderr: ${result.stderr})`,
      ).toBe(9);
      const end = terminal(result.stdout);
      expect(end?.kind, "D31: the host-budget stop fails the run").toBe("run_failed");
      expect(end?.error?.code, "D31: the failure is budget_exceeded").toBe("budget_exceeded");
    });
  });

  it("CLI limits beat the config file on -p", async () => {
    await withTestEnv(async (env) => {
      const config = await writeConfig(
        env.dir,
        ['provider = "demo"', "[limits]", "max_turns = 5"].join("\n"),
      );

      const fromFile = runCli(
        ["--config", config, "--json", "-p", 'TOOL echo {"msg":"x"}'],
        { env: env.env },
      );
      expect(
        fromFile.status,
        `D31: max_turns = 5 lets the tool loop finish (stderr: ${fromFile.stderr})`,
      ).toBe(0);

      const overridden = runCli(
        ["--config", config, "--max-turns", "1", "--json", "-p", 'TOOL echo {"msg":"x"}'],
        { env: env.env },
      );
      expect(
        overridden.status,
        `D31: --max-turns 1 overrides the file's max_turns = 5 (stderr: ${overridden.stderr})`,
      ).toBe(9);
      const end = terminal(overridden.stdout);
      expect(end?.kind, "D31: the overridden budget fails the run").toBe("run_failed");
      expect(end?.error?.code, "D31: the overridden budget is budget_exceeded").toBe(
        "budget_exceeded",
      );
    });
  });

  it("refuses provider = demo with --model as an inconsistent configuration (exit 3)", async () => {
    await withTestEnv(async (env) => {
      const cleanEnv = await cleanConfigEnv(env);
      const result = runCli(
        ["--provider", "demo", "--model", "anything", "--json", "-p", "TEXT hi"],
        { env: cleanEnv },
      );
      expect(
        result.status,
        `D31: demo with a model id is refused (exit 3, stderr: ${result.stderr})`,
      ).toBe(3);
      expect(result.stderr, "D31: the diagnostic names the demo/model inconsistency").toMatch(
        /demo/i,
      );
      expect(result.stderr, "D31: the diagnostic names the demo/model inconsistency").toMatch(
        /model/i,
      );
    });
  });

  it("start accepts config-mirror flags and CLI beats the file", async () => {
    await withTestEnv(async (env) => {
      const config = await writeConfig(
        env.dir,
        ['provider = "demo"', "[limits]", "max_turns = 5"].join("\n"),
      );
      const daemon = await startDaemon(env.env, {
        config,
        extraArgs: ["--max-turns", "1"],
      });
      try {
        const result = runCli(["--json", "run", 'TOOL echo {"msg":"x"}'], { env: env.env });
        expect(
          result.status,
          `D31: start --max-turns 1 overrides the file's max_turns = 5 (stderr: ${result.stderr})`,
        ).toBe(9);
        const end = terminal(result.stdout);
        expect(end?.kind, "D31: the daemon run fails at the CLI budget").toBe("run_failed");
        expect(end?.error?.code, "D31: the daemon budget failure is budget_exceeded").toBe(
          "budget_exceeded",
        );
      } finally {
        await stopDaemon(daemon);
      }
    });
  });

  it("client commands refuse config-mirror flags with exit 2", async () => {
    await withTestEnv(async (env) => {
      const beforeStatus = runCli(["--max-turns", "1", "status"], { env: env.env });
      expect(
        beforeStatus.status,
        `D31: a config-mirror flag before a client command is a usage error (stderr: ${beforeStatus.stderr})`,
      ).toBe(2);
      expect(beforeStatus.stderr, "D31: the usage error names the rejected config flag").toContain(
        "max-turns",
      );

      const onRun = runCli(["run", "--max-turns", "1", "x"], { env: env.env });
      expect(
        onRun.status,
        `D31: a config-mirror flag on run is an unknown argument (exit 2, stderr: ${onRun.stderr})`,
      ).toBe(2);
      expect(onRun.stderr, "D31: the usage error names the rejected config flag").toContain(
        "max-turns",
      );
    });
  });

  it("accepts a structured --price flag on a run and rejects malformed JSON with exit 2", async () => {
    await withTestEnv(async (env) => {
      const cleanEnv = await cleanConfigEnv(env);
      const accepted = runCli(
        [
          "--provider",
          "demo",
          "--price",
          '{"provider":"genai","model":"openai::x","input":0}',
          "--json",
          "-p",
          "TEXT hi",
        ],
        { env: cleanEnv },
      );
      expect(
        accepted.status,
        `D31: a valid --price flag parses and the config validates (stderr: ${accepted.stderr})`,
      ).toBe(0);

      const malformed = runCli(["--price", "{oops", "-p", "TEXT hi"], { env: cleanEnv });
      expect(malformed.status, "D31: malformed --price JSON is a usage error (exit 2)").toBe(2);
      expect(malformed.stderr, "D31: the usage error names --price").toContain("--price");
    });
  });

  it("--session-store file from the CLI satisfies -p --session (D30 x D31)", async () => {
    await withTestEnv(async (env) => {
      const cleanEnv = await cleanConfigEnv(env);
      const run1 = runCli(
        ["--session-store", "file", "--session", "s1", "--json", "-p", "TEXT one"],
        { env: cleanEnv },
      );
      expect(
        run1.status,
        `D31: the first CLI-file session run exits 0 (stderr: ${run1.stderr})`,
      ).toBe(0);

      const run2 = runCli(
        ["--session-store", "file", "--session", "s1", "--json", "-p", "TEXT two"],
        { env: cleanEnv },
      );
      expect(
        run2.status,
        `D31: the continued CLI-file session run exits 0 (stderr: ${run2.stderr})`,
      ).toBe(0);
      const runId = runIdOf(run2.stdout);
      expect(runId, "D31: the continued run exposes its run_id").toBeDefined();

      const replay = runCli(["replay", runId!, "--json"], { env: cleanEnv });
      expect(replay.status, "D31: replay of the continued run succeeds").toBe(0);
      expect(
        inputMessages(replay.stdout),
        "D31: the continued run carries the first run's messages",
      ).toEqual([
        { role: "User", text: "TEXT one" },
        { role: "Assistant", text: "one" },
        { role: "User", text: "TEXT two" },
      ]);
    });
  });

  it("zero-config -p --provider genai without --provider-base-url is refused (exit 3)", async () => {
    await withTestEnv(async (env) => {
      const cleanEnv = await cleanConfigEnv(env);
      const result = withoutProviderKey(() =>
        runCli(["--provider", "genai", "--model", "openrouter::x/y", "-p", "TEXT hi"], {
          env: cleanEnv,
        }),
      );
      expect(result.status, "D34: genai without an explicit endpoint is a config error").toBe(3);
      expect(result.stderr, "D34: the diagnostic names provider_base_url").toContain("provider_base_url");
    });
  });

  it("config validate refuses present-but-empty string settings (exit 3)", async () => {
    await withTestEnv(async (env) => {
      const emptyUrl = await writeConfig(
        env.dir,
        ['provider = "genai"', 'provider_model_id = "openai::x"', 'provider_base_url = ""'].join("\n"),
      );
      const result = runCli(["config", "validate", "--config", emptyUrl], { env: env.env });
      expect(result.status, "D34: an empty provider_base_url is an error, not 'unset'").toBe(3);
      expect(result.stderr, "D34: the diagnostic names the field").toContain("provider_base_url");

      const emptyPolicy = await writeConfig(
        env.dir,
        ['provider = "demo"', 'policy_profile_path = ""'].join("\n"),
      );
      const policyResult = runCli(["config", "validate", "--config", emptyPolicy], { env: env.env });
      expect(policyResult.status, "D34: an empty policy_profile_path is an error").toBe(3);
      expect(policyResult.stderr, "D34: the diagnostic names the field").toContain("policy_profile_path");
    });
  });
});
