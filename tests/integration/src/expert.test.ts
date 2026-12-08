import { describe, expect, it } from "vitest";
import {
  runCli,
  startDaemon,
  stopDaemon,
  withTestEnv,
  writeConfig,
  writePolicy,
} from "./helpers";

function parseOutput(stdout: string): Record<string, any> {
  try {
    return JSON.parse(stdout) as Record<string, any>;
  } catch {
    for (const line of stdout.split(/\r?\n/)) {
      try {
        return JSON.parse(line) as Record<string, any>;
      } catch {
        // Continue through NDJSON output until a JSON record is found.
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

function ndjsonRecords(stdout: string): Array<Record<string, any>> {
  return stdout
    .split(/\r?\n/)
    .filter(Boolean)
    .flatMap((line) => {
      try {
        return [JSON.parse(line) as Record<string, any>];
      } catch {
        return [];
      }
    });
}

function runEvents(stdout: string): Array<Record<string, any>> {
  return ndjsonRecords(stdout)
    .filter((envelope) => envelope.type === "event")
    .map((envelope) => envelope.event as Record<string, any>);
}

function terminal(stdout: string): Record<string, any> | undefined {
  return runEvents(stdout).find((event) =>
    ["run_finished", "run_failed", "run_cancelled"].includes(event.kind as string),
  );
}

describe("integration: expert tools", () => {
  // R6: configured experts appear in tools.list with their charter, boundary and declared effect.
  it("publishes the expert charter, Not for boundary and effect", async () => {
    await withTestEnv(async (env) => {
      const config = await writeConfig(
        env.dir,
        [
          'provider = "demo"',
          'confinement = "off"',
          "[[expert]]",
          'name = "review"',
          'charter = "Review a patch for correctness"',
          'not_for = "fetching files; use fs.read"',
          'system_prompt = "You review code."',
          'provider = "demo"',
          'model = "demo-model"',
          "max_material_bytes = 4096",
          "max_output_bytes = 1024",
          "timeout_ms = 5000",
        ].join("\n"),
      );
      const daemon = await startDaemon(env.env, { config });
      try {
        const result = runCli(["tools", "--json"], { env: env.env });
        const payload = parseOutput(result.stdout);
        const tools = findDeep(payload, "tools") as Array<Record<string, any>> | undefined;
        const expert = tools?.find((tool) => tool.name === "expert.review");
        expect(expert, "R6: configured expert.review is present in the tool catalogue").toBeDefined();
        expect(
          expert?.description,
          "R6: the expert description includes its configured charter",
        ).toContain("Review a patch for correctness");
        expect(
          expert?.description,
          "R6: the expert description exposes its Not for restriction",
        ).toContain("Not for: fetching files");
        expect(expert?.effect, "R6: expert.review publishes the specified effect classification").toEqual({
          class: "read_only",
          external_network: true,
          credential_bearing: true,
          idempotent: false,
        });
      } finally {
        await stopDaemon(daemon);
      }
    });
  });

  // R7: an expert tool excluded by allowed_tools is denied by policy before execution.
  it("denies an expert tool omitted from allowed_tools (refusal result)", async () => {
    await withTestEnv(async (env) => {
      const policy = await writePolicy(env.dir, 'allowed_tools = ["echo"]\n');
      const config = await writeConfig(
        env.dir,
        [
          'provider = "demo"',
          'confinement = "off"',
          `policy_profile_path = ${JSON.stringify(policy)}`,
          "[[expert]]",
          'name = "review"',
          'charter = "Review a patch for correctness"',
          'not_for = "fetching files; use fs.read"',
          'system_prompt = "You review code."',
          'provider = "demo"',
          'model = "demo-model"',
          "max_material_bytes = 4096",
          "max_output_bytes = 1024",
          "timeout_ms = 5000",
        ].join("\n"),
      );
      const daemon = await startDaemon(env.env, { config });
      try {
        const result = runCli(["--json", "run", 'TOOL expert.review {"task":"x"}'], { env: env.env });
        // R20 amended (D22): the refusal is the call's result; the run completes.
        expect(result.status, "R7: a denied expert no longer fails the run").toBe(0);
        expect(
          runEvents(result.stdout).find((event) => event.kind === "tool_finished")?.result?.output
            ?.error?.code,
          "R7: excluded expert tool returns policy_denied",
        ).toBe("policy_denied");
      } finally {
        await stopDaemon(daemon);
      }
    });
  });

  // R8: expert material is size-checked before the expert provider is invoked.
  it("rejects expert material above max_material_bytes as a tool_invalid_input result", async () => {
    await withTestEnv(async (env) => {
      const config = await writeConfig(
        env.dir,
        [
          'provider = "demo"',
          'confinement = "off"',
          "[[expert]]",
          'name = "review"',
          'charter = "Review a patch for correctness"',
          'not_for = "fetching files; use fs.read"',
          'system_prompt = "You review code."',
          'provider = "demo"',
          'model = "demo-model"',
          "max_material_bytes = 4096",
          "max_output_bytes = 1024",
          "timeout_ms = 5000",
        ].join("\n"),
      );
      const daemon = await startDaemon(env.env, { config });
      try {
        const material = "x".repeat(20000);
        const result = runCli(
          ["--json", "run", `TOOL expert.review ${JSON.stringify({ task: "x", material })}`],
          { env: env.env },
        );
        expect(result.status, "R8: an over-limit request no longer fails the run").toBe(0);
        expect(
          runEvents(result.stdout).find((event) => event.kind === "tool_finished")?.result?.output
            ?.error?.code,
          "R8: over-limit expert material returns tool_invalid_input",
        ).toBe("tool_invalid_input");
      } finally {
        await stopDaemon(daemon);
      }
    });
  });
});
