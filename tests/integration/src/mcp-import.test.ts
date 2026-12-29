//! MCP import (R19/D28): [[mcp_server]] servers are discovered at boot and published as
//! mcp.<server>.<tool> tools gated by policy like any other tool, with MCP error mapping and
//! D17 containment when a server is dead.

import { existsSync } from "node:fs";
import { readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { setTimeout as delay } from "node:timers/promises";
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

const FIXTURE_SERVER = fileURLToPath(new URL("./mcp-fixture-server.mjs", import.meta.url));

function mcpServerBlock(name: string, command: string, args: string[]): string[] {
  return [
    "[[mcp_server]]",
    `name = ${JSON.stringify(name)}`,
    `command = ${JSON.stringify(command)}`,
    `args = [${args.map((arg) => JSON.stringify(arg)).join(", ")}]`,
  ];
}

function fixtureConfig(dir: string, extras: string[] = []): string {
  return [
    'provider = "demo"',
    ...extras,
    ...mcpServerBlock("fixture", process.execPath, [FIXTURE_SERVER]),
  ].join("\n");
}

function parseTools(stdout: string): Array<{ name: string; description?: string }> {
  const envelope = JSON.parse(stdout.trim()) as {
    result: { tools: Array<{ name: string; description?: string }> };
  };
  return envelope.result.tools;
}

function runEvents(stdout: string): Array<Record<string, any>> {
  return stdout
    .split(/\r?\n/)
    .filter((line) => line.trim().length > 0)
    .map((line) => JSON.parse(line) as Record<string, any>)
    .filter((envelope) => envelope.type === "event")
    .map((envelope) => envelope.event as Record<string, any>);
}

function pidExists(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}

async function until(condition: () => boolean | Promise<boolean>, timeoutMs = 3000): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  for (;;) {
    if (await condition()) return;
    if (Date.now() > deadline) throw new Error("condition not met in time");
    await delay(25);
  }
}

describe("MCP import (R19/D28)", () => {
  it("lists mcp.<server>.<tool> and runs it through the daemon", async () => {
    await withTestEnv(async ({ env, dir }) => {
      const config = await writeConfig(dir, fixtureConfig(dir));
      const daemon = await startDaemon(env, { config });
      try {
        const tools = runCli(["tools", "--json"], { env });
        expect(tools.status).toBe(0);
        const names = parseTools(tools.stdout).map((tool) => tool.name);
        expect(names).toContain("mcp.fixture.echo");

        const run = runCli(
          ["--json", "run", `TOOL mcp.fixture.echo ${JSON.stringify({ msg: "hi" })}`],
          { env },
        );
        expect(run.status).toBe(0);
        const events = runEvents(run.stdout);
        const finished = events.find((event) => event.kind === "tool_finished");
        expect(finished).toBeDefined();
        expect(finished?.tool_name).toBe("mcp.fixture.echo");
        expect(finished?.result?.output).toEqual({
          content: [{ type: "text", text: "mcp-echo:hi" }],
        });

        const status = runCli(["status"], { env });
        expect(status.status, "the daemon still serves after an MCP tool call").toBe(0);
      } finally {
        await stopDaemon(daemon);
      }
    });
  });

  it("policy gates an MCP tool like any other tool and never reaches the server", async () => {
    await withTestEnv(async ({ env, dir }) => {
      const callLog = join(dir, "mcp-calls.log");
      const policy = await writePolicy(
        dir,
        [`allowed_tools = ["fs.read"]`, `allowed_roots = [${JSON.stringify(dir)}]`].join("\n"),
      );
      const config = await writeConfig(
        dir,
        fixtureConfig(dir, [`policy_profile_path = ${JSON.stringify(policy)}`]),
      );
      const mcpEnv = { ...env, MCP_CALL_LOG: callLog };
      const daemon = await startDaemon(mcpEnv, { config });
      try {
        const run = runCli(
          ["--json", "run", `TOOL mcp.fixture.echo ${JSON.stringify({ msg: "hi" })}`],
          { env: mcpEnv },
        );
        expect(run.status).toBe(0);
        const finished = runEvents(run.stdout).find((event) => event.kind === "tool_finished");
        expect(finished?.result?.output?.error?.code).toBe("policy_denied");
        expect(
          existsSync(callLog),
          "a policy-denied MCP call must never reach the server (no tools/call marker)",
        ).toBe(false);
      } finally {
        await stopDaemon(daemon);
      }
    });
  });

  it("maps an MCP isError result to tool_failed with detail.kind mcp_tool_error", async () => {
    await withTestEnv(async ({ env, dir }) => {
      const config = await writeConfig(dir, fixtureConfig(dir));
      const daemon = await startDaemon(env, { config });
      try {
        const run = runCli(
          ["--json", "run", `TOOL mcp.fixture.echo ${JSON.stringify({ msg: "fail" })}`],
          { env },
        );
        expect(run.status).toBe(0);
        const events = runEvents(run.stdout);
        const terminal = events.find((event) =>
          ["run_finished", "run_failed", "run_cancelled"].includes(event.kind as string),
        );
        expect(terminal?.kind).toBe("run_finished");
        const finished = events.find((event) => event.kind === "tool_finished");
        expect(finished?.result?.output?.error?.code).toBe("tool_failed");
        expect(finished?.result?.output?.error?.detail?.kind).toBe("mcp_tool_error");
      } finally {
        await stopDaemon(daemon);
      }
    });
  });

  it("a dead MCP server never takes the daemon down and publishes no tools (D17)", async () => {
    await withTestEnv(async ({ env, dir }) => {
      const config = await writeConfig(
        dir,
        [
          'provider = "demo"',
          ...mcpServerBlock("dead", process.execPath, ["-e", "process.exit(1)"]),
        ].join("\n"),
      );
      const daemon = await startDaemon(env, { config });
      try {
        const status = runCli(["status"], { env });
        expect(status.status, "the daemon serves despite a dead MCP server").toBe(0);

        const tools = runCli(["tools", "--json"], { env });
        expect(tools.status).toBe(0);
        const names = parseTools(tools.stdout).map((tool) => tool.name);
        expect(names.filter((name) => name.startsWith("mcp.dead."))).toEqual([]);
      } finally {
        await stopDaemon(daemon);
      }
    });
  });

  it("stop reaps the fixture MCP server process", async () => {
    await withTestEnv(async ({ env, dir }) => {
      const pidFile = join(dir, "fixture.pid");
      await writeFile(pidFile, "");
      const mcpEnv = { ...env, MCP_PID_FILE: pidFile };
      const config = await writeConfig(dir, fixtureConfig(dir));
      const daemon = await startDaemon(mcpEnv, { config });
      try {
        await until(async () => {
          try {
            return (await readFile(pidFile, "utf8")).trim().length > 0;
          } catch {
            return false;
          }
        });
        const fixturePid = Number.parseInt((await readFile(pidFile, "utf8")).trim(), 10);
        expect(Number.isInteger(fixturePid) && fixturePid > 0).toBe(true);
        expect(pidExists(fixturePid)).toBe(true);

        await stopDaemon(daemon);
        await until(() => !pidExists(fixturePid), 3000);
      } finally {
        daemon.kill();
      }
    });
  });
});
