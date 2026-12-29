import { configDefaults, defineConfig } from "vitest/config";

export default defineConfig({
  test: {
    environment: "node",
    include: ["src/**/*.test.ts"],
    // R30: the opt-in live provider smoke (S12) never gates PRs or `just integration`.
    exclude: [...configDefaults.exclude, "src/live/**"],
    testTimeout: 30_000,
    hookTimeout: 30_000,
    pool: "forks",
    maxWorkers: 4,
    fileParallelism: true,
    clearMocks: true,
  },
});
