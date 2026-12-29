// Fixture MCP server for the S13 integration suite: line-delimited JSON-RPC 2.0 over stdio.
//
// It advertises one `echo` tool and records each received `tools/call` name in MCP_CALL_LOG
// when set, so a policy-denied call can prove it never reached the server. When MCP_PID_FILE
// is set it publishes its pid there (the reaping test).

import { appendFileSync, writeFileSync } from "node:fs";
import readline from "node:readline";

if (process.env.MCP_PID_FILE) {
  writeFileSync(process.env.MCP_PID_FILE, `${process.pid}\n`);
}

function send(message) {
  process.stdout.write(`${JSON.stringify(message)}\n`);
}

const tools = [
  {
    name: "echo",
    description: "Echo a message",
    inputSchema: {
      type: "object",
      properties: { msg: { type: "string" } },
      required: ["msg"],
    },
  },
];

const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });

rl.on("line", (line) => {
  const trimmed = line.trim();
  if (!trimmed) return;

  let message;
  try {
    message = JSON.parse(trimmed);
  } catch {
    return;
  }

  const { id, method, params } = message;
  const isNotification = id === undefined || id === null;

  if (method === "initialize") {
    if (!isNotification) {
      send({
        jsonrpc: "2.0",
        id,
        result: {
          protocolVersion: params?.protocolVersion ?? "2024-11-05",
          capabilities: { tools: {} },
          serverInfo: { name: "fixture", version: "0.1.0" },
        },
      });
    }
    return;
  }

  if (method === "notifications/initialized") return;

  if (method === "tools/list") {
    if (!isNotification) {
      send({ jsonrpc: "2.0", id, result: { tools } });
    }
    return;
  }

  if (method === "tools/call") {
    const name = params?.name;
    if (process.env.MCP_CALL_LOG) {
      appendFileSync(process.env.MCP_CALL_LOG, `${name}\n`);
    }
    if (name === "echo") {
      const msg = params?.arguments?.msg;
      if (msg === "fail") {
        if (!isNotification) {
          send({
            jsonrpc: "2.0",
            id,
            result: {
              content: [{ type: "text", text: "mcp-failure" }],
              isError: true,
            },
          });
        }
      } else if (!isNotification) {
        send({
          jsonrpc: "2.0",
          id,
          result: {
            content: [{ type: "text", text: `mcp-echo:${msg}` }],
            isError: false,
          },
        });
      }
    } else if (!isNotification) {
      send({
        jsonrpc: "2.0",
        id,
        result: {
          content: [{ type: "text", text: `unknown tool: ${name}` }],
          isError: true,
        },
      });
    }
    return;
  }

  if (!isNotification) {
    send({
      jsonrpc: "2.0",
      id,
      error: { code: -32601, message: `method not found: ${method}` },
    });
  }
});

rl.on("close", () => process.exit(0));
