import { afterAll, describe, expect, it } from "vitest";
import {
  killAllDaemons,
  runCli,
  startDaemon,
  withTestEnv,
  writeConfig,
  writePolicy,
} from "./helpers.js";

afterAll(() => killAllDaemons());

describe("run command (R24/R29)", () => {
  it("streams text to stdout and progress to stderr", async () => {
    await withTestEnv(async ({ env }) => {
      const daemon = await startDaemon(env);
      try {
        const result = runCli(["run", "TEXT hello world"], { env });
        expect(result.status).toBe(0);
        // stdout carries only the rendered result.
        expect(result.stdout).toBe("hello world");
        expect(result.stdout).not.toContain("innervate:");
        // progress is on stderr (here a plain text run has none, but errors never go to stdout).
      } finally {
        daemon.kill();
      }
    });
  });

  it("tool progress goes to stderr, the answer to stdout", async () => {
    await withTestEnv(async ({ env }) => {
      const daemon = await startDaemon(env);
      try {
        const result = runCli(["run", 'TOOL echo {"msg":"hi"}'], { env });
        expect(result.status).toBe(0);
        expect(result.stdout).toBe("done");
        expect(result.stderr).toContain("running echo");
        expect(result.stdout).not.toContain("running echo");
      } finally {
        daemon.kill();
      }
    });
  });

  it("--json emits NDJSON where every envelope carries schema_version", async () => {
    await withTestEnv(async ({ env }) => {
      const daemon = await startDaemon(env);
      try {
        const result = runCli(["--json", "run", 'TOOL echo {"msg":"hi"}'], { env });
        expect(result.status).toBe(0);
        const lines = result.stdout.trim().split("\n").filter((l) => l.trim().length > 0);
        expect(lines.length).toBeGreaterThan(0);
        for (const line of lines) {
          const envelope = JSON.parse(line);
          expect(envelope.schema_version).toBe(1);
          expect(typeof envelope.type).toBe("string");
        }
        // The last line is a terminal event.
        const last = JSON.parse(lines[lines.length - 1]);
        expect(["run_finished", "run_failed", "run_cancelled"]).toContain(last.event.kind);
        // Human progress never interleaves on stdout in --json mode.
        expect(result.stdout).not.toContain("running echo");
      } finally {
        daemon.kill();
      }
    });
  });

  it("an unknown tool is capability_missing (exit 7)", async () => {
    await withTestEnv(async ({ env }) => {
      const daemon = await startDaemon(env);
      try {
        const result = runCli(["--json", "run", "TOOL nosuch {}"], { env });
        expect(result.status).toBe(7);
        expect(result.stdout).toContain("capability_missing");
        expect(result.stdout).not.toContain("policy_denied");
      } finally {
        daemon.kill();
      }
    });
  });

  it("a tool excluded by policy is a policy_denied result, distinct from missing", async () => {
    await withTestEnv(async ({ env, dir }) => {
      const policy = await writePolicy(dir, 'allowed_tools = ["secret"]\n');
      const config = await writeConfig(dir, `policy_profile_path = "${policy}"\n`);
      const daemon = await startDaemon(env, { config });
      try {
        const result = runCli(["--json", "run", 'TOOL echo {"msg":"hi"}'], { env });
        // R20 amended (D22): the refusal is the call's result, so the run completes.
        expect(result.status).toBe(0);
        expect(result.stdout).toContain("policy_denied");
        expect(result.stdout).not.toContain("capability_missing");
      } finally {
        daemon.kill();
      }
    });
  });

  it("approval required + non-interactive stdin reports approval_required in the result", async () => {
    await withTestEnv(async ({ env, dir }) => {
      const policy = await writePolicy(dir, "require_approval = true\n");
      const config = await writeConfig(dir, `policy_profile_path = "${policy}"\n`);
      const daemon = await startDaemon(env, { config });
      try {
        const result = runCli(["--json", "run", 'TOOL echo {"msg":"hi"}'], { env, stdin: "" });
        // The refusal is the call's result (D22); the run itself completes.
        expect(result.status).toBe(0);
        expect(result.stdout).toContain("approval_required");
      } finally {
        daemon.kill();
      }
    });
  });

  it("redacts a secret tool output — the raw value never appears", async () => {
    await withTestEnv(async ({ env }) => {
      const daemon = await startDaemon(env);
      try {
        const result = runCli(["--json", "run", "TOOL secret {}"], { env });
        expect(result.status).toBe(0);
        expect(result.stdout).toContain("redacted");
        expect(result.stdout).not.toContain("s3cr3t-value-never-leak");
        expect(result.stdout).not.toContain("s3cr3t");
      } finally {
        daemon.kill();
      }
    });
  });

  it("a multi-call turn starts and finishes in declared order (R23)", async () => {
    await withTestEnv(async ({ env }) => {
      const daemon = await startDaemon(env);
      try {
        const prompt = `TOOLS ${JSON.stringify([
          { name: "echo", arguments: { msg: "a" } },
          { name: "echo", arguments: { msg: "b" } },
        ])}`;
        const result = runCli(["--json", "run", prompt], { env });
        expect(result.status).toBe(0);

        const events = result.stdout
          .trim()
          .split("\n")
          .filter((line) => line.trim().length > 0)
          .map((line) => JSON.parse(line))
          .filter((envelope) => envelope.type === "event")
          .map((envelope) => envelope.event as Record<string, unknown>);

        const relevant = events.filter((event) =>
          ["tool_call_ready", "tool_started", "tool_finished"].includes(event.kind as string),
        );
        expect(relevant.map((event) => event.kind)).toEqual([
          "tool_call_ready",
          "tool_call_ready",
          "tool_started",
          "tool_started",
          "tool_finished",
          "tool_finished",
        ]);

        const ids = (kind: string) =>
          events.filter((event) => event.kind === kind).map((event) => event.call_id);
        const declared = ["demo-0-echo", "demo-1-echo"];
        expect(ids("tool_call_ready")).toEqual(declared);
        expect(ids("tool_started")).toEqual(declared);
        expect(ids("tool_finished")).toEqual(declared);
        expect(events[events.length - 1].kind).toBe("run_finished");
      } finally {
        daemon.kill();
      }
    });
  });
});
