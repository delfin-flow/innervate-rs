import { describe, expect, it } from "vitest";
import { runCli, withTestEnv, writeConfig } from "./helpers.js";

// The exit-code table fixed in domain/exit.rs (note 02).
describe("cli surface (R1)", () => {
  it("--help lists every command and exits 0", () => {
    const result = runCli(["--help"]);
    expect(result.status).toBe(0);
    for (const command of ["run", "start", "stop", "cancel", "status", "tools", "sessions"]) {
      expect(result.stdout).toContain(command);
    }
  });

  it("--version prints the version and exits 0", () => {
    const result = runCli(["--version"]);
    expect(result.status).toBe(0);
    expect(result.stdout).toMatch(/innervate \d+\.\d+\.\d+/);
  });

  it("unknown option is a usage error (exit 2)", () => {
    const result = runCli(["--definitely-not-a-flag"]);
    expect(result.status).toBe(2);
    expect(result.stderr.trim().length).toBeGreaterThan(0);
  });

  it("missing prompt is a usage error, never a hang (exit 2)", () => {
    const result = runCli(["run"], { stdin: "" });
    expect(result.status).toBe(2);
    expect(result.stderr).toContain("prompt");
  });

  it("start with a missing config file is a config error (exit 3)", () => {
    const result = runCli(["start", "--config", "/nonexistent/innervate/config.toml"]);
    expect(result.status).toBe(3);
    expect(result.stderr).toContain("config file not found");
  });

  it("start with malformed TOML is a config error (exit 3)", async () => {
    await withTestEnv(async ({ dir, env }) => {
      const config = await writeConfig(dir, "provider_model_id = [unclosed\n");
      const result = runCli(["start", "--config", config], { env });
      expect(result.status).toBe(3);
      expect(result.stderr).toContain("malformed config");
    });
  });

  it("a client command with no runtime exits 4 (runtime not running)", () => {
    const result = runCli(["status"], { env: { XDG_RUNTIME_DIR: "/tmp/innervate-never-started" } });
    expect(result.status).toBe(4);
    expect(result.stderr).toContain("not running");
  });
});
