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
        cargo nextest run
    else
        echo "note: cargo-nextest not found — falling back to 'cargo test'." >&2
        echo "      install it with: cargo install cargo-nextest --locked" >&2
        cargo test
    fi

# Build with the locked dependency set.
build:
    cargo build --locked

# --- integration -------------------------------------------------------------

# Build once, then run the TypeScript black-box suite against the built binary (R28).
# First run only: pnpm --dir tests/integration install
integration: build
    INNERVATE_BIN="$(pwd)/target/debug/innervate" pnpm --dir tests/integration test

# The agentic-loop suite: the same black-box tests plus the ones that drive the REAL provider
# adapter against a scripted local OpenAI-compatible server (tests/integration/server).
# Provider suites skip themselves when INNERVATE_PROVIDER_BIN is unset, so `just test` never
# needs the feature or a network stack.
integration-llm:
    cargo build --locked --features provider-genai
    INNERVATE_BIN="$(pwd)/target/debug/innervate" \
    INNERVATE_PROVIDER_BIN="$(pwd)/target/debug/innervate" \
    pnpm --dir tests/integration test
