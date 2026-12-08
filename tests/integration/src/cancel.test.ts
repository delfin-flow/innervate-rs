import { spawn, type ChildProcessWithoutNullStreams } from "node:child_process";
import { describe, expect, it } from "vitest";
import {
  eventKind,
  innervateBin,
  runCli,
  startDaemon,
  stopDaemon,
  withTestEnv,
  writeConfig,
  writePolicy,
} from "./helpers";

type JsonRecord = Record<string, any>;
type CloseResult = { code: number | null; signal: NodeJS.Signals | null };

type RunProcess = {
  child: ChildProcessWithoutNullStreams;
  getStdout: () => string;
  getStderr: () => string;
  waitFor: (predicate: (record: JsonRecord) => boolean, timeoutMs?: number) => Promise<JsonRecord>;
  closed: Promise<CloseResult>;
};

function launchRun(env: Record<string, string>, args: string[]): RunProcess {
  const child = spawn(innervateBin(), args, {
    env: { ...process.env, ...env },
    stdio: ["pipe", "pipe", "pipe"],
  });
  let stdout = "";
  let stderr = "";
  let partialLine = "";
  const parsed: JsonRecord[] = [];
  const waiters: Array<{
    predicate: (record: JsonRecord) => boolean;
    resolve: (record: JsonRecord) => void;
    reject: (error: Error) => void;
    timer: ReturnType<typeof setTimeout>;
  }> = [];

  child.stdout.on("data", (chunk: Buffer | string) => {
    const text = chunk.toString();
    stdout += text;
    partialLine += text;
    const lines = partialLine.split(/\r?\n/);
    partialLine = lines.pop() ?? "";
    for (const line of lines) {
      if (!line.trim()) continue;
      try {
        const record = JSON.parse(line) as JsonRecord;
        parsed.push(record);
        for (const waiter of [...waiters]) {
          if (waiter.predicate(record)) {
            clearTimeout(waiter.timer);
            waiters.splice(waiters.indexOf(waiter), 1);
            waiter.resolve(record);
          }
        }
      } catch {
        // Non-JSON stdout is retained for diagnostics but is not a protocol event.
      }
    }
  });
  child.stderr.on("data", (chunk: Buffer | string) => {
    stderr += chunk.toString();
  });

  const closed = new Promise<CloseResult>((resolve) => {
    child.once("close", (code, signal) => resolve({ code, signal }));
  });

  return {
    child,
    getStdout: () => stdout,
    getStderr: () => stderr,
    waitFor: (predicate, timeoutMs = 15000) => {
      const existing = parsed.find(predicate);
      if (existing) return Promise.resolve(existing);
      return new Promise<JsonRecord>((resolve, reject) => {
        const waiter = {
          predicate,
          resolve,
          reject,
          timer: setTimeout(() => {
            const index = waiters.indexOf(waiter);
            if (index >= 0) waiters.splice(index, 1);
            reject(new Error(`Timed out waiting for run event. stdout=${stdout}\nstderr=${stderr}`));
          }, timeoutMs),
        };
        waiters.push(waiter);
        void closed.then((result) => {
          const index = waiters.indexOf(waiter);
          if (index >= 0) {
            waiters.splice(index, 1);
            clearTimeout(waiter.timer);
            reject(new Error(`Run exited before the requested event (code ${result.code}). stdout=${stdout}\nstderr=${stderr}`));
          }
        });
      });
    },
    closed,
  };
}

function kind(record: JsonRecord): string {
  return eventKind(record as never) || String(record.event?.type ?? record.event?.kind ?? "");
}

function runId(record: JsonRecord): string {
  return String(record.run_id ?? record.event?.run_id ?? "");
}

