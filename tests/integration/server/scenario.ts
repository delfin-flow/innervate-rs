import { readFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

export interface ScenarioToolCall {
  id: string;
  name: string;
  arguments: Record<string, unknown>;
  fragments?: number;
}

export interface ScenarioUsage {
  input_tokens?: number;
  output_tokens?: number;
  reasoning_tokens?: number;
  cache_read_tokens?: number;
  cache_write_tokens?: number;
}

export type ScenarioFailure =
  | "http_500"
  | "http_429"
  | "http_402_in_flight"
  | "http_402_insufficient"
  | "close_mid_stream"
  | "malformed_chunk";

export interface ScenarioTurn {
  thinking?: string;
  text?: string;
  partial_text?: string;
  tool_calls?: ScenarioToolCall[];
  usage?: ScenarioUsage;
  fail?: ScenarioFailure;
  /** The provider's `Retry-After` header, verbatim (delta-seconds or HTTP-date). */
  retry_after?: string;
  /** The provider's `retry-after-ms` header (milliseconds), verbatim. */
  retry_after_ms?: number;
  delay_ms?: number;
}

export interface Scenario {
  name: string;
  turns: ScenarioTurn[];
  files?: Record<string, string>;
  outside_path?: string;
  [key: string]: unknown;
}

const here = path.dirname(fileURLToPath(import.meta.url));

/** Split a string into exactly `count` contiguous fragments (including empty fragments). */
export function splitArguments(value: string, count: number): string[] {
  const safeCount = Math.max(1, Math.floor(count));
  const fragments: string[] = [];
  for (let i = 0; i < safeCount; i += 1) {
    const start = Math.floor((value.length * i) / safeCount);
    const end = Math.floor((value.length * (i + 1)) / safeCount);
    fragments.push(value.slice(start, end));
  }
  return fragments;
}

/** A deterministic large tool-result payload for the context-prune scenario (D38). */
const BIG_TEXT = "x".repeat(4000);

function replacePlaceholders(value: unknown, outsidePath: string): unknown {
  if (typeof value === "string") {
    return value.replaceAll("$OUTSIDE_PATH", outsidePath).replaceAll("$BIG_TEXT", BIG_TEXT);
  }
  if (Array.isArray(value)) return value.map((item) => replacePlaceholders(item, outsidePath));
  if (value && typeof value === "object") {
    return Object.fromEntries(
      Object.entries(value as Record<string, unknown>).map(([key, item]) => [
        key,
        replacePlaceholders(item, outsidePath),
      ]),
    );
  }
  return value;
}

/** Load one JSON scenario. `$OUTSIDE_PATH` becomes a unique sibling of the test sandbox. */
export async function loadScenario(name: string, sandboxDir?: string): Promise<Scenario> {
  const file = path.join(here, "..", "scenarios", `${name}.json`);
  const parsed = JSON.parse(await readFile(file, "utf8")) as Scenario;
  if (!parsed || !Array.isArray(parsed.turns)) {
    throw new Error(`Scenario ${name} must contain a turns array`);
  }
  if (sandboxDir) {
    const uniqueOutside = path.join(
      path.dirname(sandboxDir),
      `${path.basename(sandboxDir)}-${name}-outside.txt`,
    );
    return replacePlaceholders(parsed, uniqueOutside) as Scenario;
  }
  return parsed;
}
