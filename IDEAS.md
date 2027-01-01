# Ideas — running note

Ideas met while working on innervate that are not yet a story, a decision or a review. One entry
per idea: date, state, then the thought. This file is for **ideas only** — a decision goes to
`docs/decisions.md`, a plan change to the plan, a story to the roadmap.

---

## I1 — extract a subset of innervate's functionality as MCP for other AI assistants (2026-12-31, open)

innervate has qualities worth offering to assistants that only speak MCP: policy-gated capability
access, fail-closed approvals, resource budgets, audit/replay. The engine already has an MCP edge
(S13/D28: import `[[mcp_server]]` tools, `innervate mcp serve` exports the registered tool
catalogue — no run loop). The idea is to extract a subset of those qualities as an MCP surface a
third-party AI assistant can use — e.g. a policy-governed tool gateway, an approval/audit surface.
Which subset (if any) is undecided; this is a capability idea, not a positioning.
