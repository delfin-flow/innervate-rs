import { Buffer } from "node:buffer";
import { describe, expect, it } from "vitest";
import {
  MAX_FRAME,
  PROTOCOL_VERSION,
  SCHEMA_VERSION,
  ProtocolSocket,
  eventKind,
  runCli,
  runToCompletion,
  startDaemon,
  stopDaemon,
  withTestEnv,
  writeConfig,
} from "./helpers";

function request(id: number, method: string, params: Record<string, unknown> = {}): Record<string, unknown> {
  return { schema_version: SCHEMA_VERSION, type: "request", id, method, params };
}

/** A protocol `error` envelope carries `error.code` (events carry `event.error.code`). */
function protocolErrorCode(envelope: Record<string, any>): string | undefined {
  return envelope.error?.code as string | undefined;
}

function eventType(record: Record<string, any>): string {
  return eventKind(record as never) || String(record.event?.type ?? record.event?.kind ?? "");
}

function frameOfExactBodySize(size: number, id: number): Buffer {
  const head = `{"schema_version":${SCHEMA_VERSION},"type":"request","id":${id},"method":"runs.nope","params":{"padding":"`;
  const tail = '"}}';
  const paddingLength = size - Buffer.byteLength(head) - Buffer.byteLength(tail);
  if (paddingLength < 0) throw new Error(`Cannot construct a ${size}-byte request body`);
  const body = `${head}${"x".repeat(paddingLength)}${tail}`;
  const bodyBytes = Buffer.from(body, "utf8");
  if (bodyBytes.length !== size) throw new Error(`Constructed ${bodyBytes.length} bytes, expected ${size}`);
  const frame = Buffer.allocUnsafe(4 + bodyBytes.length);
  frame.writeUInt32BE(bodyBytes.length, 0);
  bodyBytes.copy(frame, 4);
  return frame;
}

