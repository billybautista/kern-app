import { resolve } from "node:path";
import { defineConfig, mergeConfig } from "vitest/config";
import { sharedConfig } from "../../vitest.shared";

export default mergeConfig(
  sharedConfig,
  defineConfig({
    define: {
      __KERN_APP_VERSION__: JSON.stringify("0.0.0"),
      __KERND_WEB_ENDPOINT__: JSON.stringify(null),
    },
    resolve: {
      alias: {
        "@renderer": resolve(__dirname, "src/renderer/src"),
      },
    },
    test: {
      environment: "jsdom",
      setupFiles: ["./src/renderer/src/test-setup.ts"],
      include: ["src/renderer/src/**/*.test.{ts,tsx}", "src/main/**/*.test.ts"],
      environmentMatchGlobs: [["src/main/**", "node"]],
    },
  }),
);
