//! S12 — opt-in live provider smoke against a real OpenRouter `:free` model.
//!
//! This suite is deliberately outside `vitest.config.ts`: only `just live` (or an explicit
//! `vitest --config vitest.live.config.ts` with `INNERVATE_PROVIDER_KEY` set) runs it. R30: a
//! live test never gates a PR. Every case boots the provider-feature binary through the D25
//! one-shot surface (`--json -p`) inside its own temp sandbox and reads the real provider-reported
//! usage; the spend caps exercise D24 against that usage.

import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { describe, expect, it } from "vitest";
import { runCliBin, withTestEnv, writePolicy } from "../helpers.js";
import { providerBinary } from "../provider/harness.js";

const liveKey = process.env.INNERVATE_PROVIDER_KEY?.trim() ?? "";
const liveDescribe = liveKey.length > 0 ? describe : describe.skip;

const DEFAULT_MODEL = "google/gemma-4-26b-a4b-it:free";
const requestedModel = process.env.INNERVATE_LIVE_MODEL?.trim() || DEFAULT_MODEL;
// genai 0.7.6 selects its OpenRouter adapter through the `open_router::` namespace; D20 supplies
// the endpoint (`https://openrouter.ai/api/v1/`). INNERVATE_LIVE_MODEL may also carry a full
// `<namespace>::<model>` id; accept the `openrouter::` spelling as an alias for `open_router::`.
const normalizedModel = requestedModel.startsWith("openrouter::")
  ? `open_router::${requestedModel.slice("openrouter::".length)}`
  : requestedModel;
const PROVIDER_MODEL_ID = normalizedModel.includes("::")
  ? normalizedModel
  : `open_router::${normalizedModel}`;
const MODEL = requestedModel;
const BASE_URL = "https://openrouter.ai/api/v1/";
const HAPPY_PROMPT = "Reply with the single word: ok";
const TOOL_PROMPT =
  "Use the `fs.read` tool to read `input.txt`, then answer with its contents.";
const RATES = {
  input: 1_000_000,
  output: 2_000_000,
  cache_read: 500_000,
  cache_write: 0,
} as const;

interface LiveRun {
  status: number;
  stdout: string;
  stderr: string;
  events: Array<Record<string, any>>;
  transcript: string;
}

function parseEvents(stdout: string): Array<Record<string, any>> {
  const events: Array<Record<string, any>> = [];
  for (const line of stdout.split(/\r?\n/)) {
    const trimmed = line.trim();
    if (!trimmed) continue;
    try {
      const envelope = JSON.parse(trimmed) as Record<string, any>;
      if (envelope.type === "event" && envelope.event && typeof envelope.event === "object") {
        events.push(envelope.event as Record<string, any>);
      }
    } catch {
      // Ignore non-envelope noise; the assertions below require the terminal event to exist.
    }
  }
  return events;
}

function transcriptOf(events: Array<Record<string, any>>): string {
  return events
    .filter((event) => event.kind === "text_delta")
    .map((event) => String(event.text ?? ""))
    .join("");
}

/**
 * The free tier's upstream pool rate-limits intermittently (HTTP 429). Grant a bounded retry
 * budget so the run waits the provider out instead of failing `provider_limited` immediately
 * (D23/D31). Override with INNERVATE_LIVE_RETRY_BUDGET_MS (0 disables the wait).
 */
function retryBudgetMs(): number {
  const raw = process.env.INNERVATE_LIVE_RETRY_BUDGET_MS?.trim();
  const parsed = raw ? Number(raw) : Number.NaN;
  return Number.isFinite(parsed) && parsed >= 0 ? Math.trunc(parsed) : 60_000;
}

function providerModelId(): string {
  return PROVIDER_MODEL_ID;
}

function tomlString(value: string): string {
  return JSON.stringify(value);
}

async function writeLiveSandbox(dir: string, limits: Record<string, number>): Promise<string> {
  const effectiveLimits = { provider_retry_budget_ms: retryBudgetMs(), ...limits };
  for (const subdir of [".home", ".tmp", "state"]) {
    await mkdir(path.join(dir, subdir), { recursive: true });
  }
  await writeFile(path.join(dir, "input.txt"), "live-smoke input payload\n", "utf8");

  const policyPath = await writePolicy(
    dir,
    [
      `allowed_roots = [${tomlString(dir)}]`,
      'allowed_tools = ["fs.read"]',
      "read_only = true",
      "require_approval = false",
      "network_allowed = false",
      "allowed_hosts = []",
      "allowed_executables = []",
      "require_confinement = false",
      "",
    ].join("\n"),
  );

  const configHome = path.join(dir, "config-home");
  const configDir = path.join(configHome, "innervate");
  await mkdir(configDir, { recursive: true });
  const configPath = path.join(configDir, "config.toml");
  const modelId = providerModelId();
  const config = [
    'provider = "genai"',
    `provider_model_id = ${tomlString(modelId)}`,
    `provider_base_url = ${tomlString(BASE_URL)}`,
    `policy_profile_path = ${tomlString(policyPath)}`,
    'session_store = "memory"',
    'confinement = "off"',
    "",
    "[limits]",
    ...Object.entries(effectiveLimits).map(([key, value]) => `${key} = ${value}`),
    "",
    `[pricing.${tomlString("genai")}.${tomlString(modelId)}]`,
    `input = ${RATES.input}`,
    `output = ${RATES.output}`,
    `cache_read = ${RATES.cache_read}`,
    `cache_write = ${RATES.cache_write}`,
    "",
  ].join("\n");
  await writeFile(configPath, config, "utf8");
  return configHome;
}

