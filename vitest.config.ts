import { defaultExclude, defineConfig, mergeConfig } from "vitest/config";
import { sharedConfig } from "./vitest.shared";

export default mergeConfig(
  sharedConfig,
  defineConfig({
    test: {
      // Acceptance tests shell out to pnpm/cargo; parallel runs can exceed 5s.
      testTimeout: 120_000,
      hookTimeout: 600_000,
      // One test file at a time avoids overlapping dist:mac, typecheck, and builds.
      fileParallelism: false,
      exclude: [...defaultExclude, "**/.claude/worktrees/**"],
    },
  }),
);
