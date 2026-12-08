import { afterAll, describe, expect, it } from "vitest";
import {
  eventKind,
  hasCommand,
  killAllDaemons,
  ProtocolSocket,
  runCli,
  runCliInPty,
  SCHEMA_VERSION,
  startDaemon,
  withTestEnv,
  writeConfig,
  writePolicy,
  type Daemon,
  type Envelope,
} from "./helpers.js";

// Interactive approvals need a terminal; util-linux `script` provides a real pty. Rather than
// faking one, the interactive cases are skipped when `script` is not installed.
const ptyAvailable = hasCommand("script");
const noPty = ptyAvailable ? false : "needs util-linux `script` for a real pty";

afterAll(() => killAllDaemons());

interface ApprovalEvent {
  runId: string;
  callId: string;
  token: string;
}

async function readApproval(sock: ProtocolSocket): Promise<ApprovalEvent> {
  let runId = "";
  for (;;) {
    const envelope = await sock.read();
    if (envelope.type === "result") {
      runId = (envelope.result as { run_id: string }).run_id;
    } else if (envelope.type === "event" && eventKind(envelope) === "approval_required") {
      const request = (envelope.event as { request: Record<string, unknown> }).request;
      return {
        runId,
        callId: (request.tool_call as { id: string }).id,
        token: request.token as string,
      };
    }
  }
}

async function collect(sock: ProtocolSocket): Promise<Envelope[]> {
  const events: Envelope[] = [];
  for (;;) {
    const envelope = await sock.read();
    if (envelope.type === "event") {
      events.push(envelope);
      const kind = eventKind(envelope);
      if (kind === "run_finished" || kind === "run_failed" || kind === "run_cancelled") return events;
    } else if (envelope.type === "error") {
      throw new Error(`server error: ${JSON.stringify(envelope.error)}`);
    }
  }
}

async function approvalDaemon(
  env: Record<string, string>,
  dir: string,
  extra: string,
): Promise<Daemon> {
  const policy = await writePolicy(dir, "require_approval = true\n");
  const config = await writeConfig(dir, `policy_profile_path = "${policy}"\n${extra}`);
  return startDaemon(env, { config });
}

/** The error code of the last tool result: a refusal is a result now, not the run's end. */
function refusalCode(events: Array<Record<string, any>>): string | undefined {
  for (let index = events.length - 1; index >= 0; index -= 1) {
    const event = events[index].event as Record<string, any>;
    if (event?.kind === "tool_finished") {
      return event?.result?.output?.error?.code as string | undefined;
    }
  }
  return undefined;
}

