import { resolve } from "node:path";
import { defineConfig, mergeConfig } from "vitest/config";
import { sharedConfig } from "../../vitest.shared";

export default mergeConfig(
  sharedConfig,
  defineConfig({
    resolve: {
      alias: {
        "@renderer": resolve(__dirname, "src/renderer/src"),
      },
    },
    test: {
      environment: "jsdom",
      include: ["src/renderer/src/**/*.test.{ts,tsx}", "src/main/**/*.test.ts"],
      environmentMatchGlobs: [["src/main/**", "node"]],
    },
  }),
);
