//! Tools through the daemon (R12–R18): the real `fs.*`, `process.run`, `git.read` and `http.get`
//! families behind the same authorise-then-execute pipeline, exercised over the socket.

import { execFileSync } from "node:child_process";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import path from "node:path";
import { describe, expect, it } from "vitest";

import {
  hasCommand,
  runCli,
  startDaemon,
  stopDaemon,
  withTestEnv,
  writeConfig,
  writePolicy,
} from "./helpers";

function events(stdout: string): Array<Record<string, any>> {
  return stdout
    .split(/\r?\n/)
    .filter((line) => line.trim().length > 0)
    .map((line) => JSON.parse(line) as Record<string, any>)
    .filter((envelope) => envelope.type === "event")
    .map((envelope) => envelope.event as Record<string, any>);
}

function terminal(stdout: string): Record<string, any> | undefined {
  return events(stdout).find((event) =>
    ["run_finished", "run_failed", "run_cancelled"].includes(event.kind as string),
  );
}

describe("tools through the daemon (R12–R18)", () => {
  it.skipIf(!hasCommand("git"))(
    "reads a repository inside the allowed root with git.read",
    async () => {
      await withTestEnv(async (env) => {
        const repo = path.join(env.dir, "repo");
        await mkdir(repo, { recursive: true });
        const gitEnv = {
          ...process.env,
          GIT_CONFIG_NOSYSTEM: "1",
          GIT_CONFIG_GLOBAL: path.join(env.dir, "gitconfig"),
        };
        const git = (args: string[]) =>
          execFileSync("git", args, { cwd: repo, env: gitEnv, encoding: "utf8" });

        // Pin the branch name: without it git prints the 'master' default-branch hint.
        git(["-c", "init.defaultBranch=main", "init"]);
        git(["config", "user.name", "Integration Test"]);
        git(["config", "user.email", "integration@example.invalid"]);
        await writeFile(path.join(repo, "README.md"), "fixture\n");
        git(["add", "README.md"]);
        git(["-c", "commit.gpgsign=false", "commit", "-m", "initial"]);
        const policy = await writePolicy(
          env.dir,
          [
            `allowed_roots = [${JSON.stringify(repo)}]`,
            `allowed_tools = ["git.read"]`,
            `allowed_executables = ["git"]`,
          ].join("\n"),
        );
        const config = await writeConfig(
          env.dir,
          ['provider = "demo"', `policy_profile_path = ${JSON.stringify(policy)}`].join("\n"),
        );
        const daemon = await startDaemon(env.env, { config });
        try {
          const result = runCli(
            ["--json", "run", `TOOL git.read ${JSON.stringify({ path: repo, verb: "log" })}`],
            { env: env.env },
          );
          expect(result.status, "R12: git.read status in an allowed repository succeeds").toBe(0);
          expect(result.stdout, "R12: the log names the fixture commit").toContain("initial");
        } finally {
          await stopDaemon(daemon);
        }
      });
    },
  );

  it("denies process.run before execution when its executable is not allow-listed", async () => {
    await withTestEnv(async (env) => {
      const policy = await writePolicy(
        env.dir,
        ['allowed_tools = ["process.run"]', "allowed_executables = []"].join("\n"),
      );
      const config = await writeConfig(
        env.dir,
        ['provider = "demo"', `policy_profile_path = ${JSON.stringify(policy)}`].join("\n"),
      );
      const daemon = await startDaemon(env.env, { config });
      try {
        const result = runCli(
          ["--json", "run", `TOOL process.run ${JSON.stringify({ argv: ["/bin/echo", "hi"], cwd: env.dir })}`],
          { env: env.env },
        );

        // R20 amended (D22): the refusal is the call's result and the run completes.
        expect(result.status, "R16: a refused executable no longer fails the run").toBe(0);
        const refusal = events(result.stdout).find((event) => event.kind === "tool_finished");
        expect(refusal?.result?.output?.error?.code, "R16: the refusal is policy_denied").toBe(
          "policy_denied",
        );
      } finally {
        await stopDaemon(daemon);
      }
    });
  });

  it("refuses loopback egress as a policy denial, not a tool failure", async () => {
    await withTestEnv(async (env) => {
      const policy = await writePolicy(
        env.dir,
        [
          'allowed_tools = ["http.get"]',
          "network_allowed = true",
          'allowed_hosts = ["127.0.0.1"]',
          "allow_plaintext_http = true",
        ].join("\n"),
      );
      const config = await writeConfig(
        env.dir,
        ['provider = "demo"', `policy_profile_path = ${JSON.stringify(policy)}`].join("\n"),
      );
      const daemon = await startDaemon(env.env, { config });
      try {
        const result = runCli(
          ["--json", "run", `TOOL http.get ${JSON.stringify({ url: "http://127.0.0.1:1/" })}`],
          { env: env.env },
        );

        // R20 amended (D22): refused egress is the call's result; the run completes.
        expect(result.status, "R18: refused egress no longer fails the run").toBe(0);
        const refusal = events(result.stdout).find((event) => event.kind === "tool_finished");
        expect(
          refusal?.result?.output?.error?.code,
          "R18: a non-public address is policy_denied at connect time",
        ).toBe("policy_denied");
      } finally {
        await stopDaemon(daemon);
      }
    });
  });

  it("confines fs.write to allowed_roots", async () => {
    await withTestEnv(async (env) => {
      const root = path.join(env.dir, "allowed");
      await mkdir(root, { recursive: true });
      const inside = path.join(root, "inside.txt");
      const outside = path.join(env.dir, "outside.txt");
      const policy = await writePolicy(
        env.dir,
        [
          `allowed_roots = [${JSON.stringify(root)}]`,
          'allowed_tools = ["fs.write"]',
          "max_write_bytes = 1024",
        ].join("\n"),
      );
      const config = await writeConfig(
        env.dir,
        ['provider = "demo"', `policy_profile_path = ${JSON.stringify(policy)}`].join("\n"),
      );
      const daemon = await startDaemon(env.env, { config });
      try {
        const denied = runCli(
          ["--json", "run", `TOOL fs.write ${JSON.stringify({ path: outside, contents: "x" })}`],
          { env: env.env },
        );
        // R20 amended (D22): a refused write is the call's result; the run completes.
        expect(denied.status, "R15: a refused write no longer fails the run").toBe(0);
        expect(
          events(denied.stdout).find((event) => event.kind === "tool_finished")?.result?.output
            ?.error?.code,
          "R15: the refusal is policy_denied",
        ).toBe("policy_denied");

        const allowed = runCli(
          ["--json", "run", `TOOL fs.write ${JSON.stringify({ path: inside, contents: "inside-bytes" })}`],
          { env: env.env },
        );
        expect(allowed.status, "R12: a write inside the roots succeeds").toBe(0);
        expect(
          await readFile(inside, "utf8").catch(() => "<missing>"),
          "R12: the file holds exactly the written bytes",
        ).toBe("inside-bytes");
        expect(
          await readFile(outside, "utf8").catch(() => "<missing>"),
          "R15: the denied write left nothing behind",
        ).toBe("<missing>");
      } finally {
        await stopDaemon(daemon);
      }
    });
  });
});
