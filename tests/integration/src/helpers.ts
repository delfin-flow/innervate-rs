import { spawn, spawnSync, type ChildProcess } from "node:child_process";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { connect, type Socket } from "node:net";
import { setTimeout as delay } from "node:timers/promises";

// ---------------------------------------------------------------------------
// Binary + CLI
// ---------------------------------------------------------------------------

export function innervateBin(): string {
  const bin = process.env.INNERVATE_BIN?.trim();
  if (!bin) {
    throw new Error(
      "INNERVATE_BIN is not set. Set it to the compiled innervate binary, for example: " +
        "INNERVATE_BIN=/absolute/path/to/innervate pnpm test",
    );
  }
  return bin;
}

export interface CliResult {
  status: number;
  signal: NodeJS.Signals | null;
  stdout: string;
  stderr: string;
}

export function runCli(
  args: string[],
  opts: { env?: Record<string, string>; stdin?: string; timeoutMs?: number } = {},
): CliResult {
  return runCliBin(innervateBin(), args, opts);
}

/** Run an explicit binary (e.g. the no-demo feature build) instead of `INNERVATE_BIN`. */
export function runCliBin(
  bin: string,
  args: string[],
  opts: { env?: Record<string, string>; stdin?: string; timeoutMs?: number; cwd?: string } = {},
): CliResult {
  const result = spawnSync(bin, args, {
    encoding: "utf8",
    timeout: opts.timeoutMs ?? 15_000,
    maxBuffer: 16 * 1024 * 1024,
    env: { ...process.env, ...opts.env },
    input: opts.stdin,
    cwd: opts.cwd,
  });
  if (result.error) {
    throw new Error(`could not run innervate: ${result.error.message}`);
  }
  return {
    status: result.status ?? -1,
    signal: result.signal,
    stdout: result.stdout ?? "",
    stderr: result.stderr ?? "",
  };
}

/** Whether an executable is on PATH (gates tests that need a real terminal). */
export function hasCommand(name: string): boolean {
  const probe = spawnSync("sh", ["-c", `command -v ${name}`], { encoding: "utf8" });
  return probe.status === 0 && probe.stdout.trim().length > 0;
}

