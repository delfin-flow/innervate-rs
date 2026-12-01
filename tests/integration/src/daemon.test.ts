import { afterAll, describe, expect, it } from "vitest";
import { mkdir, readdir, symlink, stat } from "node:fs/promises";
import { join } from "node:path";
import {
  killAllDaemons,
  runCli,
  startDaemon,
  withTestEnv,
  type Daemon,
} from "./helpers.js";

afterAll(() => killAllDaemons());

describe("daemon lifecycle (R2/R3/R4)", () => {
  it("starts, serves status, and answers a plain run", async () => {
    await withTestEnv(async ({ env, socketPath }) => {
      const daemon = await startDaemon(env);
      try {
        const status = runCli(["status"], { env });
        expect(status.status).toBe(0);
        expect(status.stdout).toContain("instance:");

        const json = runCli(["status", "--json"], { env });
        expect(json.status).toBe(0);
        const envelope = JSON.parse(json.stdout.trim());
        expect(envelope.schema_version).toBe(1);
        expect(envelope.type).toBe("result");
        expect(envelope.result.instance_id).toBeTruthy();

        // The socket file exists with 0600 perms and the dir is 0700.
        const s = await stat(socketPath);
        expect(s.mode & 0o777).toBe(0o600);
      } finally {
        daemon.kill();
      }
    });
  });

  it("a second start errors while one is live", async () => {
    await withTestEnv(async ({ env }) => {
      const daemon = await startDaemon(env);
      try {
        const second = runCli(["start"], { env });
        expect(second.status).not.toBe(0);
        expect(second.stderr).toContain("already running");
      } finally {
        daemon.kill();
      }
    });
  });

  it("reclaims a stale socket after a crash", async () => {
    await withTestEnv(async ({ env, socketPath }) => {
      const first = await startDaemon(env);
      first.kill(); // SIGKILL leaves the socket file behind
      await new Promise((resolve) => first.child.once("exit", resolve));

      // The stale socket file remains.
      const stale = await stat(socketPath);
      expect(stale).toBeTruthy();

      // A new start must verify + reclaim it, not error.
      const daemon = await startDaemon(env);
      try {
        const status = runCli(["status"], { env });
        expect(status.status).toBe(0);
      } finally {
        daemon.kill();
      }
    });
  });

  it("refuses a runtime directory that is a symlink", async () => {
    await withTestEnv(async ({ env, dir }) => {
      // Point $XDG_RUNTIME_DIR/innervate/v1 at another directory via a symlink.
      const target = join(dir, "elsewhere");
      await mkdir(target, { recursive: true });
      await mkdir(join(dir, "innervate"), { recursive: true });
      await symlink(target, join(dir, "innervate", "v1"));

      const result = runCli(["start"], { env });
      expect(result.status).not.toBe(0);
      expect(result.stderr).toContain("symlink");
    });
  });

  it("stop shuts down cleanly and unlinks the socket (exit 0)", async () => {
    await withTestEnv(async ({ env, socketPath }) => {
      const daemon = await startDaemon(env);
      const stop = runCli(["stop"], { env });
      expect(stop.status).toBe(0);

      // The daemon process exits 0.
      const code = await new Promise<number | null>((resolve) => {
        daemon.child.once("exit", (c) => resolve(c));
      });
      expect(code).toBe(0);

      // The socket is unlinked.
      await expect(stat(socketPath)).rejects.toThrow();
    });
  });
});