function runLive(dir: string, configHome: string, prompt: string): LiveRun {
  const result = runCliBin(providerBinary(), ["--json", "-p", prompt], {
    cwd: dir,
    timeoutMs: 150_000,
    env: {
      XDG_RUNTIME_DIR: dir,
      XDG_STATE_HOME: path.join(dir, "state"),
      XDG_CONFIG_HOME: configHome,
      HOME: path.join(dir, ".home"),
      TMPDIR: path.join(dir, ".tmp"),
      INNERVATE_PROVIDER_KEY: liveKey,
    },
  });
  const events = parseEvents(result.stdout);
  return {
    status: result.status,
    stdout: result.stdout,
    stderr: result.stderr,
    events,
    transcript: transcriptOf(events),
  };
}

function terminalEvent(run: LiveRun): Record<string, any> | undefined {
  return run.events.find((event) =>
    ["run_finished", "run_failed", "run_cancelled"].includes(event.kind as string),
  );
}

function toolCalls(run: LiveRun): Array<Record<string, any>> {
  return run.events.filter((event) => event.kind === "tool_call_ready");
}

function requireToolTurn(run: LiveRun): void {
  const calls = toolCalls(run);
  expect(
    calls.length,
    `live smoke: model ${MODEL} answered without calling a tool (no tool_call_ready event). ` +
      "A final-answer turn is exempt from the spend cap (D24 §3), so the cap case cannot fire. " +
      `Set INNERVATE_LIVE_MODEL to a tool-calling :free model. stderr: ${run.stderr}`,
  ).toBeGreaterThan(0);
}

function costMicros(usage: Record<string, any>): number {
  const classes: Array<[string, number]> = [
    ["input_tokens", RATES.input],
    ["output_tokens", RATES.output],
    ["cache_read_tokens", RATES.cache_read],
    ["cache_write_tokens", RATES.cache_write],
  ];
  return classes.reduce((total, [field, rate]) => {
    const tokens = typeof usage?.[field] === "number" ? (usage[field] as number) : 0;
    return total + Math.ceil((tokens * rate) / 1_000_000);
  }, 0);
}

liveDescribe("live provider smoke (S12, OpenRouter free tier)", () => {
  it("happy path: real round-trip reports provider usage and a transcript", async () => {
    await withTestEnv(async (env) => {
      const configHome = await writeLiveSandbox(env.dir, { max_turns: 4 });
      const run = runLive(env.dir, configHome, HAPPY_PROMPT);

      expect(run.status, `live happy path must exit 0; stderr: ${run.stderr}`).toBe(0);
      const finished = run.events.find((event) => event.kind === "run_finished");
      expect(finished, "live happy path must emit run_finished").toBeTruthy();
      const usage = finished?.outcome?.usage;
      expect(
        usage?.input_tokens,
        `live happy path must report real provider input usage (usage=${JSON.stringify(usage)})`,
      ).toBeGreaterThan(0);
      expect(
        usage?.output_tokens,
        `live happy path must report real provider output usage (usage=${JSON.stringify(usage)})`,
      ).toBeGreaterThan(0);
      expect(run.transcript.trim().length, "live happy path must stream a non-empty transcript").toBeGreaterThan(0);
    });
  });

  it("token spend cap stops a real tool turn before the next request (D24)", async () => {
    await withTestEnv(async (env) => {
      const configHome = await writeLiveSandbox(env.dir, { max_total_tokens: 1, max_turns: 4 });
      const run = runLive(env.dir, configHome, TOOL_PROMPT);

      requireToolTurn(run);
      expect(
        run.status,
        `live token cap must exit 9 (budget_exceeded); stdout: ${run.stdout} stderr: ${run.stderr}`,
      ).toBe(9);
      const failed = run.events.find((event) => event.kind === "run_failed");
      expect(failed, "live token cap must end in run_failed").toBeTruthy();
      expect(failed?.error?.code, "live token cap error code").toBe("budget_exceeded");
      expect(failed?.error?.detail?.cap, "live token cap names the cap").toBe("max_total_tokens");
      expect(failed?.error?.detail?.limit, "live token cap records the configured limit").toBe(1);
      expect(failed?.error?.detail?.used, "real usage must exceed the cap").toBeGreaterThan(1);
      expect(
        failed?.error?.detail?.usage?.input_tokens,
        "live token cap must carry real provider input usage",
      ).toBeGreaterThan(0);
    });
  });

  it("cost spend cap prices real tool-turn usage with the D24 ceiling formula", async () => {
    await withTestEnv(async (env) => {
      const configHome = await writeLiveSandbox(env.dir, { max_cost_micros: 1, max_turns: 4 });
      const run = runLive(env.dir, configHome, TOOL_PROMPT);

      requireToolTurn(run);
      expect(
        run.status,
        `live cost cap must exit 9 (budget_exceeded); stdout: ${run.stdout} stderr: ${run.stderr}`,
      ).toBe(9);
      const failed = run.events.find((event) => event.kind === "run_failed");
      expect(failed, "live cost cap must end in run_failed").toBeTruthy();
      expect(failed?.error?.code, "live cost cap error code").toBe("budget_exceeded");
      expect(failed?.error?.detail?.cap, "live cost cap names the cap").toBe("max_cost_micros");
      expect(failed?.error?.detail?.limit, "live cost cap records the configured limit").toBe(1);
      const detail = failed?.error?.detail;
      expect(
        detail?.usage?.input_tokens,
        "live cost cap must carry real provider input usage",
      ).toBeGreaterThan(0);
      const recomputed = costMicros(detail?.usage ?? {});
      expect(
        detail?.used,
        `live cost cap must equal the D24 ceiling formula over real usage (usage=${JSON.stringify(detail?.usage)}, recomputed=${recomputed})`,
      ).toBe(recomputed);
    });
  });
});
