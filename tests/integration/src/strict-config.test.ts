//! Strict configuration (D27): unknown or misspelled keys in the config or policy TOML are a
//! configuration error (exit 3) naming the key, never silently ignored.
//!
//! Contract (D27):
//! - an unknown top-level key in `config.toml` refuses startup with exit 3 and names the key;
//! - a misspelled cap inside `[limits]` refuses startup (a typo must never silently drop a
//!   safety control like `max_total_tokens` or `max_cost_micros`);
//! - an unknown key inside `[[expert]]` or `[pricing."<provider>"."<model>"]` refuses startup;
//! - an unknown key in the policy profile refuses startup with exit 3, naming the key.

import { describe, expect, it } from "vitest";
import { runCli, withTestEnv, writeConfig, writePolicy } from "./helpers.js";

// `start` serves until stopped when the config is accepted, so a refusal must arrive fast.
const START_TIMEOUT_MS = 5_000;

describe("strict configuration (D27)", () => {
  it("refuses an unknown top-level key with exit 3 naming the key", async () => {
    await withTestEnv(async (env) => {
      const config = await writeConfig(
        env.dir,
        ['provider = "demo"', 'providr = "demo"'].join("\n"),
      );
      const result = runCli(["start", "--config", config], {
        env: env.env,
        timeoutMs: START_TIMEOUT_MS,
      });
      expect(result.status, "D27: an unknown config key is a configuration error (exit 3)").toBe(3);
      expect(result.stderr, "D27: the diagnostic names the offending key").toContain("providr");
    });
  });

  it("refuses a misspelled [limits] cap instead of silently dropping it", async () => {
    await withTestEnv(async (env) => {
      const config = await writeConfig(
        env.dir,
        ['provider = "demo"', "[limits]", "max_total_token = 100000"].join("\n"),
      );
      const result = runCli(["start", "--config", config], {
        env: env.env,
        timeoutMs: START_TIMEOUT_MS,
      });
      expect(result.status, "D27: a misspelled spend cap refuses startup (exit 3)").toBe(3);
      expect(result.stderr, "D27: the diagnostic names the misspelled cap").toContain(
        "max_total_token",
      );
    });
  });

  it("refuses an unknown key inside an [[expert]] table", async () => {
    await withTestEnv(async (env) => {
      const config = await writeConfig(
        env.dir,
        [
          'provider = "demo"',
          "[[expert]]",
          'name = "review"',
          'charter = "Review a patch"',
          'not_for = "writing files"',
          'system_prompt = "You review code."',
          'provider = "demo"',
          'model = "demo-model"',
          'unexpected_key = "x"',
        ].join("\n"),
      );
      const result = runCli(["start", "--config", config], {
        env: env.env,
        timeoutMs: START_TIMEOUT_MS,
      });
      expect(result.status, "D27: an unknown expert key refuses startup (exit 3)").toBe(3);
      expect(result.stderr, "D27: the diagnostic names the offending key").toContain(
        "unexpected_key",
      );
    });
  });

  it("refuses an unknown key inside a pricing table", async () => {
    await withTestEnv(async (env) => {
      const config = await writeConfig(
        env.dir,
        [
          'provider = "demo"',
          "[limits]",
          "max_cost_micros = 1000",
          '[pricing."demo"."demo-model"]',
          "inputs = 1250000",
        ].join("\n"),
      );
      const result = runCli(["start", "--config", config], {
        env: env.env,
        timeoutMs: START_TIMEOUT_MS,
      });
      expect(result.status, "D27: an unknown pricing key refuses startup (exit 3)").toBe(3);
      expect(result.stderr, "D27: the diagnostic names the offending key").toContain("inputs");
    });
  });

  it("refuses an unknown key in the policy profile", async () => {
    await withTestEnv(async (env) => {
      const policy = await writePolicy(
        env.dir,
        ["allowed_tools = []", "requires_approval = true"].join("\n"),
      );
      const config = await writeConfig(
        env.dir,
        ['provider = "demo"', `policy_profile_path = ${JSON.stringify(policy)}`].join("\n"),
      );
      const result = runCli(["start", "--config", config], {
        env: env.env,
        timeoutMs: START_TIMEOUT_MS,
      });
      expect(result.status, "D27: an unknown policy key refuses startup (exit 3)").toBe(3);
      expect(result.stderr, "D27: the diagnostic names the offending policy key").toContain(
        "requires_approval",
      );
    });
  });
});
