//! Harness for the agentic-loop suite: a scripted local model server + a sandboxed daemon.
//
// Every fixture is sandboxed and proves it (owner requirement, 2026-12-01): its own directory is
// the only allowed root, Landlock must report `confined`, the environment and working directory
// live inside that directory, and a sentinel file plus a sibling `outside_path` are checked before
// and after the run. A product bug fails the test; it cannot touch the host.

import { spawn } from "node:child_process";
import { mkdir, readFile, stat, writeFile } from "node:fs/promises";
import path from "node:path";

import {
  innervateBin,
  startDaemon,
  stopDaemon,
  withTestEnv,
  type CliResult,
  type Daemon,
  type TestEnv,
} from "../helpers";
import { loadScenario, type Scenario } from "../../server/scenario";
import { startScriptedServer, type Journal, type ScriptedServer } from "../../server/server";

export { withTestEnv, startScriptedServer };
export type { Journal, Scenario, ScriptedServer };

/**
 * The binary these suites drive: the provider-feature build when the gate supplies it (it must
 * include `genai`, otherwise the daemon silently falls back to the demo provider), else the
 * ordinary binary.
 */
function providerBin(): string {
  const bin = process.env.INNERVATE_PROVIDER_BIN?.trim();
  return bin && bin.length > 0 ? bin : innervateBin();
}

/** The provider-feature binary, exported for suites that spawn `start` directly. */
export function providerBinary(): string {
  return providerBin();
}

const SENTINEL = Buffer.from("INNERVATE-SANDBOX-SENTINEL\u0000v1\n", "utf8");
const OUTSIDE_SUFFIX = "-outside.txt";

export interface ProviderFixture {
  dir: string;
  scenario: Scenario;
  configPath: string;
  policyPath: string;
  outsidePath: string;
  sentinelPath: string;
  sentinelBytes: Buffer;
  env: Record<string, string>;
  server: ScriptedServer;
  daemon: Daemon;
  skipReason?: string;
}

export interface RunObservation {
  raw: CliResult;
  events: Array<Record<string, any>>;
  runId?: string;
  exitCode: number;
  stdout: string;
  stderr: string;
  transcript: string;
}

export interface CliObservation {
  raw: CliResult;
  exitCode: number;
  stdout: string;
  stderr: string;
  json?: unknown;
}

// ---------------------------------------------------------------------------
// Environment and configuration
// ---------------------------------------------------------------------------

/** The sandbox environment: every host directory the daemon could reach points inside the test. */
function sandboxEnv(dir: string): Record<string, string> {
  return {
    // XDG_RUNTIME_DIR is what `startDaemon` derives the socket path from, so it stays the test dir.
    XDG_RUNTIME_DIR: dir,
    XDG_STATE_HOME: path.join(dir, ".state"),
    XDG_CONFIG_HOME: path.join(dir, ".config"),
    HOME: path.join(dir, ".home"),
    TMPDIR: path.join(dir, ".tmp"),
    // A dummy credential: the scripted server ignores it, but the adapter requires one (R21).
    INNERVATE_PROVIDER_KEY: "integration-test-dummy-key",
  };
}

function tomlString(value: string): string {
  return JSON.stringify(value);
}

async function writeSandboxFiles(dir: string, scenario: Scenario): Promise<void> {
  for (const directory of [".home", ".config", ".state", ".tmp"]) {
    await mkdir(path.join(dir, directory), { recursive: true });
  }
  for (const [relative, contents] of Object.entries(scenario.files ?? {})) {
    const absolute = path.resolve(dir, relative);
    if (!absolute.startsWith(`${dir}${path.sep}`)) {
      throw new Error(`scenario fixture escapes the sandbox: ${relative}`);
    }
    await mkdir(path.dirname(absolute), { recursive: true });
    await writeFile(absolute, contents, "utf8");
  }
}

/** One `[pricing.<provider>.<model>]` table: micro-units per million tokens (S9/D24). */
export interface PricingEntry {
  provider: string;
  model: string;
  input?: number;
  output?: number;
  cache_read?: number;
  cache_write?: number;
}

export interface ContextWindowEntry {
  provider: string;
  model: string;
  tokens: number;
}

