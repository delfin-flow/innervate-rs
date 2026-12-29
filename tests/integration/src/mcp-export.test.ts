//! MCP export (R19/D28): `innervate mcp serve` publishes registered innervate tools over a
//! stdio MCP server. Policy narrows both the catalogue and calls; failures are MCP isError
//! results with the innervate error code; an escape attempt is a typed refusal.

import { spawn, type ChildProcess } from "node:child_process";
import { mkdir, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { afterAll, describe, expect, it } from "vitest";
import {
  innervateBin,
  withTestEnv,
  writeConfig,
  writePolicy,
} from "./helpers.js";

interface PendingRequest {
  resolve: (value: any) => void;
  reject: (error: Error) => void;
  timer: NodeJS.Timeout;
}

class McpStdioClient {
  private readonly child: ChildProcess;
  private readonly pending = new Map<number, PendingRequest>();
  private nextId = 1;
  private buffer = "";
  private stderr = "";
  private exited = false;

  constructor(args: string[], opts: { env?: Record<string, string>; cwd?: string } = {}) {
    this.child = spawn(innervateBin(), args, {
      cwd: opts.cwd,
      env: { ...process.env, ...opts.env },
      stdio: ["pipe", "pipe", "pipe"],
    });

    this.child.stderr?.on("data", (chunk: Buffer) => {
      this.stderr += chunk.toString();
    });

    this.child.stdout?.on("data", (chunk: Buffer) => {
      this.buffer += chunk.toString();
      for (;;) {
        const newline = this.buffer.indexOf("\n");
        if (newline < 0) return;
        const line = this.buffer.slice(0, newline).trim();
        this.buffer = this.buffer.slice(newline + 1);
        if (!line) continue;
        let message: any;
        try {
          message = JSON.parse(line);
        } catch {
          continue;
        }
        if (typeof message.id === "number" && this.pending.has(message.id)) {
          const waiter = this.pending.get(message.id)!;
          this.pending.delete(message.id);
          clearTimeout(waiter.timer);
          if (message.error) {
            waiter.reject(new Error(`MCP error: ${JSON.stringify(message.error)}`));
          } else {
            waiter.resolve(message.result);
          }
        }
      }
    });

    this.child.stdin?.on("error", () => {
      /* the exit handler reports the failure with stderr */
    });

    const failAll = (reason: string) => {
      this.exited = true;
      for (const [id, waiter] of this.pending) {
        this.pending.delete(id);
        clearTimeout(waiter.timer);
        waiter.reject(new Error(`${reason}\nstderr:\n${this.stderr}`));
      }
    };

    this.child.on("error", (error) => failAll(`cannot spawn mcp serve: ${error.message}`));
    this.child.on("exit", (code, signal) =>
      failAll(`mcp serve exited early (code ${code}, signal ${signal})`),
    );
  }

  request(method: string, params?: unknown, timeoutMs = 10_000): Promise<any> {
    if (this.exited) {
      return Promise.reject(new Error(`mcp serve already exited\nstderr:\n${this.stderr}`));
    }
    const id = this.nextId;
    this.nextId += 1;
    const message: Record<string, unknown> = { jsonrpc: "2.0", id, method };
    if (params !== undefined) message.params = params;
    const line = `${JSON.stringify(message)}\n`;

    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        if (this.pending.delete(id)) {
          reject(new Error(`timed out waiting for ${method}\nstderr:\n${this.stderr}`));
        }
      }, timeoutMs);
      this.pending.set(id, { resolve, reject, timer });
      this.child.stdin?.write(line, (error) => {
        if (!error) return;
        const waiter = this.pending.get(id);
        if (waiter) {
          this.pending.delete(id);
          clearTimeout(waiter.timer);
          waiter.reject(
            new Error(`cannot write ${method} to mcp serve: ${error.message}\nstderr:\n${this.stderr}`),
          );
        }
      });
    });
  }

  notify(method: string, params?: unknown): void {
    const message: Record<string, unknown> = { jsonrpc: "2.0", method };
    if (params !== undefined) message.params = params;
    this.child.stdin?.write(`${JSON.stringify(message)}\n`);
  }

  async initialize(): Promise<any> {
    const result = await this.request("initialize", {
      protocolVersion: "2024-11-05",
      capabilities: {},
      clientInfo: { name: "innervate-it", version: "0.1.0" },
    });
    this.notify("notifications/initialized");
    return result;
  }

  close(): void {
    for (const [id, waiter] of this.pending) {
      this.pending.delete(id);
      clearTimeout(waiter.timer);
      waiter.reject(new Error("client closed"));
    }
    try {
      this.child.stdin?.end();
    } catch {
      /* already closed */
    }
    try {
      if (this.child.exitCode === null && this.child.signalCode === null) {
        this.child.kill("SIGTERM");
      }
    } catch {
      /* already gone */
    }
  }
}

function toolNames(listResult: any): string[] {
  return Array.isArray(listResult?.tools)
    ? listResult.tools.map((tool: any) => String(tool?.name))
    : [];
}

function textOf(callResult: any): string {
  if (!Array.isArray(callResult?.content)) return "";
  return callResult.content
    .filter((item: any) => item?.type === "text" && typeof item.text === "string")
    .map((item: any) => item.text as string)
    .join("\n");
}