describe("approvals (R20)", () => {
  it("an approved tool executes and the run finishes", async () => {
    await withTestEnv(async ({ env, dir }) => {
      const daemon = await approvalDaemon(env, dir, "");
      try {
        const sock = await ProtocolSocket.connect(daemon.socketPath);
        await sock.handshake();
        await sock.send({
          schema_version: SCHEMA_VERSION,
          type: "request",
          id: 0,
          method: "runs.start",
          params: { prompt: 'TOOL echo {"msg":"hi"}' },
        });
        const approval = await readApproval(sock);
        await sock.send({
          schema_version: SCHEMA_VERSION,
          type: "request",
          id: 1,
          method: "approval.respond",
          params: {
            run_id: approval.runId,
            call_id: approval.callId,
            token: approval.token,
            outcome: "approved",
          },
        });
        const events = await collect(sock);
        expect(events.map(eventKind)).toContain("tool_started");
        expect(eventKind(events[events.length - 1])).toBe("run_finished");
        sock.close();
      } finally {
        daemon.kill();
      }
    });
  });

  it("a denied tool never executes — the denial is the call's result", async () => {
    await withTestEnv(async ({ env, dir }) => {
      const daemon = await approvalDaemon(env, dir, "");
      try {
        const sock = await ProtocolSocket.connect(daemon.socketPath);
        await sock.handshake();
        await sock.send({
          schema_version: SCHEMA_VERSION,
          type: "request",
          id: 0,
          method: "runs.start",
          params: { prompt: 'TOOL echo {"msg":"hi"}' },
        });
        const approval = await readApproval(sock);
        await sock.send({
          schema_version: SCHEMA_VERSION,
          type: "request",
          id: 1,
          method: "approval.respond",
          params: {
            run_id: approval.runId,
            call_id: approval.callId,
            token: approval.token,
            outcome: "denied",
          },
        });
        const events = await collect(sock);
        expect(events.map(eventKind)).not.toContain("tool_started");
        expect(refusalCode(events)).toBe("policy_denied");
        expect(eventKind(events[events.length - 1])).toBe("run_finished");
        sock.close();
      } finally {
        daemon.kill();
      }
    });
  });

  it("an unanswered approval expires — fail closed with approval_required", async () => {
    await withTestEnv(async ({ env, dir }) => {
      const daemon = await approvalDaemon(env, dir, "[limits]\napproval_wait_ms = 200\n");
      try {
        const sock = await ProtocolSocket.connect(daemon.socketPath);
        await sock.handshake();
        await sock.send({
          schema_version: SCHEMA_VERSION,
          type: "request",
          id: 0,
          method: "runs.start",
          params: { prompt: 'TOOL echo {"msg":"hi"}' },
        });
        await readApproval(sock);
        // Do not respond: the bounded wait elapses; the refusal is the call's result.
        const events = await collect(sock);
        expect(refusalCode(events)).toBe("approval_required");
        expect(eventKind(events[events.length - 1])).toBe("run_finished");
        sock.close();
      } finally {
        daemon.kill();
      }
    });
  });

  it("a client that disconnects while awaiting approval fails closed", async () => {
    await withTestEnv(async ({ env, dir }) => {
      const daemon = await approvalDaemon(env, dir, "");
      try {
        const first = await ProtocolSocket.connect(daemon.socketPath);
        await first.handshake();
        await first.send({
          schema_version: SCHEMA_VERSION,
          type: "request",
          id: 0,
          method: "runs.start",
          params: { prompt: 'TOOL echo {"msg":"hi"}' },
        });
        const approval = await readApproval(first);
        first.close(); // disconnect without answering

        // Attach to read the terminal state: the abandoned approval resolved to Expired.
        const second = await ProtocolSocket.connect(daemon.socketPath);
        await second.handshake();
        await second.send({
          schema_version: SCHEMA_VERSION,
          type: "request",
          id: 1,
          method: "runs.attach",
          params: { run_id: approval.runId, from_seq: 0 },
        });
        const events = await collect(second);
        expect(refusalCode(events)).toBe("approval_required");
        expect(eventKind(events[events.length - 1])).toBe("run_finished");
        second.close();
      } finally {
        daemon.kill();
      }
    });
  });
});

