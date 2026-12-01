import { afterAll, describe, expect, it } from "vitest";
import {
  eventKind,
  killAllDaemons,
  ProtocolSocket,
  SCHEMA_VERSION,
  startDaemon,
  withTestEnv,
  writeConfig,
  writePolicy,
  type Daemon,
  type Envelope,
} from "./helpers.js";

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

  it("a denied tool never executes — run fails with policy_denied", async () => {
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
        expect(eventKind(events[events.length - 1])).toBe("run_failed");
        const terminal = events[events.length - 1];
        expect((terminal.event as { error: { code: string } }).error.code).toBe("policy_denied");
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
        // Do not respond: the bounded wait elapses and the run fails closed.
        const events = await collect(sock);
        expect(eventKind(events[events.length - 1])).toBe("run_failed");
        const terminal = events[events.length - 1];
        expect((terminal.event as { error: { code: string } }).error.code).toBe(
          "approval_required",
        );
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
        expect(eventKind(events[events.length - 1])).toBe("run_failed");
        const terminal = events[events.length - 1];
        expect((terminal.event as { error: { code: string } }).error.code).toBe(
          "approval_required",
        );
        second.close();
      } finally {
        daemon.kill();
      }
    });
  });
});