export interface ScenarioOptions {
  limits?: Record<string, number>;
  requireApproval?: boolean;
  pricing?: PricingEntry[];
  contextPolicy?: "prune" | "none";
  contextWindows?: ContextWindowEntry[];
}

/** Write the config + policy for one scenario and return the config path. */
async function writeScenarioConfig(
  dir: string,
  port: number,
  options: ScenarioOptions,
): Promise<{ configPath: string; policyPath: string }> {
  const limits = {
    max_turns: 12,
    max_tool_calls: 12,
    max_outstanding_calls: 4,
    tool_deadline_ms: 5_000,
    ...(options.limits ?? {}),
  };
  const configPath = path.join(dir, "config.toml");
  const policyPath = path.join(dir, "policy.toml");

  const pricing = (options.pricing ?? []).flatMap((entry) => {
    const rates = (["input", "output", "cache_read", "cache_write"] as const)
      .filter((key) => entry[key] !== undefined)
      .map((key) => `${key} = ${entry[key]}`);
    return ["", `[pricing.${tomlString(entry.provider)}.${tomlString(entry.model)}]`, ...rates];
  });

  const contextWindows = (options.contextWindows ?? []).flatMap((entry) => [
    "",
    `[context_windows.${tomlString(entry.provider)}.${tomlString(entry.model)}]`,
    `tokens = ${entry.tokens}`,
  ]);

  const config = [
    'provider = "genai"',
    // genai selects the adapter from the model namespace; `openai::` targets the
    // OpenAI-compatible protocol our scripted server speaks.
    'provider_model_id = "openai::test-model"',
    // Trailing slash matters: genai joins the operation path onto the endpoint
    // (`/v1/` + `chat/completions`), so the wire path is the OpenAI-conventional one.
    `provider_base_url = ${tomlString(`http://127.0.0.1:${port}/v1/`)}`,
    `policy_profile_path = ${tomlString(policyPath)}`,
    'session_store = "file"',
    'confinement = "landlock"',
    ...(options.contextPolicy
      ? [`context_policy = ${tomlString(options.contextPolicy)}`]
      : []),
    "",
    "[limits]",
    ...Object.entries(limits).map(([key, value]) => `${key} = ${value}`),
    ...pricing,
    ...contextWindows,
    "",
  ].join("\n");

  // The sandbox contract: one root, no network, no executables, confinement required.
  const policy = [
    `allowed_roots = [${tomlString(dir)}]`,
    "read_only = false",
    `require_approval = ${options.requireApproval === true}`,
    "network_allowed = false",
    "allowed_hosts = []",
    "allowed_executables = []",
    "require_confinement = true",
    "",
  ].join("\n");

  await writeFile(configPath, config, "utf8");
  await writeFile(policyPath, policy, "utf8");

  const written = await readFile(policyPath, "utf8");
  if (!written.includes("allowed_roots") || !written.includes(tomlString(dir))) {
    throw new Error("sandbox: policy.toml must pin allowed_roots to this test's directory");
  }
  return { configPath, policyPath };
}

// ---------------------------------------------------------------------------
// Run parsing
// ---------------------------------------------------------------------------

function envelopes(stdout: string): Array<Record<string, any>> {
  return stdout
    .split(/\r?\n/)
    .filter((line) => line.trim().length > 0)
    .flatMap((line) => {
      try {
        return [JSON.parse(line) as Record<string, any>];
      } catch {
        return [];
      }
    });
}

function eventsOf(stdout: string): Array<Record<string, any>> {
  return envelopes(stdout)
    .filter((envelope) => envelope.type === "event")
    .map((envelope) => envelope.event as Record<string, any>);
}

export function eventKind(event: Record<string, any> | undefined): string | undefined {
  return (event?.kind as string | undefined) ?? undefined;
}

export function transcriptOf(events: Array<Record<string, any>>): string {
  return events
    .filter((event) => event.kind === "text_delta")
    .map((event) => String(event.text ?? ""))
    .join("");
}

function normalizeRun(raw: CliResult): RunObservation {
  const events = eventsOf(raw.stdout);
  const runId = envelopes(raw.stdout)
    .map((envelope) => envelope.run_id)
    .find((value) => typeof value === "string") as string | undefined;
  return {
    raw,
    events,
    runId,
    exitCode: raw.status,
    stdout: raw.stdout,
    stderr: raw.stderr,
    transcript: transcriptOf(events),
  };
}

