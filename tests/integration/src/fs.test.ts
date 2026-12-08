import { afterAll, describe, expect, it } from "vitest";
import { mkdir, symlink, writeFile } from "node:fs/promises";
import { join } from "node:path";
import {
  killAllDaemons,
  runCli,
  startDaemon,
  withTestEnv,
  writeConfig,
  writePolicy,
} from "./helpers.js";

afterAll(() => killAllDaemons());

/** The terminal event of a JSON run, plus every tool result it published. */
function jsonRun(prompt: string, env: Record<string, string>) {
  const result = runCli(["--json", "run", prompt], { env });
  const envelopes = result.stdout
    .trim()
    .split("\n")
    .filter((line) => line.trim().length > 0)
    .map((line) => JSON.parse(line) as Record<string, never>);
  const terminal = envelopes[envelopes.length - 1] as unknown as {
    event: { kind: string; error?: { code?: string; detail?: { kind?: string } } };
  };
  const events = envelopes
    .filter((envelope) => (envelope as unknown as { type: string }).type === "event")
    .map((envelope) => (envelope as unknown as { event: Record<string, unknown> }).event);
  const results = events.filter((event) => event.kind === "tool_finished");
  return { status: result.status, terminal, results };
}

/** A per-test fixture root, well outside the run's base directory. */
async function fixture(dir: string, name: string): Promise<string> {
  const root = join(dir, name);
  await mkdir(root, { recursive: true });
  return root;
}

describe("fs.* tools through the daemon (R12–R15)", () => {
  it("reads a file inside the policy's allowed root", async () => {
    await withTestEnv(async ({ env, dir }) => {
      const root = await fixture(dir, "fixture");
      const file = join(root, "a.txt");
      await writeFile(file, "inside");

      const policy = await writePolicy(dir, `allowed_roots = ["${root}"]\n`);
      const config = await writeConfig(dir, `policy_profile_path = "${policy}"\n`);
      const daemon = await startDaemon(env, { config });
      try {
        const prompt = `TOOL fs.read ${JSON.stringify({ path: file })}`;
        const run = jsonRun(prompt, env);
        expect(run.terminal.event.kind).toBe("run_finished");
        expect(run.results).toHaveLength(1);
        const output = run.results[0].result as unknown as Record<string, unknown>;
        expect((output.output as Record<string, unknown>).contents).toBe("inside");
      } finally {
        daemon.kill();
      }
    });
  });

  it("denies a read outside the allowed root with policy_denied, never tool_failed", async () => {
    await withTestEnv(async ({ env, dir }) => {
      const allowed = await fixture(dir, "allowed");
      const secret = join(dir, "secret.txt");
      await writeFile(secret, "outside");

      const policy = await writePolicy(dir, `allowed_roots = ["${allowed}"]\n`);
      const config = await writeConfig(dir, `policy_profile_path = "${policy}"\n`);
      const daemon = await startDaemon(env, { config });
      try {
        const prompt = `TOOL fs.read ${JSON.stringify({ path: secret })}`;
        const run = jsonRun(prompt, env);
        // R20 amended (D22): the refusal is the call's result, and the run completes.
        expect(run.terminal.event.kind).toBe("run_finished");
        expect(run.status).toBe(0);
        expect(run.results).toHaveLength(1);
        const refusal = run.results[0].result as unknown as {
          output: { error: { code: string } };
        };
        expect(refusal.output.error.code).toBe("policy_denied");
      } finally {
        daemon.kill();
      }
    });
  });

  it("refuses a symlink escape and caps an oversize read", async () => {
    await withTestEnv(async ({ env, dir }) => {
      const root = await fixture(dir, "allowed");
      const outside = await fixture(dir, "outside");
      await writeFile(join(outside, "secret.txt"), "outside");
      await symlink(join(outside, "secret.txt"), join(root, "link.txt"));
      await writeFile(join(root, "big.txt"), "x".repeat(64));

      const policy = await writePolicy(
        dir,
        `allowed_roots = ["${root}"]\nmax_read_bytes = 8\n`,
      );
      const config = await writeConfig(dir, `policy_profile_path = "${policy}"\n`);
      const daemon = await startDaemon(env, { config });
      try {
        // R20 amended (D22): each refusal is its call's result; the run completes.
        const refusalOf = (run: ReturnType<typeof jsonRun>) =>
          run.results[0].result as unknown as {
            output: { error: { code: string; detail?: { kind?: string } } };
          };

        const linkRun = jsonRun(`TOOL fs.read ${JSON.stringify({ path: join(root, "link.txt") })}`, env);
        expect(linkRun.terminal.event.kind).toBe("run_finished");
        expect(refusalOf(linkRun).output.error.code).toBe("policy_denied");
        expect(refusalOf(linkRun).output.error.detail?.kind).toBe("symlink_refused");

        const bigRun = jsonRun(`TOOL fs.read ${JSON.stringify({ path: join(root, "big.txt") })}`, env);
        expect(bigRun.terminal.event.kind).toBe("run_finished");
        expect(refusalOf(bigRun).output.error.code).toBe("tool_failed");
        expect(refusalOf(bigRun).output.error.detail?.kind).toBe("read_cap_exceeded");
      } finally {
        daemon.kill();
      }
    });
  });

  it("publishes the fs family beside the demo tools", async () => {
    await withTestEnv(async ({ env }) => {
      const daemon = await startDaemon(env);
      try {
        const result = runCli(["--json", "tools"], { env });
        expect(result.status).toBe(0);
        const tools = result.stdout
          .trim()
          .split("\n")
          .filter((line) => line.trim().length > 0)
          .map((line) => JSON.parse(line) as Record<string, unknown>);
        const listed = JSON.stringify(tools);
        for (const name of ["fs.list", "fs.stat", "fs.read", "fs.write", "fs.write_tmp", "echo"]) {
          expect(listed).toContain(name);
        }
      } finally {
        daemon.kill();
      }
    });
  });
});