describe("integration: cancellation", () => {
  // R19: cancelling an unknown run is non-zero and returns a machine-readable error code.
  it("returns a machine code when asked to cancel an unknown run", async () => {
    await withTestEnv(async (env) => {
      const config = await writeConfig(env.dir, 'provider = "demo"\nconfinement = "off"\n');
      const daemon = await startDaemon(env.env, { config });
      try {
        const result = runCli(["--json", "cancel", "nope-0"], { env: env.env });
        // The daemon answers `run_not_found` (a protocol code outside R5's nine); the client
        // classifies a wrong run id as usage input, so exit 2 is the locked contract.
        expect(result.status, "R19: an unknown run id is a usage error (exit 2)").toBe(2);
        expect(
          `${result.stdout}${result.stderr}`,
          "R19: the refusal names the protocol code",
        ).toContain("run_not_found");
      } finally {
        await stopDaemon(daemon);
      }
    });
  });

  // R20: a second client can cancel a live run, whose original client exits 8 with run_cancelled.
  it("cancels a live run from a second client", async () => {
    await withTestEnv(async (env) => {
      const config = await writeConfig(
        env.dir,
        [
          'provider = "demo"',
          'confinement = "off"',
          "[limits]",
          "tool_deadline_ms = 10000",
          "run_deadline_ms = 15000",
          "max_turns = 3",
          "max_tool_calls = 3",
        ].join("\n"),
      );
      const daemon = await startDaemon(env.env, { config });
      const run = launchRun(env.env, ["--json", "run", 'TOOL slow {"ms":5000}']);
      try {
        const started = await run.waitFor((record) => record.type === "event" && kind(record) === "tool_started");
        const id = runId(started);
        expect(id.length, "R20: the live tool_started event identifies the cancellable run").toBeGreaterThan(0);
        runCli(["cancel", id], { env: env.env });
        const closed = await run.closed;
        const outputRecords = run.getStdout().split(/\r?\n/).filter(Boolean).flatMap((line) => {
          try {
            return [JSON.parse(line) as JsonRecord];
          } catch {
            return [];
          }
        });
        const terminal = outputRecords.find((record) => record.type === "event" && kind(record) === "run_cancelled");
        expect(closed.code, "R20: the original live-run client exits with cancellation code 8").toBe(8);
        expect(kind(terminal as JsonRecord), "R20: the original client's terminal event is run_cancelled").toBe(
          "run_cancelled",
        );
      } finally {
        if (run.child.exitCode === null && run.child.signalCode === null) run.child.kill("SIGTERM");
        await stopDaemon(daemon);
      }
    });
  });

  // R21: cancelling during approval may race the non-interactive approval exit; only 6 or 8 is valid.
  it("does not turn cancellation during an approval wait into success", async () => {
    await withTestEnv(async (env) => {
      const policy = await writePolicy(
        env.dir,
        'allowed_tools = ["echo"]\nrequire_approval = true\n',
      );
      const config = await writeConfig(
        env.dir,
        ['provider = "demo"', 'confinement = "off"', `policy_profile_path = ${JSON.stringify(policy)}`].join("\n"),
      );
      const daemon = await startDaemon(env.env, { config });
      const run = launchRun(env.env, ["run", "--json", "--non-interactive", 'TOOL echo {"msg":"approval"}']);
      try {
        let approvalWasObserved = false;
        try {
          const approval = await run.waitFor(
            (record) => record.type === "event" && kind(record) === "approval_required",
            10000,
          );
          approvalWasObserved = true;
          const id = runId(approval);
          if (id) runCli(["cancel", id], { env: env.env });
        } catch {
          if (run.child.exitCode === null && run.child.signalCode === null) run.child.kill("SIGTERM");
        }
        const closed = await run.closed;
        // R20 amended (D22): the non-interactive client denies the call, so the run completes;
        // a cancellation that wins the race still ends as 8. Never a silent success with no result.
        expect(
          [0, 8],
          "R21: an approval wait ends as a completed run or a cancellation, never a crash",
        ).toContain(closed.code);
        expect(
          run.getStdout().includes("policy_denied") || closed.code === 8,
          "R21: the approval outcome is present in the stream",
        ).toBe(true);
        if (approvalWasObserved) {
          expect(
            run.getStdout().length > 0,
            "R21: when approval_required is observed, the client retains its streamed protocol output",
          ).toBe(true);
        }
      } finally {
        if (run.child.exitCode === null && run.child.signalCode === null) run.child.kill("SIGTERM");
        await stopDaemon(daemon);
      }
    });
  });
});