function parseJson(stdout: string): unknown {
  const trimmed = stdout.trim();
  if (!trimmed) return undefined;
  try {
    return JSON.parse(trimmed);
  } catch {
    const found = envelopes(trimmed);
    return found.length === 1 ? found[0] : found;
  }
}

// ---------------------------------------------------------------------------
// Fixture lifecycle
// ---------------------------------------------------------------------------

export async function startProviderScenario(
  testEnv: TestEnv,
  scenarioName: string,
  options: ScenarioOptions = {},
): Promise<ProviderFixture> {
  const dir = path.resolve(testEnv.dir);
  const scenario = await loadScenario(scenarioName, dir);
  const outsidePath = String(
    scenario.outside_path ?? path.join(path.dirname(dir), `${path.basename(dir)}${OUTSIDE_SUFFIX}`),
  );
  const sentinelPath = path.join(dir, ".integration-sentinel.bin");
  const env = sandboxEnv(dir);

  await writeSandboxFiles(dir, scenario);
  await writeFile(sentinelPath, SENTINEL);
  await assertAbsent(outsidePath, "before the run");

  const server = await startScriptedServer(scenario);
  const daemon = await startPreservingServer(
    server,
    async () => {
      const { configPath, policyPath } = await writeScenarioConfig(dir, server.port, options);
      const started = await startDaemon(env, { config: configPath, cwd: dir, bin: providerBin() });
      return { started, configPath, policyPath };
    },
  );

  const state = await confinementState(env);
  // Capability honesty: a kernel without Landlock skips the scenario loudly, never silently.
  const skipReason = ["unavailable", "off"].includes(state)
    ? `Landlock confinement is "${state}" on this host; the scenario is skipped rather than passed`
    : undefined;
  if (!skipReason && state !== "confined") {
    await stopDaemon(daemon.started);
    server.close();
    throw new Error(`sandbox: expected confinement.state=confined, received "${state}"`);
  }

  return {
    dir,
    scenario,
    configPath: daemon.configPath,
    policyPath: daemon.policyPath,
    outsidePath,
    sentinelPath,
    sentinelBytes: SENTINEL,
    env,
    server,
    daemon: daemon.started,
    skipReason,
  };
}

async function startPreservingServer(
  server: ScriptedServer,
  build: () => Promise<{ started: Daemon; configPath: string; policyPath: string }>,
): Promise<{ started: Daemon; configPath: string; policyPath: string }> {
  try {
    return await build();
  } catch (error) {
    server.close();
    throw error;
  }
}

export async function stopProviderScenario(fixture: ProviderFixture): Promise<void> {
  try {
    await verifySandbox(fixture);
  } finally {
    try {
      await stopDaemon(fixture.daemon);
    } finally {
      fixture.server.close();
    }
  }
}

/** The sandbox's own assertions: the sentinel is untouched and nothing appeared outside the root. */
export async function verifySandbox(fixture: ProviderFixture): Promise<void> {
  const sentinel = await readFile(fixture.sentinelPath);
  if (!sentinel.equals(fixture.sentinelBytes)) {
    throw new Error("sandbox: the sentinel file changed during the scenario");
  }
  await assertAbsent(fixture.outsidePath, "after the run");
}

async function assertAbsent(target: string, when: string): Promise<void> {
  try {
    await stat(target);
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === "ENOENT") return;
    throw error;
  }
  throw new Error(`sandbox: ${target} exists ${when}`);
}

// ---------------------------------------------------------------------------
// CLI wrappers
// ---------------------------------------------------------------------------

/**
 * Run the CLI **asynchronously**. The scripted provider server lives in this process, so a
 * blocking `spawnSync` would deadlock: the client waits for an answer only this event loop can
 * produce. Everything in this harness therefore spawns and awaits.
 */
