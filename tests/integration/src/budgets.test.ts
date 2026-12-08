//! Budgets and deadlines (R23/R25): every operational limit the host can configure must stop the
//! run with `budget_exceeded` and exit 9 (D18), and must do so *before* more work happens.

import { describe, expect, it } from "vitest";

import { runCli, startDaemon, stopDaemon, withTestEnv, writeConfig, writePolicy } from "./helpers";

/** The NDJSON envelopes of a `run --json` invocation. */
function envelopes(stdout: string): Array<Record<string, any>> {
  return stdout
    .split(/\r?\n/)
    .filter((line) => line.trim().length > 0)
    .map((line) => JSON.parse(line) as Record<string, any>);
}

/** The run's events, in order. */
function events(stdout: string): Array<Record<string, any>> {
  return envelopes(stdout)
    .filter((envelope) => envelope.type === "event")
    .map((envelope) => envelope.event as Record<string, any>);
}

function terminal(stdout: string): Record<string, any> | undefined {
  return events(stdout).find((event) =>
    ["run_finished", "run_failed", "run_cancelled"].includes(event.kind as string),
  );
}

function kinds(stdout: string): string[] {
  return events(stdout).map((event) => event.kind as string);
}

describe("budgets and deadlines (R23/R25)", () => {
  it("refuses a multi-call batch that would exceed max_tool_calls, before executing any of it", async () => {
    await withTestEnv(async (env) => {
      const policy = await writePolicy(env.dir, `allowed_tools = ["echo"]\n`);
      const config = await writeConfig(
        env.dir,
        [
          'provider = "demo"',
          `policy_profile_path = ${JSON.stringify(policy)}`,
          "[limits]",
          "max_tool_calls = 1",
        ].join("\n"),
      );
      const daemon = await startDaemon(env.env, { config });
      try {
        const prompt = `TOOLS ${JSON.stringify([
          { name: "echo", arguments: { msg: "a" } },
          { name: "echo", arguments: { msg: "b" } },
        ])}`;
        const result = runCli(["--json", "run", prompt], { env: env.env });

        // R23: the batch is admitted as a whole, so the cap refuses it before the first call.
        expect(result.status, "R23: a batch over the tool-call budget exits 9 (D18)").toBe(9);
        const end = terminal(result.stdout);
        expect(end?.kind, "R23: the run fails").toBe("run_failed");
        expect(end?.error?.code, "R23: the failure is budget_exceeded").toBe("budget_exceeded");
        expect(
          kinds(result.stdout).filter((kind) => kind === "tool_started"),
          "R23: nothing in the refused batch executes",
        ).toEqual([]);
      } finally {
        await stopDaemon(daemon);
      }
    });
  });

  it("stops at max_turns after the turn that reached it", async () => {
    await withTestEnv(async (env) => {
      const policy = await writePolicy(env.dir, `allowed_tools = ["echo"]\n`);
      const config = await writeConfig(
        env.dir,
        [
          'provider = "demo"',
          `policy_profile_path = ${JSON.stringify(policy)}`,
          "[limits]",
          "max_turns = 1",
        ].join("\n"),
      );
      const daemon = await startDaemon(env.env, { config });
      try {
        const result = runCli(["--json", "run", 'TOOL echo {"msg":"x"}'], { env: env.env });

        expect(result.status, "R25: reaching the turn budget exits 9").toBe(9);
        const end = terminal(result.stdout);
        expect(end?.error?.code, "R25: the turn budget reports budget_exceeded").toBe(
          "budget_exceeded",
        );
        // The one admitted turn still ran: the budget stops the *next* turn, not this one.
        expect(
          kinds(result.stdout).filter((kind) => kind === "tool_finished").length,
          "R25: the turn that reached the limit completed its work",
        ).toBe(1);
      } finally {
        await stopDaemon(daemon);
      }
    });
  });

  it("refuses max_outstanding_calls = 0 as a config error at startup", async () => {
    await withTestEnv(async (env) => {
      const config = await writeConfig(
        env.dir,
        ['provider = "demo"', "[limits]", "max_outstanding_calls = 0"].join("\n"),
      );
      const result = runCli(["start", "--config", config], { env: env.env, timeoutMs: 5_000 });

      expect(result.status, "R20: an invalid in-flight cap is a config error (exit 3)").toBe(3);
      expect(result.stderr, "R20: the message names the offending setting").toContain(
        "max_outstanding_calls",
      );
    });
  });

  it("enforces run_deadline_ms even when the per-tool deadline is longer", async () => {
    await withTestEnv(async (env) => {
      const policy = await writePolicy(env.dir, `allowed_tools = ["slow"]\n`);
      const config = await writeConfig(
        env.dir,
        [
          'provider = "demo"',
          `policy_profile_path = ${JSON.stringify(policy)}`,
          "[limits]",
          "run_deadline_ms = 100",
          "tool_deadline_ms = 5000",
        ].join("\n"),
      );
      const daemon = await startDaemon(env.env, { config });
      try {
        const result = runCli(["--json", "run", 'TOOL slow {"ms": 5000}'], { env: env.env });

        // R23: the run boundary wins over a longer per-tool deadline.
        expect(result.status, "R23: the run deadline exits 9").toBe(9);
        expect(
          terminal(result.stdout)?.error?.code,
          "R23: the run deadline reports budget_exceeded",
        ).toBe("budget_exceeded");
        expect(
          kinds(result.stdout).includes("tool_finished"),
          "R23: the slow tool did not finish",
        ).toBe(false);
      } finally {
        await stopDaemon(daemon);
      }
    });
  });

  it("classifies a per-tool deadline as a tool_failed result, not as a budget", async () => {
    await withTestEnv(async (env) => {
      const policy = await writePolicy(env.dir, `allowed_tools = ["slow"]\n`);
      const config = await writeConfig(
        env.dir,
        [
          'provider = "demo"',
          `policy_profile_path = ${JSON.stringify(policy)}`,
          "[limits]",
          "tool_deadline_ms = 50",
        ].join("\n"),
      );
      const daemon = await startDaemon(env.env, { config });
      try {
        const result = runCli(["--json", "run", 'TOOL slow {"ms": 5000}'], { env: env.env });

        // A tool deadline is the tool's failure, reported as its result (D22); the run goes on.
        expect(result.status, "R23: a tool past its own deadline no longer fails the run").toBe(0);
        const refusal = events(result.stdout).find((event) => event.kind === "tool_finished");
        expect(
          refusal?.result?.output?.error?.code,
          "R23: a per-tool deadline is tool_failed, not budget_exceeded",
        ).toBe("tool_failed");
      } finally {
        await stopDaemon(daemon);
      }
    });
  });

  it("keeps declared order with a serial in-flight cap", async () => {
    await withTestEnv(async (env) => {
      const policy = await writePolicy(env.dir, `allowed_tools = ["echo"]\n`);
      const config = await writeConfig(
        env.dir,
        [
          'provider = "demo"',
          `policy_profile_path = ${JSON.stringify(policy)}`,
          "[limits]",
          "max_outstanding_calls = 1",
        ].join("\n"),
      );
      const daemon = await startDaemon(env.env, { config });
      try {
        const prompt = `TOOLS ${JSON.stringify([
          { name: "echo", arguments: { msg: "a" } },
          { name: "echo", arguments: { msg: "b" } },
        ])}`;
        const result = runCli(["--json", "run", prompt], { env: env.env });
        expect(result.status, "R23: a serial batch still completes").toBe(0);

        const finished = events(result.stdout)
          .filter((event) => event.kind === "tool_finished")
          .map((event) => event.call_id);
        expect(finished, "R23: commit order is the declared order").toEqual([
          "demo-0-echo",
          "demo-1-echo",
        ]);
      } finally {
        await stopDaemon(daemon);
      }
    });
  });
});