describe("approval CLI (R1/R20)", () => {
  it("a non-interactive run denies the call, never prompts, and completes", async () => {
    await withTestEnv(async ({ env, dir }) => {
      const daemon = await approvalDaemon(env, dir, "");
      try {
        // spawnSync gives the child a pipe, not a terminal: the client must not prompt.
        const run = runCli(["--json", "run", 'TOOL echo {"msg":"hi"}'], { env });
        // R20 amended (D22): the client answers "no", the refusal is the call's result.
        expect(run.status).toBe(0);
        expect(run.stderr).toContain("requires approval");
        expect(run.stderr).not.toContain("[y]es");
        expect(run.stdout).toContain("policy_denied");
      } finally {
        daemon.kill();
      }
    });
  });

  it("--non-interactive is the same explicit denial", async () => {
    await withTestEnv(async ({ env, dir }) => {
      const daemon = await approvalDaemon(env, dir, "");
      try {
        const run = runCli(["run", "--non-interactive", 'TOOL echo {"msg":"hi"}'], {
          env,
        });
        // A completed run: the denial is the call's result (R20 amended / D22).
        expect(run.status).toBe(0);
        expect(run.stderr).toContain("non-interactive");
      } finally {
        daemon.kill();
      }
    });
  });

  it("--json never prompts and reports the denial", async () => {
    await withTestEnv(async ({ env, dir }) => {
      const daemon = await approvalDaemon(env, dir, "");
      try {
        const run = runCli(["run", "--json", 'TOOL echo {"msg":"hi"}'], { env });
        expect(run.status).toBe(0);
        expect(run.stdout).toContain("policy_denied");
        expect(run.stderr).not.toContain("[y]es");
        // NDJSON stays machine-readable: every line is one JSON envelope.
        for (const line of run.stdout.split("\n").filter(Boolean)) {
          expect(() => JSON.parse(line)).not.toThrow();
        }
      } finally {
        daemon.kill();
      }
    });
  });

  it("--auto-approve answers explicitly, audits it and completes the run", async () => {
    await withTestEnv(async ({ env, dir }) => {
      const daemon = await approvalDaemon(env, dir, "");
      try {
        const run = runCli(["run", "--auto-approve", 'TOOL echo {"msg":"hi"}'], { env });
        expect(run.status).toBe(0);
        expect(run.stdout).toContain("done");
        expect(run.stderr).toContain("auto-approved");
        expect(run.stderr).toContain("approval auto_approved");
      } finally {
        daemon.kill();
      }
    });
  });

  it("--auto-approve cannot be combined with --non-interactive", async () => {
    await withTestEnv(async ({ env, dir }) => {
      const daemon = await approvalDaemon(env, dir, "");
      try {
        const run = runCli(
          ["run", "--auto-approve", "--non-interactive", 'TOOL echo {"msg":"hi"}'],
          { env },
        );
        expect(run.status).toBe(2);
        expect(run.stderr).toContain("cannot be used with");
      } finally {
        daemon.kill();
      }
    });
  });

  it.skipIf(noPty)("an interactive `y` lets the run finish", async () => {
    await withTestEnv(async ({ env, dir }) => {
      const daemon = await approvalDaemon(env, dir, "");
      try {
        const run = runCliInPty(["run", 'TOOL echo {"msg":"hi"}'], "y\n", { env });
        expect(run.status).toBe(0);
        expect(run.stdout).toContain("approval required");
        expect(run.stdout).toContain("approval approved");
        expect(run.stdout).toContain("done");
      } finally {
        daemon.kill();
      }
    });
  });

  it.skipIf(noPty)("an interactive `n` denies the call and the run still completes", async () => {
    await withTestEnv(async ({ env, dir }) => {
      const daemon = await approvalDaemon(env, dir, "");
      try {
        const run = runCliInPty(["run", 'TOOL echo {"msg":"hi"}'], "n\n", { env });
        expect(run.status).toBe(0);
        expect(run.stdout).toContain("approval denied");
      } finally {
        daemon.kill();
      }
    });
  });

  it.skipIf(noPty)("an unrecognised answer is re-prompted once and then denies", async () => {
    await withTestEnv(async ({ env, dir }) => {
      const daemon = await approvalDaemon(env, dir, "");
      try {
        const run = runCliInPty(["run", 'TOOL echo {"msg":"hi"}'], "maybe\nstill-no\n", {
          env,
        });
        // The denial is the call's result; the run completes (R20 amended / D22).
        expect(run.status).toBe(0);
        expect(run.stdout).toContain("answer `y`, `a` or `n`");
        expect(run.stdout).toContain("no valid answer");
      } finally {
        daemon.kill();
      }
    });
  });

  it("a duplicate approval response is accepted once and then ignored", async () => {
    await withTestEnv(async ({ env, dir }) => {
      const daemon = await approvalDaemon(env, dir, "");
      try {
        const sock = await ProtocolSocket.connect(daemon.socketPath);
        await sock.handshake();
        await sock.send({
          schema_version: SCHEMA_VERSION,
          type: "request",
          id: 0,
          method: "runs.start",
          params: { prompt: 'TOOL echo {"msg":"hi"}' },
        });
        const approval = await readApproval(sock);
        const respond = (id: number) => ({
          schema_version: SCHEMA_VERSION,
          type: "request",
          id,
          method: "approval.respond",
          params: {
            run_id: approval.runId,
            call_id: approval.callId,
            token: approval.token,
            outcome: "approved",
          },
        });
        await sock.send(respond(1));
        await sock.send(respond(2));

        const accepted = new Map<number, boolean>();
        const events: Envelope[] = [];
        while (!accepted.has(1) || !accepted.has(2)) {
          const envelope = await sock.read();
          if (envelope.type === "result") {
            accepted.set(envelope.id as number, (envelope.result as { accepted: boolean }).accepted);
          } else if (envelope.type === "event") {
            events.push(envelope);
          }
        }
        expect(accepted.get(1)).toBe(true);
        expect(accepted.get(2)).toBe(false);

        events.push(...(await collect(sock)));
        expect(eventKind(events[events.length - 1])).toBe("run_finished");
        expect(events.filter((e) => eventKind(e) === "tool_started")).toHaveLength(1);
        sock.close();
      } finally {
        daemon.kill();
      }
    });
  });
});