describe("integration: protocol edge cases", () => {
  // R13: a truncated JSON body closes or errors cleanly, and the daemon remains able to serve runs.
  it("survives a client that disconnects after a truncated JSON body", async () => {
    await withTestEnv(async (env) => {
      const config = await writeConfig(env.dir, 'provider = "demo"\nconfinement = "off"\n');
      const daemon = await startDaemon(env.env, { config });
      try {
        const sock = await ProtocolSocket.connect(env.socketPath);
        await sock.handshake(PROTOCOL_VERSION);
        const prefix = Buffer.alloc(4);
        prefix.writeUInt32BE(64, 0);
        await sock.rawWrite(Buffer.concat([prefix, Buffer.from('{"schema_version":1,"type":"req', "utf8")]));
        sock.close();

        const result = runCli(["--json", "run", "TEXT daemon-survived-truncated-frame"], { env: env.env });
        expect(result.status, "R13: daemon continues serving after a truncated JSON client body").toBe(0);
        expect(result.stdout, "R13: the post-truncation run returns its deterministic demo text").toContain(
          "daemon-survived-truncated-frame",
        );
      } finally {
        await stopDaemon(daemon);
      }
    });
  });

  // R14: an unknown method returns a versioned error envelope and does not take down the daemon.
  it("returns a typed error for an unknown protocol method and remains available", async () => {
    await withTestEnv(async (env) => {
      const config = await writeConfig(env.dir, 'provider = "demo"\nconfinement = "off"\n');
      const daemon = await startDaemon(env.env, { config });
      try {
        const sock = await ProtocolSocket.connect(env.socketPath);
        try {
          await sock.handshake(PROTOCOL_VERSION);
          await sock.send(request(11, "runs.nope"));
          const response = await sock.read();
          expect(response.type, "R14: unknown methods are answered with an error envelope").toBe("error");
          expect(
            [
              "unsupported_version",
              "capability_missing",
              "policy_denied",
              "approval_required",
              "tool_invalid_input",
              "tool_failed",
              "budget_exceeded",
              "cancelled",
              "internal",
            ],
            "R14: the unknown-method response uses a documented typed error code",
          ).toContain(String((response as Record<string, any>).error?.code));
        } finally {
          sock.close();
        }
        const result = runCli(["--json", "run", "TEXT daemon-still-serving"], { env: env.env });
        expect(result.status, "R14: daemon remains available after an unknown method").toBe(0);
      } finally {
        await stopDaemon(daemon);
      }
    });
  });

  // R15: attaching beyond the final sequence returns a finished snapshot without replay events.
  it("attaches to a finished run from a future sequence", async () => {
    await withTestEnv(async (env) => {
      const config = await writeConfig(env.dir, 'provider = "demo"\nconfinement = "off"\n');
      const daemon = await startDaemon(env.env, { config });
      const sock = await ProtocolSocket.connect(env.socketPath);
      try {
        await sock.handshake(PROTOCOL_VERSION);
        const completed = await runToCompletion(sock, "TEXT finished-before-attach", 21);
        await sock.send(request(22, "runs.attach", { run_id: completed.runId, from_seq: 999 }));
        await sock.send(request(23, "runtime.status"));
        const responses: Array<Record<string, any>> = [];
        const streamedEvents: Array<Record<string, any>> = [];
        while (!responses.some((response) => response.type === "result" && response.id === 23)) {
          const envelope = await sock.read();
          if (envelope.type === "event") streamedEvents.push(envelope as never);
          else responses.push(envelope as never);
        }
        const attach = responses.find((response) => response.id === 22);
        expect(attach?.type, "R15: attach to a completed run returns a result snapshot").toBe("result");
        expect(JSON.stringify(attach?.result ?? attach), "R15: the attach snapshot identifies the run as finished").toMatch(
          /finished/i,
        );
        expect(streamedEvents.length, "R15: from_seq beyond the final sequence emits no historical events").toBe(0);
      } finally {
        sock.close();
        await stopDaemon(daemon);
      }
    });
  });

  // R16: event sequence numbers are contiguous and monotonic from zero for a completed run.
  it("emits contiguous per-run sequence numbers", async () => {
    await withTestEnv(async (env) => {
      const config = await writeConfig(env.dir, 'provider = "demo"\nconfinement = "off"\n');
      const daemon = await startDaemon(env.env, { config });
      const sock = await ProtocolSocket.connect(env.socketPath);
      try {
        await sock.handshake(PROTOCOL_VERSION);
        const completed = await runToCompletion(sock, "TEXT sequence-check", 31);
        const seqs = completed.events.map((envelope) => {
          const record = envelope as unknown as Record<string, any>;
          return Number(record.event?.seq ?? record.seq);
        });
        expect(seqs.length, "R16: a completed demo run emits at least one sequenced event").toBeGreaterThan(0);
        expect(seqs, "R16: event seq values are exactly 0, 1, 2, ... with no gaps").toEqual(
          seqs.map((_, index) => index),
        );
      } finally {
        sock.close();
        await stopDaemon(daemon);
      }
    });
  });

  // R17: simultaneous runs on distinct sockets remain isolated by run_id and each finish.
  it("keeps concurrent run event streams isolated by run_id", async () => {
    await withTestEnv(async (env) => {
      const config = await writeConfig(env.dir, 'provider = "demo"\nconfinement = "off"\n');
      const daemon = await startDaemon(env.env, { config });
      const left = await ProtocolSocket.connect(env.socketPath);
      const right = await ProtocolSocket.connect(env.socketPath);
      try {
        await Promise.all([left.handshake(PROTOCOL_VERSION), right.handshake(PROTOCOL_VERSION)]);
        const [a, b] = await Promise.all([
          runToCompletion(left, "TEXT stream-left", 41),
          runToCompletion(right, "TEXT stream-right", 42),
        ]);
        expect(a.runId, "R17: concurrent runs receive distinct run identifiers").not.toBe(b.runId);
        expect(
          a.events.every((envelope) => String((envelope as any).run_id) === a.runId),
          "R17: the left socket carries only its own run_id",
        ).toBe(true);
        expect(
          b.events.every((envelope) => String((envelope as any).run_id) === b.runId),
          "R17: the right socket carries only its own run_id",
        ).toBe(true);
        expect(eventType(a.terminal as never), "R17: the left concurrent run ends run_finished").toBe("run_finished");
        expect(eventType(b.terminal as never), "R17: the right concurrent run ends run_finished").toBe("run_finished");
      } finally {
        left.close();
        right.close();
        await stopDaemon(daemon);
      }
    });
  });

  // R18: exact MAX_FRAME and MAX_FRAME - 1 request bodies are accepted by the frame reader.
  it("accepts request bodies at the frame-size boundary", async () => {
    await withTestEnv(async (env) => {
      const config = await writeConfig(env.dir, 'provider = "demo"\nconfinement = "off"\n');
      const daemon = await startDaemon(env.env, { config });
      const sock = await ProtocolSocket.connect(env.socketPath);
      try {
        await sock.handshake(PROTOCOL_VERSION);
        for (const [id, size] of [[51, MAX_FRAME], [52, MAX_FRAME - 1]] as const) {
          await sock.rawWrite(frameOfExactBodySize(size, id));
          const response = await sock.read();
          expect(response.type, `R18: a ${size}-byte valid JSON request reaches method dispatch`).toBe("error");
          const code = protocolErrorCode(response as Record<string, any>) ?? "";
          expect(
            code,
            `R18: a ${size}-byte request is not rejected as an oversized frame`,
          ).not.toMatch(/frame|size|oversiz/i);
        }
      } finally {
        sock.close();
        await stopDaemon(daemon);
      }
    });
  });
});
