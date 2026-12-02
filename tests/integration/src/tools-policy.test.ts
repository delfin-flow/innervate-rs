//! `tools --policy-profile` (R12/R13): the published catalogue is the profile's view, not the
//! daemon's whole registry — and a profile that cannot be read is a typed error, never a silent
//! full catalogue.

import { describe, expect, it } from "vitest";

import {
  ProtocolSocket,
  SCHEMA_VERSION,
  runCli,
  startDaemon,
  withTestEnv,
  writeConfig,
  writePolicy,
} from "./helpers";

interface ToolEntry {
  name: string;
  description: string;
}

interface ToolsResult {
  tools: ToolEntry[];
}

/** Parse the `{ schema_version, type: "result", result: { tools, … } }` envelope of `tools --json`. */
function parseTools(stdout: string): ToolsResult {
  return (JSON.parse(stdout.trim()) as { result: ToolsResult }).result;
}

describe("tools.list policy profile (R12/R13)", () => {
  it("a profile narrows the published catalogue to what that run could use", async () => {
    await withTestEnv(async (env) => {
      const policy = await writePolicy(
        env.dir,
        `allowed_tools = ["fs.read", "echo"]\nallowed_roots = [${JSON.stringify(env.dir)}]\n`,
      );
      const config = await writeConfig(env.dir, `policy_profile_path = "${policy}"\n`);
      const daemon = await startDaemon(env.env, { config });

      const result = runCli(["tools", "--policy-profile", policy, "--json"], { env: env.env });
      expect(result.status).toBe(0);
      const names = parseTools(result.stdout)
        .tools.map((tool) => tool.name)
        .sort();
      expect(names).toEqual(["echo", "fs.read"]);

      daemon.kill();
    });
  });

  it("without a profile the whole catalogue is published", async () => {
    await withTestEnv(async (env) => {
      const daemon = await startDaemon(env.env);
      const result = runCli(["tools", "--json"], { env: env.env });
      expect(result.status).toBe(0);
      const names = parseTools(result.stdout).tools.map((tool) => tool.name);
      expect(names).toContain("echo");
      expect(names).toContain("fs.read");
      expect(names.length).toBeGreaterThan(2);
      daemon.kill();
    });
  });

  it("an unreadable profile is a typed error, never the full catalogue", async () => {
    await withTestEnv(async (env) => {
      const daemon = await startDaemon(env.env);
      const result = runCli(["tools", "--policy-profile", `${env.dir}/missing.toml`, "--json"], {
        env: env.env,
      });
      expect(result.status).not.toBe(0);
      expect(result.stdout).toBe("");
      expect(result.stderr).toMatch(/internal|policy|profile/i);
      daemon.kill();
    });
  });

  it("the socket answers the same filtered view directly", async () => {
    await withTestEnv(async (env) => {
      const policy = await writePolicy(env.dir, `allowed_tools = ["echo"]\n`);
      const daemon = await startDaemon(env.env);
      const sock = await ProtocolSocket.connect(daemon.socketPath);
      await sock.handshake();
      await sock.send({
        schema_version: SCHEMA_VERSION,
        type: "request",
        id: 1,
        method: "tools.list",
        params: { policy_profile: policy },
      });
      const reply = await sock.read();
      expect(reply.type).toBe("result");
      const result = (reply as { result: ToolsResult }).result;
      expect(result.tools.map((tool) => tool.name)).toEqual(["echo"]);
      sock.close();
      daemon.kill();
    });
  });
});