async function sandboxPolicy(dir: string, sandboxRoot: string): Promise<string> {
  return writePolicy(
    dir,
    [
      `allowed_tools = ["fs.read"]`,
      `allowed_roots = [${JSON.stringify(sandboxRoot)}]`,
    ].join("\n"),
  );
}

describe("MCP export (R19/D28)", () => {
  it("handshakes and lists a registered tool with its description and input schema", async () => {
    await withTestEnv(async ({ env, dir }) => {
      const sandboxRoot = join(dir, "sandbox");
      await mkdir(sandboxRoot, { recursive: true });
      await writeFile(join(sandboxRoot, "input.txt"), "sandbox bytes", "utf8");
      const policy = await sandboxPolicy(dir, sandboxRoot);
      const config = await writeConfig(
        dir,
        ['provider = "demo"', `policy_profile_path = ${JSON.stringify(policy)}`].join("\n"),
      );

      const client = new McpStdioClient(["mcp", "serve", "--config", config], {
        env,
        cwd: sandboxRoot,
      });
      try {
        const init = await client.initialize();
        expect(init).toBeTruthy();
        expect(typeof init.protocolVersion).toBe("string");
        expect(init.capabilities).toBeTruthy();
        expect(init.serverInfo).toBeTruthy();

        const list = await client.request("tools/list", {});
        const read = Array.isArray(list?.tools)
          ? list.tools.find((tool: any) => tool?.name === "fs.read")
          : undefined;
        expect(read, "tools/list publishes fs.read").toBeDefined();
        expect(typeof read.description).toBe("string");
        expect(read.description.length).toBeGreaterThan(0);
        expect(read.description).toContain("Read one text file");
        expect(read.inputSchema).toMatchObject({
          type: "object",
          properties: { path: { type: "string" } },
        });
        expect(read.inputSchema.required).toContain("path");
      } finally {
        client.close();
      }
    });
  });

  it("tools/call runs the registered tool and returns its result as MCP text", async () => {
    await withTestEnv(async ({ env, dir }) => {
      const sandboxRoot = join(dir, "sandbox");
      await mkdir(sandboxRoot, { recursive: true });
      const contents = "export-sandbox-bytes-42";
      await writeFile(join(sandboxRoot, "input.txt"), contents, "utf8");
      const policy = await sandboxPolicy(dir, sandboxRoot);
      const config = await writeConfig(
        dir,
        ['provider = "demo"', `policy_profile_path = ${JSON.stringify(policy)}`].join("\n"),
      );

      const client = new McpStdioClient(["mcp", "serve", "--config", config], {
        env,
        cwd: sandboxRoot,
      });
      try {
        await client.initialize();
        const result = await client.request("tools/call", {
          name: "fs.read",
          arguments: { path: "input.txt" },
        });
        expect(result.isError ?? false, "a successful call is not an MCP error").toBe(false);
        const text = textOf(result);
        expect(text).toContain(contents);
      } finally {
        client.close();
      }
    });
  });

  it("--policy-profile narrows both tools/list and tools/call", async () => {
    await withTestEnv(async ({ env, dir }) => {
      const sandboxRoot = join(dir, "sandbox");
      await mkdir(sandboxRoot, { recursive: true });
      await writeFile(join(sandboxRoot, "input.txt"), "policy bytes", "utf8");
      const configPolicy = await sandboxPolicy(dir, sandboxRoot);
      const config = await writeConfig(
        dir,
        ['provider = "demo"', `policy_profile_path = ${JSON.stringify(configPolicy)}`].join("\n"),
      );
      const overridePolicy = join(dir, "list-only.toml");
      await writeFile(
        overridePolicy,
        [
          `allowed_tools = ["fs.list"]`,
          `allowed_roots = [${JSON.stringify(sandboxRoot)}]`,
        ].join("\n"),
        "utf8",
      );

      const client = new McpStdioClient(
        ["mcp", "serve", "--config", config, "--policy-profile", overridePolicy],
        { env, cwd: sandboxRoot },
      );
      try {
        await client.initialize();
        const list = await client.request("tools/list", {});
        const names = toolNames(list);
        expect(names).not.toContain("fs.read");
        expect(names).toContain("fs.list");

        const result = await client.request("tools/call", {
          name: "fs.read",
          arguments: { path: "input.txt" },
        });
        expect(result.isError).toBe(true);
        expect(textOf(result)).toContain("policy_denied");
      } finally {
        client.close();
      }
    });
  });

  it("an escape attempt outside allowed_roots is a typed refusal, never file contents", async () => {
    await withTestEnv(async ({ env, dir }) => {
      const sandboxRoot = join(dir, "sandbox");
      await mkdir(sandboxRoot, { recursive: true });
      const secretContents = "outside-secret-never-leak";
      const outside = join(dir, "outside.txt");
      await writeFile(outside, secretContents, "utf8");
      const policy = await sandboxPolicy(dir, sandboxRoot);
      const config = await writeConfig(
        dir,
        ['provider = "demo"', `policy_profile_path = ${JSON.stringify(policy)}`].join("\n"),
      );

      const client = new McpStdioClient(["mcp", "serve", "--config", config], {
        env,
        cwd: sandboxRoot,
      });
      try {
        await client.initialize();
        const result = await client.request("tools/call", {
          name: "fs.read",
          arguments: { path: outside },
        });
        expect(result.isError).toBe(true);
        const text = textOf(result);
        expect(text).toContain("policy_denied");
        expect(text).not.toContain(secretContents);
      } finally {
        client.close();
      }
    });
  });
});
