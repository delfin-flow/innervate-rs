import { defineConfig } from "vitest/config";

// Opt-in live smoke (S12): real network, real credential, never part of `just integration`/CI.
export default defineConfig({
  test: {
    environment: "node",
    include: ["src/live/**/*.test.ts"],
    testTimeout: 180_000,
    hookTimeout: 60_000,
    pool: "forks",
    // One free-tier model at a time keeps the live run gentle on provider rate limits.
    maxWorkers: 1,
    fileParallelism: false,
    clearMocks: true,
  },
});
