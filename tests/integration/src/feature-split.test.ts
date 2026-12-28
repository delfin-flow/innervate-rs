//! Feature split (D25/D26): demo tools and the demo provider's scripted TOOL mode are gated
//! behind the `demo` feature, while the demo provider's plain TEXT path stays always-compiled.
//!
//! These checks drive the third binary the build matrix supplies — built with `--features cli`
//! and **without** `demo` — and skip when `INNERVATE_NODEMO_BIN` is not set (the engine-only
//! library build, `--no-default-features`, is a compile-time check done by the build gate, not a
//! spawned binary).
//!
//! Contract (D25/D26):
//! - the no-demo catalogue carries none of `echo` / `secret` / `slow` / `spawn`, while the real
//!   families (`fs.*`, …) remain;
//! - the demo provider's plain TEXT path still answers with no credential;
//! - the scripted `TOOL <name> <json>` mode is not compiled, so no demo tool call is dispatched.

import { describe, expect, it } from "vitest";
import { runCliBin, startDaemon, stopDaemon, withTestEnv } from "./helpers.js";

const nodemoBin = process.env.INNERVATE_NODEMO_BIN?.trim();
const DEMO_TOOLS = ["echo", "secret", "slow", "spawn"];

function toolNames(stdout: string): string[] {
  const envelope = JSON.parse(stdout.trim()) as {
    result?: { tools?: Array<{ name: string }> };
  };
  return (envelope.result?.tools ?? []).map((tool) => tool.name);
}

function toolEvents(stdout: string): string[] {
  return stdout
    .split(/\r?\n/)
    .filter((line) => line.trim().length > 0)
    .map((line) => JSON.parse(line) as Record<string, any>)
    .filter((envelope) => envelope.type === "event")
    .map((envelope) => String(envelope.event?.kind ?? ""))
    .filter((kind) => kind.startsWith("tool_"));
}

describe.skipIf(!nodemoBin)("feature split: no-demo build (D25/D26)", () => {
  it("publishes no demo tools while keeping the real tool families", async () => {
    await withTestEnv(async (env) => {
      const daemon = await startDaemon(env.env, { bin: nodemoBin });
      try {
        const result = runCliBin(nodemoBin!, ["tools", "--json"], { env: env.env });
        expect(result.status, "D26: the no-demo daemon serves the tool catalogue").toBe(0);
        const names = toolNames(result.stdout);
        for (const tool of DEMO_TOOLS) {
          expect(
            names,
            `D26: the no-demo build must not publish the demo stand-in tool \`${tool}\``,
          ).not.toContain(tool);
        }
        expect(names, "D26: the real fs family is still published").toContain("fs.read");
      } finally {
        await stopDaemon(daemon);
      }
    });
  });

  it("keeps the demo provider's plain TEXT path as the zero-key smoke default", async () => {
    await withTestEnv(async (env) => {
      const result = runCliBin(nodemoBin!, ["-p", "TEXT nodemo works"], { env: env.env });
      expect(result.status, "D26: a TEXT run needs no credential and no demo feature").toBe(0);
      expect(result.stdout.trim(), "D26: the TEXT answer is delivered").toBe("nodemo works");
    });
  });

  it("does not compile the demo provider's scripted TOOL mode", async () => {
    await withTestEnv(async (env) => {
      const result = runCliBin(nodemoBin!, ["--json", "-p", 'TOOL echo {"msg":"hi"}'], {
        env: env.env,
      });
      expect(result.status, "D26: the prompt is answered without dispatching a demo tool").toBe(0);
      expect(
        toolEvents(result.stdout),
        "D26: the no-demo build must not emit any tool events for a TOOL directive",
      ).toEqual([]);
    });
  });
});
