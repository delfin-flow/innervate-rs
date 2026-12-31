//! `config` subcommand (D31): `config init` writes a valid commented example, `config validate`
//! checks the resolved config strictly (file + env + CLI mirror flags) and reports environment
//! warnings without failing.
//!
//! Contract (D31):
//! - `config init [--path <PATH>] [--force]` creates parent directories, refuses to overwrite an
//!   existing file without `--force` (exit 3), and prints the path;
//! - `config validate [--config <PATH>]` requires the file to exist (exit 3 when missing),
//!   validates the resolved config, and exits 0 with `config ok` plus warnings on stderr;
//! - consistency errors (genai without a model, demo with a model, pricing gap, broken policy
//!   reference, unknown key) are exit 3 naming the offending key/model/path;
//! - missing `INNERVATE_PROVIDER_KEY` for a real provider is a warning, not an error;
//! - `--json` emits the standard result envelope with `{valid, path, warnings}`;
//! - CLI mirror flags join validation; malformed structured flags are usage errors (exit 2).

import { existsSync } from "node:fs";
import { readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { runCli, withTestEnv, writeConfig, writePolicy } from "./helpers.js";

/** Run synchronously with `INNERVATE_PROVIDER_KEY` absent from the spawned environment. */
function withoutProviderKey<T>(run: () => T): T {
  const previous = process.env.INNERVATE_PROVIDER_KEY;
  delete process.env.INNERVATE_PROVIDER_KEY;
  try {
    return run();
  } finally {
    if (previous === undefined) delete process.env.INNERVATE_PROVIDER_KEY;
    else process.env.INNERVATE_PROVIDER_KEY = previous;
  }
}

describe("config subcommand (D31)", () => {
  it("config init writes a valid commented example that config validate accepts", async () => {
    await withTestEnv(async (env) => {
      const path = join(env.dir, "innervate", "config.toml");
      const init = runCli(["config", "init", "--path", path], { env: env.env });
      expect(init.status, `D31: config init exits 0 (stderr: ${init.stderr})`).toBe(0);
      expect(init.stdout, "D31: config init prints the written path").toContain(path);
      expect(existsSync(path), "D31: config init creates the file and its parents").toBe(true);

      const contents = await readFile(path, "utf8");
      expect(contents, "D31: the example shows the [limits] table").toContain("[limits]");
      expect(contents, "D31: the example shows a commented [pricing] block").toMatch(
        /#\s*\[pricing/,
      );
      expect(contents, "D31: the example shows a commented [[expert]] block").toMatch(
        /#.*\[\[expert\]\]/,
      );
      expect(contents, "D31: the example shows a commented [[mcp_server]] block").toMatch(
        /#.*\[\[mcp_server\]\]/,
      );

      const validate = runCli(["config", "validate", "--config", path], { env: env.env });
      expect(
        validate.status,
        `D31: the generated example passes config validate (stderr: ${validate.stderr})`,
      ).toBe(0);
    });
  });

  it("config init defaults to $XDG_CONFIG_HOME/innervate/config.toml", async () => {
    await withTestEnv(async (env) => {
      const configHome = join(env.dir, "config-home");
      const result = runCli(["config", "init"], {
        env: { ...env.env, XDG_CONFIG_HOME: configHome },
      });
      expect(result.status, `D31: config init exits 0 (stderr: ${result.stderr})`).toBe(0);
      const expected = join(configHome, "innervate", "config.toml");
      expect(existsSync(expected), `D31: config init writes the default path ${expected}`).toBe(true);
    });
  });

  it("config init refuses to overwrite without --force and replaces with --force", async () => {
    await withTestEnv(async (env) => {
      const path = join(env.dir, "innervate", "config.toml");
      const first = runCli(["config", "init", "--path", path], { env: env.env });
      expect(first.status, `D31: initial config init exits 0 (stderr: ${first.stderr})`).toBe(0);
      const original = await readFile(path, "utf8");
      const sentinel = `${original}\n# sentinel\n`;
      await writeFile(path, sentinel);

      const refused = runCli(["config", "init", "--path", path], { env: env.env });
      expect(refused.status, "D31: overwriting an existing config without --force is exit 3").toBe(
        3,
      );
      expect(await readFile(path, "utf8"), "D31: the refused init leaves the file unchanged").toBe(
        sentinel,
      );

      const forced = runCli(["config", "init", "--path", path, "--force"], { env: env.env });
      expect(forced.status, `D31: --force allows replacement (stderr: ${forced.stderr})`).toBe(0);
      const replaced = await readFile(path, "utf8");
      expect(replaced, "D31: --force replaces the existing content").not.toContain("# sentinel");
      expect(replaced, "D31: the replacement is the example config").toContain("[limits]");
    });
  });

  it("config validate accepts a valid config and prints config ok", async () => {
    await withTestEnv(async (env) => {
      const config = await writeConfig(
        env.dir,
        ['provider = "demo"', 'session_store = "file"', "[limits]", "max_turns = 5"].join("\n"),
      );
      const result = runCli(["config", "validate", "--config", config], { env: env.env });
      expect(result.status, `D31: a valid config exits 0 (stderr: ${result.stderr})`).toBe(0);
      expect(result.stdout, "D31: valid output contains config ok").toContain("config ok");
      expect(result.stdout, "D31: valid output names the validated path").toContain(config);
    });
  });

  it("config validate refuses an unknown key with exit 3 naming it", async () => {
    await withTestEnv(async (env) => {
      const config = await writeConfig(
        env.dir,
        ['provider = "demo"', "[limits]", "max_turnz = 1"].join("\n"),
      );
      const result = runCli(["config", "validate", "--config", config], { env: env.env });
      expect(result.status, "D31: an unknown key is a configuration error (exit 3)").toBe(3);
      expect(result.stderr, "D31: the diagnostic names the unknown key").toContain("max_turnz");
    });
  });

  it("config validate refuses provider = genai without provider_model_id", async () => {
    await withTestEnv(async (env) => {
      const config = await writeConfig(env.dir, 'provider = "genai"\n');
      const result = runCli(["config", "validate", "--config", config], { env: env.env });
      expect(result.status, "D31: genai without a model is a configuration error (exit 3)").toBe(3);
      expect(result.stderr, "D31: the diagnostic names provider_model_id").toContain(
        "provider_model_id",
      );
    });
  });

  it("config validate refuses provider = demo with provider_model_id set", async () => {
    await withTestEnv(async (env) => {
      const config = await writeConfig(
        env.dir,
        ['provider = "demo"', 'provider_model_id = "demo-alt"'].join("\n"),
      );
      const result = runCli(["config", "validate", "--config", config], { env: env.env });
      expect(
        result.status,
        "D31: demo with a model id is an inconsistent configuration (exit 3)",
      ).toBe(3);
      expect(result.stderr, "D31: the diagnostic names the demo/model inconsistency").toMatch(
        /demo/i,
      );
      expect(result.stderr, "D31: the diagnostic names the demo/model inconsistency").toMatch(
        /model/i,
      );
    });
  });

  it("config validate refuses a missing price for a model when max_cost_micros is set", async () => {
    await withTestEnv(async (env) => {
      const config = await writeConfig(
        env.dir,
        [
          'provider = "genai"',
          'provider_model_id = "openai::x"',
          'provider_base_url = "https://openrouter.ai/api/v1/"',
          "[limits]",
          "max_cost_micros = 100",
        ].join("\n"),
      );
      const result = runCli(["config", "validate", "--config", config], { env: env.env });
      expect(result.status, "D31: a pricing gap is a configuration error (exit 3)").toBe(3);
      expect(result.stderr, "D31: the diagnostic names the unpriced model").toContain("openai::x");
    });
  });

  it("config validate refuses a broken policy reference (missing or malformed)", async () => {
    await withTestEnv(async (env) => {
      const missingPolicy = join(env.dir, "missing-policy.toml");
      const missingConfig = await writeConfig(
        env.dir,
        ['provider = "demo"', `policy_profile_path = ${JSON.stringify(missingPolicy)}`].join("\n"),
      );
      const missing = runCli(["config", "validate", "--config", missingConfig], {
        env: env.env,
      });
      expect(missing.status, "D31: a nonexistent policy profile is exit 3").toBe(3);
      expect(missing.stderr, "D31: the diagnostic names the missing policy path").toContain(
        missingPolicy,
      );

      const malformedPolicy = await writePolicy(env.dir, "allowed_tools = [unclosed\n");
      const malformedConfig = await writeConfig(
        env.dir,
        ['provider = "demo"', `policy_profile_path = ${JSON.stringify(malformedPolicy)}`].join(
          "\n",
        ),
      );
      const malformed = runCli(["config", "validate", "--config", malformedConfig], {
        env: env.env,
      });
      expect(malformed.status, "D31: a malformed policy profile is a configuration error").toBe(3);
    });
  });

  it("config validate refuses a missing explicit config file with exit 3", async () => {
    await withTestEnv(async (env) => {
      const missing = join(env.dir, "nonexistent", "config.toml");
      const result = runCli(["config", "validate", "--config", missing], { env: env.env });
      expect(result.status, "D31: a missing explicit config file is exit 3").toBe(3);
    });
  });

  it("config validate treats a missing credential as a warning, not an error", async () => {
    await withTestEnv(async (env) => {
      const config = await writeConfig(
        env.dir,
        [
          'provider = "genai"',
          'provider_model_id = "openai::x"',
          'provider_base_url = "https://openrouter.ai/api/v1/"',
          "[limits]",
          "max_cost_micros = 100",
          '[pricing."genai"."openai::x"]',
          "input = 1000000",
          "output = 2000000",
        ].join("\n"),
      );
      const result = withoutProviderKey(() =>
        runCli(["config", "validate", "--config", config], { env: env.env }),
      );
      expect(result.status, `D31: absent credential is a warning (stderr: ${result.stderr})`).toBe(
        0,
      );
      expect(result.stderr, "D31: the warning names INNERVATE_PROVIDER_KEY").toContain(
        "INNERVATE_PROVIDER_KEY",
      );
    });
  });

  it("config validate --json emits a result envelope with valid, path and warnings", async () => {
    await withTestEnv(async (env) => {
      const config = await writeConfig(env.dir, 'provider = "demo"\n');
      const result = runCli(["config", "validate", "--config", config, "--json"], {
        env: env.env,
      });
      expect(result.status, `D31: config validate --json exits 0 (stderr: ${result.stderr})`).toBe(
        0,
      );
      const envelope = JSON.parse(result.stdout.trim()) as Record<string, any>;
      expect(envelope.schema_version).toBe(1);
      expect(envelope.type, "D31: --json emits the standard result envelope").toBe("result");
      expect(envelope.result?.valid, "D31: the result carries valid: true").toBe(true);
      expect(envelope.result?.path, "D31: the result carries the validated path").toBe(config);
      expect(Array.isArray(envelope.result?.warnings), "D31: the result carries a warnings array").toBe(
        true,
      );
    });
  });

  it("config validate joins CLI mirror flags before validating", async () => {
    await withTestEnv(async (env) => {
      const config = await writeConfig(
        env.dir,
        [
          'provider = "genai"',
          'provider_model_id = "openai::x"',
          'provider_base_url = "https://openrouter.ai/api/v1/"',
          "[limits]",
          "max_cost_micros = 100",
        ].join("\n"),
      );
      const baseline = runCli(["config", "validate", "--config", config], { env: env.env });
      expect(baseline.status, "D31: the file alone has a pricing gap (exit 3)").toBe(3);

      const result = runCli(
        [
          "config",
          "validate",
          "--config",
          config,
          "--provider",
          "genai",
          "--model",
          "openai::x",
          "--max-cost-micros",
          "1",
          "--price",
          '{"provider":"genai","model":"openai::x","input":1000000,"output":2000000}',
        ],
        { env: env.env },
      );
      expect(
        result.status,
        `D31: the CLI price completes the validation (stderr: ${result.stderr})`,
      ).toBe(0);
    });
  });

  it("config validate rejects malformed or unknown-field structured flags with exit 2", async () => {
    await withTestEnv(async (env) => {
      const config = await writeConfig(env.dir, 'provider = "demo"\n');

      const malformed = runCli(["config", "validate", "--config", config, "--price", "{oops"], {
        env: env.env,
      });
      expect(malformed.status, "D31: malformed JSON in --price is a usage error (exit 2)").toBe(2);
      expect(malformed.stderr, "D31: the usage error names --price").toContain("--price");

      const unknownField = runCli(
        [
          "config",
          "validate",
          "--config",
          config,
          "--price",
          '{"provider":"genai","model":"openai::x","bogus":true}',
        ],
        { env: env.env },
      );
      expect(unknownField.status, "D31: an unknown field in --price is a usage error (exit 2)").toBe(
        2,
      );
      expect(unknownField.stderr, "D31: the usage error names --price").toContain("--price");
    });
  });
});
