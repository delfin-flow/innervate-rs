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