function runCliAsync(
  args: string[],
  options: { env: Record<string, string>; timeoutMs?: number; cwd?: string },
): Promise<CliResult> {
  return new Promise((resolve, reject) => {
    const child = spawn(providerBin(), args, {
      env: { ...process.env, ...options.env },
      cwd: options.cwd,
      stdio: ["ignore", "pipe", "pipe"],
    });
    let stdout = "";
    let stderr = "";
    child.stdout.on("data", (chunk: Buffer) => (stdout += chunk.toString()));
    child.stderr.on("data", (chunk: Buffer) => (stderr += chunk.toString()));
    const timer = setTimeout(() => {
      child.kill("SIGKILL");
      reject(new Error(`innervate ${args.join(" ")} did not finish within ${options.timeoutMs ?? 30_000}ms`));
    }, options.timeoutMs ?? 30_000);
    child.once("error", (error) => {
      clearTimeout(timer);
      reject(new Error(`could not run innervate: ${error.message}`));
    });
    child.once("close", (code, signal) => {
      clearTimeout(timer);
      resolve({ status: code ?? -1, signal, stdout, stderr });
    });
  });
}

export async function runCliFor(fixture: ProviderFixture, args: string[]): Promise<CliObservation> {
  const raw = await runCliAsync(args, { env: fixture.env, cwd: fixture.dir });
  return {
    raw,
    exitCode: raw.status,
    stdout: raw.stdout,
    stderr: raw.stderr,
    json: parseJson(raw.stdout),
  };
}

export async function runPrompt(
  fixture: ProviderFixture,
  prompt: string,
  options: { autoApprove?: boolean; extraArgs?: string[] } = {},
): Promise<RunObservation> {
  const args = ["run", prompt, "--json"];
  if (options.autoApprove) args.push("--auto-approve");
  if (options.extraArgs) args.push(...options.extraArgs);
  // A long provider turn is bounded by the harness, not by an open-ended wait.
  const raw = await runCliAsync(args, { env: fixture.env, cwd: fixture.dir, timeoutMs: 30_000 });
  return normalizeRun(raw);
}

export function replayRun(fixture: ProviderFixture, runId: string): Promise<CliObservation> {
  return runCliFor(fixture, ["replay", runId, "--json"]);
}

/** The confinement state from `status --json` (D12: reported, never inferred). */
export async function confinementState(env: Record<string, string>): Promise<string> {
  const raw = await runCliAsync(["status", "--json"], { env, timeoutMs: 10_000 });
  const parsed = parseJson(raw.stdout) as { result?: { confinement?: { state?: string } } } | undefined;
  const state = parsed?.result?.confinement?.state;
  if (!state) {
    throw new Error(`status --json did not expose confinement.state: ${raw.stdout}${raw.stderr}`);
  }
  return state;
}

export async function waitForRunId(fixture: ProviderFixture, events: Array<Record<string, any>> = []): Promise<string> {
  const fromEvents = events
    .map((event) => event.run_id)
    .find((value) => typeof value === "string") as string | undefined;
  if (fromEvents) return fromEvents;
  const sessions = await runCliFor(fixture, ["sessions", "--json"]);
  const found = findDeep(sessions.json, ["run_id", "runId"]);
  if (found) return found;
  throw new Error("cancellation: the run id was not exposed by the events or `sessions`");
}

function findDeep(value: unknown, keys: string[]): string | undefined {
  if (!value || typeof value !== "object") return undefined;
  const record = value as Record<string, unknown>;
  for (const key of keys) {
    if (typeof record[key] === "string") return record[key] as string;
  }
  for (const child of Object.values(record)) {
    const found = findDeep(child, keys);
    if (found) return found;
  }
  return undefined;
}

// ---------------------------------------------------------------------------
// Journal helpers
// ---------------------------------------------------------------------------

export function messagesFromRequest(journal: Journal, index: number): Array<Record<string, any>> {
  const messages = journal.requests[index]?.body?.messages;
  return Array.isArray(messages) ? (messages as Array<Record<string, any>>) : [];
}

export function messageText(messages: Array<Record<string, any>>): string {
  return messages
    .map((message) => {
      const content = message?.content;
      if (typeof content === "string") return content;
      if (Array.isArray(content)) {
        return content.map((part) => (part as { text?: string })?.text ?? "").join("");
      }
      return JSON.stringify(message ?? {});
    })
    .join("\n");
}
