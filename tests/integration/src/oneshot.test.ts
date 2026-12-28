//! `-p` one-shot (D25): boot the engine in-process, run one prompt, render, exit — no daemon,
//! no socket, no single-instance guard.
//!
//! Contract (D25):
//! - `innervate -p "<prompt>"` exits 0 and renders the answer on stdout;
//! - it never creates the runtime directory/socket and leaves no daemon behind;
//! - `--json -p "<prompt>"` emits the same NDJSON envelopes (`schema_version`, terminal event);
//! - the exit code is the run terminal's (a host-budget stop exits 9), and the engine reads the
//!   same host configuration source as `start` (`$XDG_CONFIG_HOME/innervate/config.toml`).

import { existsSync } from "node:fs";
import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { describe, expect, it } from "vitest";
import { runCli, withTestEnv } from "./helpers.js";

function events(stdout: string): Array<Record<string, any>> {
  return stdout
    .split(/\r?\n/)
    .filter((line) => line.trim().length > 0)
    .map((line) => JSON.parse(line) as Record<string, any>)
    .filter((envelope) => envelope.type === "event")
    .map((envelope) => envelope.event as Record<string, any>);
}

function terminalEvent(stdout: string): Record<string, any> | undefined {
  return events(stdout).find((event) =>
    ["run_finished", "run_failed", "run_cancelled"].includes(event.kind as string),
  );
}

describe("one-shot -p (D25)", () => {
  it("runs one prompt with no daemon and no socket", async () => {
    await withTestEnv(async (env) => {
      const result = runCli(["-p", "TEXT hello one-shot"], { env: env.env });
      expect(result.status, "D25: the one-shot exits 0 for a completed run").toBe(0);
      expect(result.stdout.trim(), "D25: the answer is rendered on stdout").toBe("hello one-shot");
      expect(
        existsSync(path.join(env.dir, "innervate")),
        "D25: the one-shot never creates the runtime directory (no socket, no lock)",
      ).toBe(false);
      const status = runCli(["status"], { env: env.env });
      expect(status.status, "D25: no daemon is left running after the one-shot").toBe(4);
    });
  });

  it("--json emits NDJSON with schema_version and a terminal event", async () => {
    await withTestEnv(async (env) => {
      const result = runCli(["--json", "-p", "TEXT hello json"], { env: env.env });
      expect(result.status).toBe(0);
      const lines = result.stdout.split(/\r?\n/).filter((line) => line.trim().length > 0);
      expect(lines.length, "D25: --json emits the run's NDJSON stream").toBeGreaterThan(0);
      for (const line of lines) {
        const envelope = JSON.parse(line) as Record<string, any>;
        expect(envelope.schema_version).toBe(1);
        expect(typeof envelope.type).toBe("string");
      }
      const terminal = terminalEvent(result.stdout);
      expect(terminal?.kind, "D25: the stream ends in a terminal event").toBe("run_finished");
      const delta = events(result.stdout).find((event) => event.kind === "text_delta");
      expect(delta?.text, "D25: the answer arrives as a text delta").toContain("hello json");
    });
  });

  it("exits with the run terminal's code and loads the host config", async () => {
    await withTestEnv(async (env) => {
      const configHome = path.join(env.dir, "config-home");
      await mkdir(path.join(configHome, "innervate"), { recursive: true });
      await writeFile(
        path.join(configHome, "innervate", "config.toml"),
        ['provider = "demo"', "[limits]", "max_turns = 1", ""].join("\n"),
      );
      const oneShotEnv = { ...env.env, XDG_CONFIG_HOME: configHome };
      const result = runCli(["--json", "-p", 'TOOL echo {"msg":"x"}'], { env: oneShotEnv });

      expect(
        result.status,
        "D25: the one-shot exits with the run terminal's code (budget_exceeded = 9)",
      ).toBe(9);
      const terminal = terminalEvent(result.stdout);
      expect(terminal?.kind, "D25: a host-budget stop fails the run").toBe("run_failed");
      expect(terminal?.error?.code, "D25: the terminal reports budget_exceeded").toBe(
        "budget_exceeded",
      );
    });
  });
});
