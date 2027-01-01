default:
    @just --list

# --- quality gate -------------------------------------------------------------

# Full gate: format, lint, hygiene, tests.
check: fmt lint hygiene test

# --- individual stages ---------------------------------------------------------

# Format check (never mutates).
fmt:
    cargo fmt --all -- --check

# Clippy with warnings denied.
lint:
    cargo clippy --all-targets --all-features -- -D warnings

# The guardian boundary, made mechanical.
hygiene:
    cargo test --test hygiene

# R32/D17: report production panic points (`unwrap`/`expect`/`panic!`/`todo!`/`unimplemented!`).
# Must print nothing. Unit tests keep `expect` as their idiom, so the scan stops at each file's
# `#[cfg(test)] mod tests` and skips `src/components/tests.rs` (a `#[cfg(test)]` module).
# The enforcement is the crate-level `deny(clippy::unwrap_used, …)` in `src/lib.rs`/`src/main.rs`;
# this recipe is the human-readable companion that fails the gate too.
panic-free:
    #!/usr/bin/env bash
    set -euo pipefail
    hits="$(awk '
      FNR == 1 { in_tests = 0 }
      /^[[:space:]]*#\[cfg\(test\)\]/ { in_tests = 1 }
      /^[[:space:]]*(pub[[:space:]]+)?mod[[:space:]]+tests/ { in_tests = 1 }
      !in_tests && !/^[[:space:]]*\/\// && /\.unwrap\(\)|\.expect\(|panic!|todo!|unimplemented!/ { print FILENAME ":" FNR ": " $0 }
    ' $(find src -name '*.rs' ! -path 'src/components/tests.rs' | sort))"
    if [ -n "$hits" ]; then
        echo "panic points in production code (R32/D17):" >&2
        echo "$hits" >&2
        exit 1
    fi
    echo "panic-free: no production unwrap/expect/panic sites"

# Tests under cargo-nextest when available, falling back to plain cargo test.
test:
    #!/usr/bin/env bash
    set -euo pipefail
    if command -v cargo-nextest >/dev/null 2>&1; then
        cargo nextest run --features cli,demo,mcp,test-support
    else
        echo "note: cargo-nextest not found — falling back to 'cargo test'." >&2
        echo "      install it with: cargo install cargo-nextest --locked" >&2
        cargo test --features cli,demo,mcp,test-support
    fi

# Build with the locked dependency set (the CLI host surface + demo stand-ins; D25/D26).
build:
    cargo build --locked --features cli,demo,mcp

# --- integration -------------------------------------------------------------

# The two binaries the black-box suite drives (demo+genai via `cli`, no-demo); shared by both
# integration recipes. D32: `cli` implies `provider-genai`, so the demo build already carries the
# real adapter — the demo/genai distinction is config `provider`, not adapter availability.
build-integration: build
    cargo build --locked --features cli --target-dir target/nodemo

# The whole black-box suite (R28) — nothing skipped. First run only: pnpm --dir tests/integration install
integration: build-integration
    INNERVATE_BIN="$(pwd)/target/debug/innervate" \
    INNERVATE_PROVIDER_BIN="$(pwd)/target/debug/innervate" \
    INNERVATE_NODEMO_BIN="$(pwd)/target/nodemo/debug/innervate" \
    pnpm --dir tests/integration test

# The focused agentic-loop run: only the suites that drive the scripted local model server
# (tests/integration/{server,scenarios,src/provider}). Builds the same two binaries as the full
# gate, then runs just that directory — no duplicate full run.
integration-llm: build-integration
    INNERVATE_BIN="$(pwd)/target/debug/innervate" \
    INNERVATE_PROVIDER_BIN="$(pwd)/target/debug/innervate" \
    INNERVATE_NODEMO_BIN="$(pwd)/target/nodemo/debug/innervate" \
    pnpm --dir tests/integration vitest run src/provider

# Opt-in live provider smoke against a real provider endpoint (S12) — never part of
# `check`, `integration`, or CI (R30). Sources `integration-live.env` from the repo root when
# present (git-ignored; copy `integration-live.env.example`) — the single place for the key,
# model and endpoint. Variables already exported in the shell win over the file's defaults.
integration-live:
    #!/usr/bin/env bash
    set -euo pipefail
    if [ -f integration-live.env ]; then
        set -a
        . ./integration-live.env
        set +a
    fi
    if [ -z "${INNERVATE_PROVIDER_KEY:-}" ]; then
        echo "live smoke skipped: INNERVATE_PROVIDER_KEY not set (edit integration-live.env; see integration-live.env.example)"
        exit 0
    fi
    if [ -z "${INNERVATE_LIVE_MODEL:-}" ]; then
        echo "live smoke: INNERVATE_LIVE_MODEL is not set (full genai id, e.g. deepseek::deepseek-chat)" >&2
        exit 1
    fi
    just build-integration
    INNERVATE_PROVIDER_BIN="$(pwd)/target/debug/innervate" \
    pnpm --dir tests/integration vitest run --config vitest.live.config.ts
