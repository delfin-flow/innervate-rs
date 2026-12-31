import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { describe, expect, it } from "vitest";
import {
  runCli,
  startDaemon,
  stopDaemon,
  withTestEnv,
  writeConfig,
  writePolicy,
} from "./helpers";

function parseObject(stdout: string): Record<string, any> {
  try {
    return JSON.parse(stdout) as Record<string, any>;
  } catch {
    for (const line of stdout.split(/\r?\n/)) {
      try {
        return JSON.parse(line) as Record<string, any>;
      } catch {
        // Try the next JSON record if the CLI emitted NDJSON.
      }
    }
    return {};
  }
}

function findDeep(value: unknown, key: string): unknown {
  if (!value || typeof value !== "object") return undefined;
  const record = value as Record<string, unknown>;
  if (key in record) return record[key];
  for (const child of Object.values(record)) {
    const found = findDeep(child, key);
    if (found !== undefined) return found;
  }
  return undefined;
}

describe("integration: configuration precedence", () => {
  // R24: provider = genai requires the credential environment variable when no key is supplied.
  it("requires the provider credential for a genai configuration", async () => {
    await withTestEnv(async (env) => {
      const config = await writeConfig(
        env.dir,
        [
          'provider = "genai"',
          'provider_model_id = "file-model"',
          'provider_base_url = "https://openrouter.ai/api/v1/"',
          'confinement = "off"',
        ].join("\n"),
      );
      // No INNERVATE_PROVIDER_KEY in the environment: a configured real model without its
      // credential is refused before the daemon serves.
      const result = runCli(["start", "--config", config], { env: env.env, timeoutMs: 5000 });
      expect(result.status, "R24: genai without a provider credential is a configuration error").toBe(3);
      expect(
        result.stderr,
        "R24: the missing-credential diagnostic names INNERVATE_PROVIDER_KEY",
      ).toContain("INNERVATE_PROVIDER_KEY");
    });
  });

  // R25: an explicit --config path takes precedence over a broken XDG default configuration.
  it("uses the explicit config path instead of a broken XDG default", async () => {
    await withTestEnv(async (env) => {
      const configHome = path.join(env.dir, "config-home");
      const defaultConfigDir = path.join(configHome, "innervate");
      await mkdir(defaultConfigDir, { recursive: true });
      await writeFile(path.join(defaultConfigDir, "config.toml"), 'provider = "demo"\nthis is not valid TOML =\n', "utf8");
      const valid = await writeConfig(env.dir, 'provider = "demo"\nconfinement = "off"\n');
      const isolatedEnv = { ...env.env, XDG_CONFIG_HOME: configHome };
      const daemon = await startDaemon(isolatedEnv, { config: valid });
      try {
        const status = runCli(["status", "--json"], { env: isolatedEnv });
        expect(status.status, "R25: the daemon started with the explicit valid configuration").toBe(0);
        expect(findDeep(parseObject(status.stdout), "instance_id"), "R25: the explicitly configured daemon responds with a runtime instance id").toBeDefined();
      } finally {
        await stopDaemon(daemon);
      }
    });
  });

  // R26: the confinement environment override wins over the file, without falsely claiming an unavailable boundary.
  it("honours the confinement environment override and reports degraded capability honestly", async () => {
    await withTestEnv(async (env) => {
      const config = await writeConfig(env.dir, 'provider = "demo"\nconfinement = "off"\n');
      const isolatedEnv = { ...env.env, INNERVATE_CONFINEMENT: "landlock" };

      // A boundary needs roots: selecting Landlock with no policy roots is a config error (3),
      // not a start that pretends to be confined.
      const withoutRoots = runCli(["start", "--config", config], {
        env: isolatedEnv,
        timeoutMs: 5_000,
      });
      expect(withoutRoots.status, "R26: a boundary without allowed_roots is a config error").toBe(3);
      expect(withoutRoots.stderr, "R26: the diagnostic names the missing policy setting").toContain(
        "allowed_roots",
      );

      // With a root, the daemon serves and reports the boundary honestly.
      const policy = await writePolicy(
        env.dir,
        [`allowed_roots = [${JSON.stringify(env.dir)}]`, "allowed_tools = []"].join("\n"),
      );
      const withRoots = await writeConfig(
        env.dir,
        ['provider = "demo"', 'confinement = "off"', `policy_profile_path = ${JSON.stringify(policy)}`].join("\n"),
      );
      const daemon = await startDaemon(isolatedEnv, { config: withRoots });
      try {
        const result = runCli(["status", "--json"], { env: isolatedEnv });
        const payload = parseObject(result.stdout);
        const confinement = findDeep(payload, "confinement") as Record<string, any> | undefined;
        const state = String(confinement?.state ?? "").toLowerCase();
        const abi = Number(confinement?.abi ?? 0);
        expect(result.status, "R26: runtime status remains available with the confinement override").toBe(0);
        expect(confinement, "R26: status reports a confinement capability block").toBeDefined();
        expect(
          ["confined", "partial", "unavailable"],
          "R26: environment-selected Landlock is never silently reported as off",
        ).toContain(state);
        if (!Number.isFinite(abi) || abi <= 0) {
          expect(state, "R26: a kernel without a Landlock ABI is never reported as confined").not.toBe(
            "confined",
          );
        }
      } finally {
        await stopDaemon(daemon);
      }
    });
  });
});