function shellQuote(value: string): string {
  return `'${value.replace(/'/g, `'\\''`)}'`;
}

/**
 * Run the CLI with a real terminal behind it by wrapping it in util-linux `script` (a pty),
 * forwarding `input` to the pty. A terminal has one stream, so `stdout` carries everything the
 * child wrote, prompts included; `stderr` is empty.
 */
export function runCliInPty(
  args: string[],
  input: string,
  opts: { env?: Record<string, string>; timeoutMs?: number } = {},
): CliResult {
  const command = [innervateBin(), ...args].map(shellQuote).join(" ");
  const result = spawnSync("script", ["-qec", command, "/dev/null"], {
    encoding: "utf8",
    timeout: opts.timeoutMs ?? 15_000,
    maxBuffer: 16 * 1024 * 1024,
    env: { ...process.env, ...opts.env },
    input,
  });
  if (result.error) {
    throw new Error(`could not run innervate under a pty: ${result.error.message}`);
  }
  return {
    status: result.status ?? -1,
    signal: result.signal,
    stdout: result.stdout ?? "",
    stderr: result.stderr ?? "",
  };
}

// ---------------------------------------------------------------------------
// Per-test environment (isolated runtime dir, short paths)
// ---------------------------------------------------------------------------

export interface TestEnv {
  /** The per-test temp root (also the XDG_RUNTIME_DIR and XDG_STATE_HOME). */
  dir: string;
  /** Environment for spawning the daemon and clients in this test. */
  env: Record<string, string>;
  /** The control socket path. */
  socketPath: string;
  /** The per-test state root (the file session store lives below it). */
  stateDir: string;
}

export async function withTestEnv<T>(run: (env: TestEnv) => Promise<T> | T): Promise<T> {
  const dir = await mkdtemp(join(tmpdir(), "innervate-it-"));
  const stateDir = join(dir, "state");
  const testEnv: TestEnv = {
    dir,
    // XDG_STATE_HOME keeps a `session_store = "file"` daemon out of the host's state dir.
    env: { XDG_RUNTIME_DIR: dir, XDG_STATE_HOME: stateDir },
    socketPath: join(dir, "innervate", "v1", "control.sock"),
    stateDir,
  };
  try {
    return await run(testEnv);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
}

export async function writeConfig(dir: string, contents: string): Promise<string> {
  const path = join(dir, "config.toml");
  await writeFile(path, contents);
  return path;
}

export async function writePolicy(dir: string, contents: string): Promise<string> {
  const path = join(dir, "policy.toml");
  await writeFile(path, contents);
  return path;
}

// ---------------------------------------------------------------------------
// Daemon lifecycle
// ---------------------------------------------------------------------------

export interface Daemon {
  child: ChildProcess;
  env: Record<string, string>;
  socketPath: string;
  stderr(): string;
  /** Stop via SIGKILL (fallback cleanup; tests assert clean stop through the CLI). */
  kill(): void;
}

const daemons: Daemon[] = [];

export async function startDaemon(
  env: Record<string, string>,
  opts: { config?: string; cwd?: string; bin?: string; extraArgs?: string[] } = {},
): Promise<Daemon> {
  const args = ["start"];
  if (opts.config) args.push("--config", opts.config);
  if (opts.extraArgs) args.push(...opts.extraArgs);
  // `bin` lets a suite run a differently-built binary (the provider feature build) without
  // changing the global `INNERVATE_BIN` other suites rely on.
  const child = spawn(opts.bin ?? innervateBin(), args, {
    env: { ...process.env, ...env },
    // A sandboxed daemon resolves relative tool paths against its own working directory.
    cwd: opts.cwd,
    stdio: ["ignore", "pipe", "pipe"],
  });
  let stderr = "";
  child.stderr?.on("data", (chunk: Buffer) => (stderr += chunk.toString()));

  const socketPath = join(env.XDG_RUNTIME_DIR!, "innervate", "v1", "control.sock");
  const daemon: Daemon = {
    child,
    env,
    socketPath,
    stderr: () => stderr,
    kill: () => {
      try {
        child.kill("SIGKILL");
      } catch {
        /* already gone */
      }
    },
  };
  daemons.push(daemon);

  // Readiness by handshake, never sleep.
  let lastError: unknown;
  for (let attempt = 0; attempt < 200; attempt += 1) {
    if (child.exitCode !== null || child.signalCode !== null) {
      throw new Error(`innervate start exited early (${child.exitCode}):\n${stderr}`);
    }
    try {
      const sock = await ProtocolSocket.connect(socketPath);
      const hello = await sock.handshake();
      sock.close();
      if (hello.type === "hello" && hello.protocol_version === PROTOCOL_VERSION) {
        return daemon;
      }
      lastError = new Error(`unexpected hello: ${JSON.stringify(hello)}`);
    } catch (error) {
      lastError = error;
    }
    await delay(25);
  }
  throw new Error(`daemon not ready after handshake attempts: ${String(lastError)}\nstderr:\n${stderr}`);
}

/** Stop a daemon through the CLI and wait for its process to exit (the clean-restart seam). */
export async function stopDaemon(daemon: Daemon): Promise<void> {
  const stop = runCli(["stop"], { env: daemon.env });
  if (stop.status !== 0) {
    throw new Error(`stop failed (${stop.status}): ${stop.stderr}`);
  }
  await new Promise<void>((resolve) => {
    if (daemon.child.exitCode !== null || daemon.child.signalCode !== null) {
      return resolve();
    }
    daemon.child.once("exit", () => resolve());
  });
}

export function killAllDaemons(): void {
  for (const daemon of daemons.splice(0)) daemon.kill();
}

// ---------------------------------------------------------------------------
// Protocol client (length-prefixed frames over a Unix socket)
// ---------------------------------------------------------------------------

export const SCHEMA_VERSION = 1;
export const PROTOCOL_VERSION = 1;
export const MAX_FRAME = 1024 * 1024;

export interface Envelope {
  schema_version: number;
  type: string;
  [key: string]: unknown;
}

export function encodeFrame(body: unknown): Buffer {
  const json = Buffer.from(JSON.stringify(body), "utf8");
  const header = Buffer.alloc(4);
  header.writeUInt32BE(json.length, 0);
  return Buffer.concat([header, json]);
}

export function helloEnvelope(protocolVersion = PROTOCOL_VERSION): Envelope {
  return {
    schema_version: SCHEMA_VERSION,
    type: "hello",
    protocol_version: protocolVersion,
    features: [],
    max_frame: MAX_FRAME,
  };
}

export class ProtocolSocket {
  private buf = Buffer.alloc(0);
  private queue: Envelope[] = [];
  private pending: { resolve: (e: Envelope) => void; reject: (e: Error) => void } | null = null;

  private constructor(private sock: Socket) {
    sock.on("data", (chunk: Buffer) => {
      this.buf = Buffer.concat([this.buf, chunk]);
      this.drain();
    });
    sock.on("close", () => {
      this.pending?.reject(new Error("socket closed"));
      this.pending = null;
    });
    sock.on("error", (error) => {
      this.pending?.reject(error);
      this.pending = null;
    });
  }

  static connect(path: string): Promise<ProtocolSocket> {
    return new Promise((resolve, reject) => {
      const sock = connect({ path });
      sock.once("connect", () => resolve(new ProtocolSocket(sock)));
      sock.once("error", reject);
    });
  }

  private drain(): void {
    while (this.buf.length >= 4) {
      const len = this.buf.readUInt32BE(0);
      if (this.buf.length < 4 + len) return;
      const json = this.buf.subarray(4, 4 + len).toString("utf8");
      this.buf = this.buf.subarray(4 + len);
      const envelope = JSON.parse(json) as Envelope;
      if (this.pending) {
        const waiter = this.pending;
        this.pending = null;
        waiter.resolve(envelope);
      } else {
        this.queue.push(envelope);
      }
    }
  }

  read(): Promise<Envelope> {
    if (this.queue.length) return Promise.resolve(this.queue.shift()!);
    return new Promise((resolve, reject) => {
      this.pending = { resolve, reject };
    });
  }

  send(envelope: unknown): Promise<void> {
    return new Promise((resolve, reject) => {
      this.sock.write(encodeFrame(envelope), (error) => (error ? reject(error) : resolve()));
    });
  }

  /** Write raw bytes without the length-prefix framing (for framing-violation probes). */
  rawWrite(bytes: Buffer): Promise<void> {
    return new Promise((resolve, reject) => {
      this.sock.write(bytes, (error) => (error ? reject(error) : resolve()));
    });
  }

  async handshake(protocolVersion = PROTOCOL_VERSION): Promise<Envelope> {
    await this.send(helloEnvelope(protocolVersion));
    return this.read();
  }

  close(): void {
    this.sock.destroy();
  }
}

export interface StartRun {
  runId: string;
  events: Envelope[];
  terminal: Envelope;
}

/** Start a run and collect events until the terminal event. */
export async function runToCompletion(
  sock: ProtocolSocket,
  prompt: string,
  requestId = 0,
): Promise<StartRun> {
  await sock.send({
    schema_version: SCHEMA_VERSION,
    type: "request",
    id: requestId,
    method: "runs.start",
    params: { prompt },
  });
  let runId = "";
  const events: Envelope[] = [];
  let terminal: Envelope | null = null;
  for (;;) {
    const envelope = await sock.read();
    if (envelope.type === "result" && envelope.result && typeof envelope.result === "object") {
      const rid = (envelope.result as Record<string, unknown>).run_id;
      if (typeof rid === "string") runId = rid;
    } else if (envelope.type === "event") {
      events.push(envelope);
      const kind = (envelope.event as Record<string, unknown>).kind as string;
      if (kind === "run_finished" || kind === "run_failed" || kind === "run_cancelled") {
        terminal = envelope;
        break;
      }
    } else if (envelope.type === "error") {
      throw new Error(`server error: ${JSON.stringify(envelope.error)}`);
    }
  }
  return { runId, events, terminal: terminal! };
}

export function terminalKind(envelope: Envelope): string {
  return (envelope.event as Record<string, unknown>).kind as string;
}

export function eventKind(envelope: Envelope): string {
  return (envelope.event as Record<string, unknown>).kind as string;
}

export function errorCode(envelope: Envelope): string | undefined {
  const error = envelope.event as Record<string, unknown> & {
    error?: { code?: string };
  };
  return error.error?.code;
}
