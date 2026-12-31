//! S12 — opt-in live provider smoke against a real provider endpoint.
//!
//! This suite is deliberately outside `vitest.config.ts`: only `just integration-live` (or an
//! explicit `vitest --config vitest.live.config.ts` with the env below) runs it. R30: a live test
//! never gates a PR. Every case boots the provider-feature binary through the D25 one-shot surface
//! (`--json -p`) inside its own temp sandbox and reads the real provider-reported usage; the spend
//! caps exercise D24 against that usage.
//!
//! Every provider setting is explicit in the environment (see `integration-live.env.example`):
//! `INNERVATE_PROVIDER_KEY`, `INNERVATE_LIVE_BASE_URL`, `INNERVATE_LIVE_MODEL` (full
//! `<adapter>::<model>` id) and `INNERVATE_LIVE_EFFORT` are required and always written into the
//! sandbox config — the suite never relies on a missing setting falling back to an adapter
//! default. `INNERVATE_LIVE_RETRY_BUDGET_MS` is optional (default 0).

import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { describe, expect, it } from "vitest";
import { runCliBin, withTestEnv, writePolicy } from "../helpers.js";
import { providerBinary } from "../provider/harness.js";

const liveKey = process.env.INNERVATE_PROVIDER_KEY?.trim() ?? "";
const liveDescribe = liveKey.length > 0 ? describe : describe.skip;

const MODEL = process.env.INNERVATE_LIVE_MODEL?.trim() ?? "";
const BASE_URL = process.env.INNERVATE_LIVE_BASE_URL?.trim() ?? "";
const EFFORT = process.env.INNERVATE_LIVE_EFFORT?.trim() ?? "";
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
 * Bounded retry wait budget (ms) for a recoverable provider limit (D23/D31); 0 (the product
 * default) fails at once. Set `INNERVATE_LIVE_RETRY_BUDGET_MS` if the endpoint rate-limits.
 */
function retryBudgetMs(): number {
  const raw = process.env.INNERVATE_LIVE_RETRY_BUDGET_MS?.trim();
  const parsed = raw ? Number(raw) : Number.NaN;
  return Number.isFinite(parsed) && parsed >= 0 ? Math.trunc(parsed) : 0;
}

/** A required live setting: missing/empty is a logged error naming the variable, never a default. */
function requiredSetting(name: string, value: string, hint: string): string {
  if (value.length === 0) {
    throw new Error(
      `${name} is not set: ${hint} — set it in integration-live.env (see integration-live.env.example)`,
    );
  }
  return value;
}

function providerModelId(): string {
  requiredSetting(
    "INNERVATE_LIVE_MODEL",
    MODEL,
    "a full genai model id with its adapter namespace, e.g. deepseek::deepseek-flash or " +
      "open_router::meta-llama/llama-3.1-8b-instruct",
  );
  if (!MODEL.includes("::")) {
    throw new Error(
      "INNERVATE_LIVE_MODEL must be a full genai model id with its adapter namespace " +
        "(e.g. deepseek::deepseek-flash or open_router::meta-llama/llama-3.1-8b-instruct); " +
        "set it in integration-live.env (see integration-live.env.example)",
    );
  }
  return MODEL;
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
  const baseUrl = requiredSetting("INNERVATE_LIVE_BASE_URL", BASE_URL, "the provider endpoint URL");
  const effort = requiredSetting(
    "INNERVATE_LIVE_EFFORT",
    EFFORT,
    "a reasoning effort word: off|minimal|low|medium|high|xhigh|max",
  );
  const config = [
    'provider = "genai"',
    `provider_model_id = ${tomlString(modelId)}`,
    `provider_base_url = ${tomlString(baseUrl)}`,
    `provider_effort = ${tomlString(effort)}`,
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
