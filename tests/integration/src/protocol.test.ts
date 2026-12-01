import { afterAll, describe, expect, it } from "vitest";
import { Buffer } from "node:buffer";
import {
  killAllDaemons,
  PROTOCOL_VERSION,
  ProtocolSocket,
  SCHEMA_VERSION,
  eventKind,
  runCli,
  startDaemon,
  withTestEnv,
  type Envelope,
} from "./helpers.js";

afterAll(() => killAllDaemons());

/** Read envelopes from `sock` until a terminal event, collecting events in order. */
async function collectToTerminal(sock: ProtocolSocket): Promise<Envelope[]> {
  const events: Envelope[] = [];
  for (;;) {
    const envelope = await sock.read();
    if (envelope.type === "event") {
      events.push(envelope);
      const kind = eventKind(envelope);
      if (kind === "run_finished" || kind === "run_failed" || kind === "run_cancelled") {
        return events;
      }
    } else if (envelope.type === "error") {
      throw new Error(`server error: ${JSON.stringify(envelope.error)}`);
    }
  }
}

describe("socket protocol (R3/R5/R6)", () => {
  it("rejects a protocol version mismatch with unsupported_version", async () => {
    await withTestEnv(async ({ env }) => {
      const daemon = await startDaemon(env);
      try {
        const sock = await ProtocolSocket.connect(daemon.socketPath);
        const hello = await sock.handshake(PROTOCOL_VERSION + 1);
        expect(hello.type).toBe("error");
        expect((hello.error as { code: string }).code).toBe("unsupported_version");
        sock.close();
      } finally {
        daemon.kill();
      }
    });
  });

  it("rejects an oversized frame header without allocating", async () => {
    await withTestEnv(async ({ env }) => {
      const daemon = await startDaemon(env);
      try {
        const sock = await ProtocolSocket.connect(daemon.socketPath);
        await sock.handshake();
        // Declare a 4 GiB frame with no body: the server must refuse before allocating.
        const header = Buffer.alloc(4);
        header.writeUInt32BE(0xffff_ffff, 0);
        await sock.rawWrite(header);
        // The server closes the connection rather than hanging or allocating.
        await expect(sock.read()).rejects.toThrow();
        sock.close();
        // And the daemon is still healthy.
        expect(runCli(["status"], { env }).status).toBe(0);
      } finally {
        daemon.kill();
      }
    });
  });

  it("attach to an unknown run_id returns run_not_found", async () => {
    await withTestEnv(async ({ env }) => {
      const daemon = await startDaemon(env);
      try {
        const sock = await ProtocolSocket.connect(daemon.socketPath);
        await sock.handshake();
        await sock.send({
          schema_version: SCHEMA_VERSION,
          type: "request",
          id: 1,
          method: "runs.attach",
          params: { run_id: "no-such-run", from_seq: 0 },
        });
        const response = await sock.read();
        expect(response.type).toBe("error");
        expect((response.error as { code: string }).code).toBe("run_not_found");
        sock.close();
      } finally {
        daemon.kill();
      }
    });
  });

  it("reconnects mid-run via attach and replays the full event stream", async () => {
    await withTestEnv(async ({ env }) => {
      const daemon = await startDaemon(env);
      try {
        // Start a slow run and disconnect after the first events.
        const first = await ProtocolSocket.connect(daemon.socketPath);
        await first.handshake();
        await first.send({
          schema_version: SCHEMA_VERSION,
          type: "request",
          id: 0,
          method: "runs.start",
          params: { prompt: 'TOOL slow {"ms":5000}' },
        });
        let runId = "";
        const firstEvents: string[] = [];
        while (firstEvents.length < 2) {
          const envelope = await first.read();
          if (envelope.type === "result") {
            runId = (envelope.result as { run_id: string }).run_id;
          } else if (envelope.type === "event") {
            firstEvents.push(eventKind(envelope));
          }
        }
        first.close(); // the run keeps running (no approval to fail closed)

        // Reconnect and resume from seq 0.
        const second = await ProtocolSocket.connect(daemon.socketPath);
        await second.handshake();
        await second.send({
          schema_version: SCHEMA_VERSION,
          type: "request",
          id: 1,
          method: "runs.attach",
          params: { run_id: runId, from_seq: 0 },
        });
        const attach = await second.read();
        expect(attach.type).toBe("result");
        expect((attach.result as { run_id: string }).run_id).toBe(runId);

        const replayed = await collectToTerminal(second);
        // The full history is replayed from seq 0, then continues to the terminal event.
        expect(replayed.map(eventKind)).toContain("tool_call_started");
        expect(eventKind(replayed[replayed.length - 1])).toBe("run_finished");
        // seq is strictly increasing.
        for (let i = 1; i < replayed.length; i += 1) {
          expect((replayed[i].seq as number) > (replayed[i - 1].seq as number)).toBe(true);
        }
        second.close();
      } finally {
        daemon.kill();
      }
    });
  });

  it("attach to a finished run returns the terminal state snapshot", async () => {
    await withTestEnv(async ({ env }) => {
      const daemon = await startDaemon(env);
      try {
        const first = await ProtocolSocket.connect(daemon.socketPath);
        await first.handshake();
        await first.send({
          schema_version: SCHEMA_VERSION,
          type: "request",
          id: 0,
          method: "runs.start",
          params: { prompt: "TEXT quick" },
        });
        let runId = "";
        let terminalKind = "";
        for (;;) {
          const envelope = await first.read();
          if (envelope.type === "result") runId = (envelope.result as { run_id: string }).run_id;
          if (envelope.type === "event") terminalKind = eventKind(envelope);
          if (["run_finished", "run_failed", "run_cancelled"].includes(terminalKind)) break;
        }
        first.close();

        const second = await ProtocolSocket.connect(daemon.socketPath);
        await second.handshake();
        await second.send({
          schema_version: SCHEMA_VERSION,
          type: "request",
          id: 1,
          method: "runs.attach",
          params: { run_id: runId, from_seq: 0 },
        });
        const attach = await second.read();
        expect((attach.result as { state: string }).state).toBe("finished");
        const replayed = await collectToTerminal(second);
        expect(eventKind(replayed[replayed.length - 1])).toBe("run_finished");
        second.close();
      } finally {
        daemon.kill();
      }
    });
  });
});
