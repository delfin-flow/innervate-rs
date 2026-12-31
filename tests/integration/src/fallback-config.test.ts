//! D33 — fallback-chain configuration and validation (red-first integration tests).
//!
//! Contract:
//! - `provider_fallback_models = [<model>, …]` (top-level, strict schema) and the repeatable CLI
//!   mirror `--fallback-model <MODEL>` (on `start`/`-p`/`config validate` as a config mirror —
//!   the flags replace the file list — and per-run on `run`);
//! - entries are complete genai model ids: non-empty, no duplicates, never the primary model;
//! - a non-empty chain is refused with `provider = "demo"` (demo ignores model ids);
//! - when `max_cost_micros` is set, every chain model must have a `[pricing]` entry;
//! - config-mirror flags on a client command are a usage error (exit 2), as for every D31 flag.

import { describe, expect, it } from "vitest";
import { runCli, withTestEnv, writeConfig } from "./helpers.js";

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

async function validate(
  env: { dir: string; env: Record<string, string> },
  config: string,
  extraArgs: string[] = [],
): Promise<{ status: number | null; stdout: string; stderr: string }> {
  const path = await writeConfig(env.dir, config);
  return withoutProviderKey(() =>
    runCli(["config", "validate", "--config", path, ...extraArgs], { env: env.env }),
  );
}

describe("model fallback chain configuration (D33)", () => {
  it("accepts a valid fallback list (genai primary + fallback models)", async () => {
    await withTestEnv(async (env) => {
      const result = await validate(
        env,
        [
          'provider = "genai"',
          'provider_model_id = "openai::x"',
          'provider_base_url = "https://openrouter.ai/api/v1/"',
          'provider_fallback_models = ["openai::y", "openai::z"]',
        ].join("\n"),
      );
      expect(result.status, `D33: a valid chain must validate (stderr: ${result.stderr})`).toBe(0);
      expect(result.stdout, "D33: config validate reports ok").toContain("config ok");
    });
  });

  it("refuses duplicate fallback entries (exit 3)", async () => {
    await withTestEnv(async (env) => {
      const result = await validate(
        env,
        [
          'provider = "genai"',
          'provider_model_id = "openai::x"',
          'provider_base_url = "https://openrouter.ai/api/v1/"',
          'provider_fallback_models = ["openai::y", "openai::y"]',
        ].join("\n"),
      );
      expect(result.status, "D33: a duplicated fallback model is a config error").toBe(3);
      expect(result.stderr, "D33: the diagnostic names the fallback model").toContain("openai::y");
      expect(result.stderr, "D33: the refusal is semantic, not an unknown-key parse error").not.toMatch(
        /unknown field|malformed config/i,
      );
    });
  });

  it("refuses a fallback entry equal to the primary model (exit 3)", async () => {
    await withTestEnv(async (env) => {
      const result = await validate(
        env,
        [
          'provider = "genai"',
          'provider_model_id = "openai::x"',
          'provider_base_url = "https://openrouter.ai/api/v1/"',
          'provider_fallback_models = ["openai::x"]',
        ].join("\n"),
      );
      expect(result.status, "D33: the primary model cannot repeat in the chain").toBe(3);
      expect(result.stderr, "D33: the diagnostic names the model").toContain("openai::x");
      expect(result.stderr, "D33: the refusal is semantic, not an unknown-key parse error").not.toMatch(
        /unknown field|malformed config/i,
      );
    });
  });

  it("refuses an empty fallback entry (exit 3)", async () => {
    await withTestEnv(async (env) => {
      const result = await validate(
        env,
        [
          'provider = "genai"',
          'provider_model_id = "openai::x"',
          'provider_base_url = "https://openrouter.ai/api/v1/"',
          'provider_fallback_models = [""]',
        ].join("\n"),
      );
      expect(result.status, "D33: an empty fallback model is a config error").toBe(3);
      expect(result.stderr, "D33: the refusal is semantic, not an unknown-key parse error").not.toMatch(
        /unknown field|malformed config/i,
      );
    });
  });

  it("refuses a non-empty chain with provider = demo (exit 3)", async () => {
    await withTestEnv(async (env) => {
      const result = await validate(env, 'provider = "demo"\nprovider_fallback_models = ["openai::y"]\n');
      expect(result.status, "D33: demo ignores model ids, so a chain is inconsistent").toBe(3);
      expect(result.stderr, "D33: the diagnostic names the fallback list").toMatch(/fallback/i);
      expect(result.stderr, "D33: the refusal is semantic, not an unknown-key parse error").not.toMatch(
        /unknown field|malformed config/i,
      );
    });
  });

  it("requires a price entry for every chain model when max_cost_micros is set", async () => {
    await withTestEnv(async (env) => {
      const base = [
        'provider = "genai"',
        'provider_model_id = "openai::x"',
        'provider_base_url = "https://openrouter.ai/api/v1/"',
        'provider_fallback_models = ["openai::y"]',
        "[limits]",
        "max_cost_micros = 100",
        '[pricing."genai"."openai::x"]',
        "input = 1000000",
        "output = 2000000",
      ].join("\n");
      const gap = await validate(env, base);
      expect(gap.status, "D33: an unpriced fallback model under a cost cap is refused").toBe(3);
      expect(gap.stderr, "D33: the diagnostic names the unpriced fallback model").toContain("openai::y");
      expect(gap.stderr, "D33: the refusal is about pricing, not an unknown key").not.toMatch(
        /unknown field|malformed config/i,
      );

      const priced = await validate(
        env,
        `${base}\n[pricing."genai"."openai::y"]\ninput = 500000\noutput = 1000000`,
      );
      expect(priced.status, `D33: a fully priced chain validates (stderr: ${priced.stderr})`).toBe(0);
    });
  });

  it("accepts the repeatable --fallback-model mirror and refuses duplicates (exit 3)", async () => {
    await withTestEnv(async (env) => {
      const path = await writeConfig(
        env.dir,
        'provider = "genai"\nprovider_model_id = "openai::x"\nprovider_base_url = "https://openrouter.ai/api/v1/"\n',
      );
      const ok = withoutProviderKey(() =>
        runCli(
          [
            "config",
            "validate",
            "--config",
            path,
            "--fallback-model",
            "openai::y",
            "--fallback-model",
            "openai::z",
          ],
          { env: env.env },
        ),
      );
      expect(ok.status, `D33: the CLI mirror feeds the chain validation (stderr: ${ok.stderr})`).toBe(0);

      const dup = withoutProviderKey(() =>
        runCli(
          [
            "config",
            "validate",
            "--config",
            path,
            "--fallback-model",
            "openai::y",
            "--fallback-model",
            "openai::y",
          ],
          { env: env.env },
        ),
      );
      expect(dup.status, "D33: duplicated CLI fallback models are a config error").toBe(3);
      expect(dup.stderr).toContain("openai::y");
    });
  });

  it("rejects a config-mirror --fallback-model on a client command (exit 2)", async () => {
    await withTestEnv(async (env) => {
      const result = runCli(["--fallback-model", "openai::y", "status"], { env: env.env });
      expect(result.status, "D33: a config mirror is not accepted on a client command").toBe(2);
    });
  });
});
